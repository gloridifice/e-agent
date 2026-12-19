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
