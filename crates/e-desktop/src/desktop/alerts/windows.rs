use super::{Feedback, Sender};
use std::{collections::HashMap, fs, io::Write};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
    },
    core::{HRESULT, HSTRING, IInspectable},
};
use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const APP_ID: &str = "Gloridifice.EDesktop";

#[derive(Default)]
pub(super) struct Adapter {
    notifier: Option<ToastNotifier>,
    active: HashMap<u64, ToastNotification>,
}

fn register_icon(key: &RegKey) -> anyhow::Result<()> {
    const ICON: &[u8] = include_bytes!("../../../assets/e.ico");

    // The shell needs a standalone icon at a stable path shared by all installations.
    let base = directories::BaseDirs::new().ok_or_else(|| anyhow::anyhow!("No local cache"))?;
    let dir = base.cache_dir().join(APP_ID);
    let path = dir.join("e.ico");
    if fs::read(&path).as_deref().ok() != Some(ICON) {
        fs::create_dir_all(&dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(ICON)?;
        file.persist(&path)?;
    }
    key.set_value("IconUri", &path.as_os_str())?;
    key.set_value("IconBackgroundColor", &"0")?;
    Ok(())
}

fn register() -> anyhow::Result<ToastNotifier> {
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = root.create_subkey(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?;
    key.set_value("DisplayName", &"e Desktop")?;
    // An unavailable icon cache must not block notification delivery.
    let _ = register_icon(&key);
    Ok(ToastNotificationManager::CreateToastNotifierWithId(
        &HSTRING::from(APP_ID),
    )?)
}

impl Adapter {
    pub(super) fn show(
        &mut self,
        token: u64,
        title: &str,
        body: &str,
        sender: Sender<Feedback>,
    ) -> anyhow::Result<()> {
        if self.notifier.is_none() {
            self.notifier = Some(register()?);
        }
        let notifier = self.notifier.as_ref().unwrap();
        let setting = match notifier.Setting() {
            Ok(setting) => Some(setting),
            // Windows may create the app's notification settings only on the first Show.
            Err(error) if error.code() == HRESULT::from_win32(ERROR_NOT_FOUND) => None,
            Err(error) => return Err(error.into()),
        };
        if let Some(setting) = setting {
            let enabled = setting == NotificationSetting::Enabled;
            let _ = sender.try_send(Feedback::Permission(enabled));
            if !enabled {
                return Ok(());
            }
        }
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from("<toast><visual><binding template=\"ToastGeneric\"><text/><text/></binding></visual></toast>"))?;
        let nodes = xml.GetElementsByTagName(&HSTRING::from("text"))?;
        for (index, value) in [title, body].into_iter().enumerate() {
            nodes
                .Item(index as u32)?
                .AppendChild(&xml.CreateTextNode(&HSTRING::from(value))?)?;
        }
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&HSTRING::from(format!("{token:x}")))?;
        toast.SetGroup(&HSTRING::from("sessions"))?;
        let clicks = sender.clone();
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, _| {
                let _ = clicks.try_send(Feedback::Click(token));
                Ok(())
            },
        ))?;
        notifier.Show(&toast)?;
        if setting.is_none()
            && let Ok(setting) = notifier.Setting()
        {
            let _ = sender.try_send(Feedback::Permission(
                setting == NotificationSetting::Enabled,
            ));
        }
        self.active.insert(token, toast);
        Ok(())
    }

    pub(super) fn remove(&mut self, token: u64) {
        if let Some(toast) = self.active.remove(&token)
            && let Some(notifier) = &self.notifier
        {
            let _ = notifier.Hide(&toast);
            if let Ok(history) = ToastNotificationManager::History() {
                let _ = history.RemoveGroupedTagWithId(
                    &HSTRING::from(format!("{token:x}")),
                    &HSTRING::from("sessions"),
                    &HSTRING::from(APP_ID),
                );
            }
        }
    }
}
