use crate::{desktop::Desktop, i18n::tr};
use yummy_gpui::kit::{base::input, gpui, *};

actions!(
    desktop,
    [
        Quit,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        ZoomWindow,
        FullScreen,
        Settings,
        NewConversation,
        AddProject,
        CloseTab,
        Search,
        ToggleSidebar,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        Help,
    ]
);

pub fn configure(options: &mut WindowOptions) {
    let y = (crate::ui::TITLE_HEIGHT - 16.) / 2.;
    options
        .titlebar
        .get_or_insert_default()
        .traffic_light_position = Some(point(px(14.), px(y)));
}

pub fn install(handle: AnyWindowHandle, view: &Entity<Desktop>, cx: &mut App) {
    handle
        .update(cx, |_, window, cx| {
            monitor_option_keys(window, view, cx);
            window.on_window_should_close(cx, |_, cx| {
                // Keep the single workspace and its live tabs available for Dock reopen.
                cx.hide();
                false
            });
        })
        .expect("configure e Desktop window");
    // Workspace shortcuts are remappable and go through Desktop's focus arbitration.
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit())
        .on_action(|_: &Hide, cx| cx.hide())
        .on_action(|_: &HideOthers, cx| cx.hide_other_apps())
        .on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    menus(cx);
    let mut language = view.read(cx).language;
    cx.observe(view, move |view, cx| {
        let current = view.read(cx).language;
        if current != language {
            language = current;
            menus(cx);
        }
    })
    .detach();
}

// GPUI can send printable Option keys to an active IME before its keystroke interceptors.
fn monitor_option_keys(window: &Window, view: &Entity<Desktop>, cx: &App) {
    use block2::RcBlock;
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags as Flags, NSView};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ptr::NonNull;

    let Ok(RawWindowHandle::AppKit(handle)) =
        HasWindowHandle::window_handle(window).map(|h| h.as_raw())
    else {
        return;
    };
    // GPUI supplies the live AppKit content view on the main thread.
    let Some(workspace) = (unsafe { handle.ns_view.cast::<NSView>().as_ref() }).window() else {
        return;
    };
    let desktop = view.downgrade();
    let context = window.to_async(cx);
    let handler = RcBlock::new(move |ptr: NonNull<NSEvent>| {
        // AppKit lends the event for this synchronous callback.
        let event = unsafe { ptr.as_ref() };
        let flags = event.modifierFlags();
        if !flags.contains(Flags::Option)
            || flags.intersects(Flags::Command | Flags::Control | Flags::Function)
            || event.windowNumber() != workspace.windowNumber()
            || !workspace.isKeyWindow()
        {
            return ptr.as_ptr();
        }
        let Some(text) = event.charactersByApplyingModifiers(Flags::empty()) else {
            return ptr.as_ptr();
        };
        let key = text.to_string().to_ascii_lowercase();
        if key.len() != 1 || !key.is_ascii() || key.as_bytes()[0].is_ascii_control() {
            return ptr.as_ptr();
        }
        let mut stroke = Keystroke::default();
        stroke.key = if key == " " { "space".into() } else { key };
        stroke.modifiers.alt = true;
        stroke.modifiers.shift = flags.contains(Flags::Shift);
        let handled = context
            .clone()
            .update(|w, cx| {
                desktop
                    .update(cx, |s, cx| s.option_key(stroke, event.isARepeat(), w, cx))
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if handled {
            std::ptr::null_mut()
        } else {
            ptr.as_ptr()
        }
    });
    // Return only the original event or nil, and unregister when the workspace is released.
    if let Some(token) = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
    } {
        cx.observe_release(view, move |_, _| unsafe { NSEvent::removeMonitor(&token) })
            .detach();
    }
}

fn menus(cx: &App) {
    use MenuItem as Item;
    cx.set_menus([
        Menu::new("e Desktop").items([
            Item::action(tr("设置…", "Settings…"), Settings),
            Item::separator(),
            Item::action(tr("隐藏 e Desktop", "Hide e Desktop"), Hide),
            Item::action(tr("隐藏其他", "Hide Others"), HideOthers),
            Item::action(tr("全部显示", "Show All"), ShowAll),
            Item::separator(),
            Item::action(tr("退出 e Desktop", "Quit e Desktop"), Quit),
        ]),
        Menu::new(tr("文件", "File")).items([
            Item::action(tr("新建会话", "New Conversation"), NewConversation),
            Item::action(tr("添加项目文件夹…", "Add Project Folder…"), AddProject),
            Item::separator(),
            Item::action(tr("关闭标签页", "Close Tab"), CloseTab),
        ]),
        Menu::new(tr("编辑", "Edit")).items([
            Item::os_action(tr("撤销", "Undo"), input::Undo, OsAction::Undo),
            Item::os_action(tr("重做", "Redo"), input::Redo, OsAction::Redo),
            Item::separator(),
            Item::os_action(tr("剪切", "Cut"), input::Cut, OsAction::Cut),
            Item::os_action(tr("复制", "Copy"), input::Copy, OsAction::Copy),
            Item::os_action(tr("粘贴", "Paste"), input::Paste, OsAction::Paste),
            Item::os_action(
                tr("全选", "Select All"),
                input::SelectAll,
                OsAction::SelectAll,
            ),
            Item::separator(),
            Item::action(tr("搜索会话", "Search Conversations"), Search),
        ]),
        Menu::new(tr("视图", "View")).items([
            Item::action(tr("切换项目栏", "Toggle Projects"), ToggleSidebar),
            Item::separator(),
            Item::action(tr("放大", "Zoom In"), ZoomIn),
            Item::action(tr("缩小", "Zoom Out"), ZoomOut),
            Item::action(tr("实际大小", "Actual Size"), ResetZoom),
            Item::separator(),
            Item::action(tr("切换全屏", "Toggle Full Screen"), FullScreen),
        ]),
        Menu::new(tr("窗口", "Window")).items([
            Item::action(tr("最小化", "Minimize"), Minimize),
            Item::action(tr("缩放", "Zoom"), ZoomWindow),
        ]),
        Menu::new(tr("帮助", "Help"))
            .items([Item::action(tr("快捷键帮助", "Keyboard Shortcuts"), Help)]),
    ]);
}
