//! Signed Desktop updates. Trust, discovery, confirmation and service fencing are shared.
#[cfg(windows)]
mod files;
#[cfg(any(target_os = "linux", test))]
#[path = "update/linux/guard.rs"]
mod guard;
#[cfg(target_os = "linux")]
mod linux;
mod manifest;
#[cfg(windows)]
mod registry;
mod service;
mod source;
#[cfg(windows)]
mod transaction;
mod ui;
#[cfg(windows)]
mod worker;
#[cfg(target_os = "linux")]
use linux::worker;
#[cfg(target_os = "linux")]
pub(crate) use linux::{Launch, recovery_available, verify_previous};

use anyhow::{Context as _, Result, ensure};
use manifest::{Channel, Manifest, ReleaseId, Signed, Trust};
use source::Source;
#[cfg(windows)]
use std::fs::File;
use std::{ffi::OsString, path::PathBuf, time::Duration};
pub(crate) use ui::UpdateUi;
pub(crate) use worker::acknowledge;

#[cfg(windows)]
pub(crate) const WORKER_ARG: &str = "--desktop-update-worker";
pub(crate) const RESTART_ARG: &str = "--desktop-update-restart";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartMode {
    Update,
    RestoreTabs,
    SkipTabs,
    #[cfg(target_os = "linux")]
    RevealPackage,
    #[cfg(any(target_os = "linux", test))]
    CopyPackagePath,
}

enum Progress {
    Transfer(u8),
    Verify,
}

enum PrepareError {
    Transfer(anyhow::Error),
    Unavailable(anyhow::Error),
}

impl From<anyhow::Error> for PrepareError {
    fn from(error: anyhow::Error) -> Self {
        Self::Unavailable(error)
    }
}

pub(crate) fn preview_tag() -> Option<&'static str> {
    #[cfg(all(windows, feature = "update-rehearsal"))]
    {
        option_env!("E_DESKTOP_REHEARSAL_TAG")
    }
    #[cfg(not(all(windows, feature = "update-rehearsal")))]
    {
        option_env!("E_DESKTOP_PREVIEW_TAG")
    }
}

pub(crate) fn channel() -> &'static str {
    option_env!("E_DESKTOP_UPDATE_CHANNEL").unwrap_or("disabled")
}

pub(crate) fn configured() -> bool {
    cfg!(all(windows, feature = "update-rehearsal")) || matches!(channel(), "stable" | "preview")
}

fn trust() -> Result<Option<Trust>> {
    #[cfg(all(windows, feature = "update-rehearsal"))]
    {
        ensure!(
            channel() == "disabled",
            "A rehearsal build cannot use a published channel"
        );
        Ok(Some(Trust::new(
            Channel::Preview,
            "rehearsal",
            option_env!("E_DESKTOP_REHEARSAL_PUBLIC_KEY")
                .context("No rehearsal signing key configured at build time")?,
        )?))
    }
    #[cfg(not(all(windows, feature = "update-rehearsal")))]
    {
        let (channel, label) = match channel() {
            "stable" => {
                ensure!(
                    !cfg!(feature = "preview") && !cfg!(debug_assertions),
                    "Stable requires a Release build"
                );
                (Channel::Stable, "stable")
            }
            "preview" => {
                ensure!(
                    cfg!(feature = "preview") && !cfg!(debug_assertions),
                    "Preview requires an optimized Preview build"
                );
                (Channel::Preview, "preview")
            }
            _ => return Ok(None),
        };
        #[cfg(target_os = "linux")]
        {
            ensure!(
                !cfg!(feature = "update-rehearsal"),
                "Windows-only update rehearsal"
            );
            ensure!(
                (channel == Channel::Preview) == preview_tag().is_some(),
                "Mismatched Linux build tag"
            );
            running_tag(channel)?;
        }
        Ok(Some(Trust::new(
            channel,
            label,
            option_env!("E_DESKTOP_PUBLIC_KEY")
                .context("No publication signing key configured at build time")?,
        )?))
    }
}

pub(crate) fn trust_info() -> Result<(Option<&'static str>, Option<String>)> {
    Ok(trust()?.map_or((None, None), |t| (Some(t.label), Some(t.fingerprint()))))
}

fn running_tag(channel: Channel) -> Result<String> {
    let tag = match channel {
        Channel::Preview => preview_tag().context("No Preview build tag")?.to_owned(),
        Channel::Stable => concat!("v", env!("CARGO_PKG_VERSION")).to_owned(),
    };
    ReleaseId::parse(channel, &tag)?;
    Ok(tag)
}

#[derive(Clone)]
struct Plan {
    trust: Trust,
    source: Source,
    install: PathBuf,
    state_dir: PathBuf,
    tag: String,
    args: Vec<OsString>,
    #[cfg(target_os = "linux")]
    installation: linux::Installation,
    #[cfg(target_os = "linux")]
    handoff: Option<linux::ImageHandoff>,
}

#[derive(Clone)]
struct Offer {
    old: Signed,
    new: Signed,
    #[cfg(windows)]
    baseline_tag: String,
    candidate: Manifest,
}

enum Discovery {
    Current,
    Offered(Box<Offer>),
    Blocked(String),
}

