use anyhow::{Result, anyhow};
use futures_channel::oneshot;
use gpui_windows::WindowsPlatform;
use std::{
    cell::RefCell,
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use yummy_gpui::kit::*;

pub(super) fn application() -> Result<Application> {
    Ok(Application::with_platform(Rc::new(FixturePlatform {
        native: WindowsPlatform::new(false)?,
        clipboard: RefCell::default(),
    })))
}

// Keep the native event loop, fonts and DirectX renderer. Isolate effects here
// so editor keybindings and third-party controls use the same private clipboard.
struct FixturePlatform {
    native: WindowsPlatform,
    clipboard: RefCell<Option<ClipboardItem>>,
}

macro_rules! delegate {
    ($(fn $method:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {
        $(fn $method(&self, $($arg: $ty),*) $(-> $ret)? {
            self.native.$method($($arg),*)
        })*
    };
}

fn cancelled<T>() -> oneshot::Receiver<Result<Option<T>>> {
    let (tx, rx) = oneshot::channel();
    let _ = tx.send(Ok(None));
    rx
}

impl Platform for FixturePlatform {
    delegate! {
        fn platform_info() -> PlatformInfo;
        fn background_executor() -> BackgroundExecutor;
        fn foreground_executor() -> ForegroundExecutor;
        fn text_system() -> Arc<dyn PlatformTextSystem>;
        fn run(launch: Box<dyn FnOnce()>);
        fn quit();
        fn displays() -> Vec<Rc<dyn PlatformDisplay>>;
        fn primary_display() -> Option<Rc<dyn PlatformDisplay>>;
        fn on_displays_changed(callback: Box<dyn FnMut()>);
        fn window_appearance() -> WindowAppearance;
        fn on_quit(callback: Box<dyn FnMut() -> bool>);
        fn on_system_sleep(callback: Box<dyn FnMut()>);
        fn on_system_wake(callback: Box<dyn FnMut()>);
        fn thermal_state() -> ThermalState;
        fn on_thermal_state_change(callback: Box<dyn FnMut()>);
        fn app_path() -> Result<PathBuf>;
        fn path_for_auxiliary_executable(name: &str) -> Result<PathBuf>;
        fn should_auto_hide_scrollbars() -> bool;
        fn keyboard_layout() -> Box<dyn PlatformKeyboardLayout>;
        fn keyboard_mapper() -> Rc<dyn PlatformKeyboardMapper>;
        fn on_keyboard_layout_change(callback: Box<dyn FnMut()>);
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        mut options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        options.show = false;
        options.focus = false;
        self.native.open_window(handle, options)
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.clipboard.borrow().clone()
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        self.clipboard.replace(Some(item));
    }

    fn prompt_for_paths(
        &self,
        options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        #[cfg(all(debug_assertions, feature = "acceptance"))]
        if options.directories
            && !options.files
            && !options.multiple
            && let Some(path) = crate::acceptance::voxel_folder()
        {
            let (send, recv) = oneshot::channel();
            let _ = send.send(Ok(Some(vec![path])));
            return recv;
        }
        let _ = options;
        cancelled()
    }

    fn prompt_for_new_path(
        &self,
        _: &Path,
        _: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        cancelled()
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }
    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }
    fn is_cursor_visible(&self) -> bool {
        true
    }
    fn hide_cursor_until_mouse_moves(&self) {}
    fn set_cursor_style(&self, _: CursorStyle) {}
    fn restart(&self, _: Option<PathBuf>, _: Vec<OsString>) {}
    fn activate(&self, _: bool) {}
    fn hide(&self) {}
    fn hide_other_apps(&self) {}
    fn unhide_other_apps(&self) {}
    fn on_reopen(&self, _: Box<dyn FnMut()>) {}
    fn open_url(&self, _: &str) {}
    fn on_open_urls(&self, _: Box<dyn FnMut(Vec<String>)>) {}
    fn reveal_path(&self, _: &Path) {}
    fn open_with_system(&self, _: &Path) {}
    fn set_menus(&self, _: Vec<Menu>, _: &Keymap) {}
    fn set_dock_menu(&self, _: Vec<MenuItem>, _: &Keymap) {}
    fn on_app_menu_action(&self, _: Box<dyn FnMut(&dyn Action)>) {}
    fn on_will_open_app_menu(&self, _: Box<dyn FnMut()>) {}
    fn on_validate_app_menu_command(&self, _: Box<dyn FnMut(&dyn Action) -> bool>) {}

    fn prevent_idle_sleep(&self, _: &str) -> Task<Result<ActivityGuard>> {
        Task::ready(Err(anyhow!("sleep prevention unavailable in hidden mode")))
    }
    fn register_url_scheme(&self, _: &str) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("URL registration unavailable in hidden mode")))
    }
    fn write_credentials(&self, _: &str, _: &str, _: &[u8]) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("credentials unavailable in hidden mode")))
    }
    fn read_credentials(&self, _: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }
    fn delete_credentials(&self, _: &str) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("credentials unavailable in hidden mode")))
    }
}