impl Plan {
    fn check(&self) -> Result<Discovery> {
        let Some(new) = self.source.latest(&self.trust)? else {
            return Ok(Discovery::Current);
        };
        let candidate = self.trust.verify(&new)?;
        if candidate.id()? <= ReleaseId::parse(self.trust.channel, &self.tag)? {
            return Ok(Discovery::Current);
        }
        #[cfg(target_os = "linux")]
        let (old, baseline, baseline_tag) = {
            let signed = self.source.baseline(&self.trust, &self.tag)?;
            let manifest = self.trust.verify(&signed)?;
            (signed, manifest, self.tag.clone())
        };
        #[cfg(windows)]
        let (old, baseline, baseline_tag) =
            match worker::installed_baseline(&self.install, &self.trust, &self.tag)? {
                Some((signed, manifest)) => {
                    if candidate.id()? <= manifest.id()? {
                        return Ok(Discovery::Current);
                    }
                    let tag = manifest.tag.clone();
                    (signed, manifest, tag)
                }
                None => {
                    let signed = self.source.baseline(&self.trust, &self.tag)?;
                    let manifest = self.trust.verify(&signed)?;
                    (signed, manifest, self.tag.clone())
                }
            };
        #[cfg(target_os = "linux")]
        if let Err(error) = self.installation.verify_baseline(&baseline) {
            return Ok(Discovery::Blocked(format!("{error:#}")));
        }
        if let Err(error) = candidate.plan_upgrade(&baseline, &baseline_tag) {
            return Ok(Discovery::Blocked(format!("{error:#}")));
        }
        Ok(Discovery::Offered(Box::new(Offer {
            old,
            new,
            #[cfg(windows)]
            baseline_tag,
            candidate,
        })))
    }
}

#[cfg(windows)]
pub(crate) struct Launch {
    _guard: Option<File>,
    ui: UpdateUi,
    receipt: Option<PathBuf>,
    skip_open_tabs: bool,
}

#[cfg(windows)]
impl Launch {
    pub(crate) fn new(
        local: Option<PathBuf>,
        state_dir: Option<PathBuf>,
        args: Vec<OsString>,
        restart: Option<OsString>,
    ) -> Result<Self> {
        let Some(trust) = trust()? else {
            ensure!(
                local.is_none() && restart.is_none(),
                "This build has no update trust configured"
            );
            return Ok(Self::disabled());
        };
        let Some(state_dir) = state_dir else {
            ensure!(
                local.is_none() && restart.is_none(),
                "An update directory requires the live Desktop driver"
            );
            return Ok(Self::disabled());
        };
        #[cfg(feature = "update-rehearsal")]
        ensure!(
            local.is_some(),
            "Use Start.cmd to select the offline test feed"
        );
        let exe = std::env::current_exe()?;
        let install = match files::install_root(&exe) {
            Ok(dir) => dir.to_owned(),
            Err(_) if local.is_none() && restart.is_none() => return Ok(Self::disabled()),
            Err(error) => return Err(error),
        };
        #[cfg(feature = "update-rehearsal")]
        for marker in ["portable.bundle", "portable.flag"] {
            files::open_regular(&install.join(marker))?;
        }
        let tag = running_tag(trust.channel)?;
        #[cfg(not(feature = "preview"))]
        ensure!(local.is_none(), "This build has no local update entry");
        let source = match local {
            #[cfg(feature = "preview")]
            Some(path) => {
                files::fixed_directory(&path)?;
                Source::Local(path)
            }
            _ => Source::Remote,
        };
        let guard = match files::guard(&install, false) {
            Ok(guard) => guard,
            Err(error)
                if !source.local()
                    && restart.is_none()
                    && error
                        .downcast_ref::<std::io::Error>()
                        .and_then(std::io::Error::raw_os_error)
                        == Some(5) =>
            {
                return Ok(Self::disabled());
            }
            Err(error) => {
                return Err(
                    error.context("Desktop update is in progress or installation is not writable")
                );
            }
        };
        let (receipt, outcome, skip_open_tabs) = if let Some(name) = restart {
            let name = name
                .to_str()
                .filter(|name| files::is_stage_name(name))
                .context("Invalid Desktop update restart identity")?;
            let dir = install.join(name);
            files::fixed_directory(&dir)?;
            let outcome = files::read_small(&dir.join(worker::OUTCOME), 4096)
                .ok()
                .map(|s| String::from_utf8_lossy(&s).into_owned());
            if outcome.is_none() {
                worker::verify_restart(&dir, &trust, &tag, &exe, &state_dir)?;
            }
            let skip_open_tabs = files::open_regular(&dir.join(worker::SKIP_OPEN_TABS)).is_ok();
            (Some(dir.join(worker::READY)), outcome, skip_open_tabs)
        } else {
            (None, None, false)
        };
        Ok(Self {
            _guard: Some(guard),
            ui: UpdateUi::new(
                Plan {
                    trust,
                    source,
                    install,
                    state_dir,
                    tag,
                    args,
                },
                outcome,
            ),
            receipt,
            skip_open_tabs,
        })
    }

    pub(crate) fn skip_open_tabs(&self) -> bool {
        self.skip_open_tabs
    }

    fn disabled() -> Self {
        Self {
            _guard: None,
            ui: UpdateUi::default(),
            receipt: None,
            skip_open_tabs: false,
        }
    }

    pub(crate) fn take_ui(&mut self) -> (UpdateUi, Option<PathBuf>) {
        (std::mem::take(&mut self.ui), self.receipt.take())
    }
}

#[cfg(windows)]
pub(crate) fn worker(args: impl Iterator<Item = OsString>) -> Result<()> {
    worker::run(args.collect())
}

const LOCAL_RECHECK: Duration = Duration::from_secs(20);
const REMOTE_RECHECK: Duration = Duration::from_secs(6 * 60 * 60);
