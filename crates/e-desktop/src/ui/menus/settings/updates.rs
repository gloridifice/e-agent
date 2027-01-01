use super::*;
use crate::{
    installation::Source,
    releases::{self, ManualCheck},
};
use e_native_ui::components::action::disabled_button;

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Development => tr("本地构建（Cargo）", "Local build (Cargo)"),
        #[cfg(windows)]
        Source::Portable => tr("Windows 便携版", "Windows portable ZIP"),
        #[cfg(all(windows, target_arch = "x86_64"))]
        Source::Setup if cfg!(feature = "preview") => tr("Windows 安装程序", "Windows Setup"),
        #[cfg(all(windows, target_arch = "x86_64"))]
        Source::Setup => tr(
            "Windows 安装程序（含 WinGet）",
            "Windows Setup (including WinGet)",
        ),
        #[cfg(target_os = "macos")]
        Source::Homebrew => "Homebrew Cask",
        #[cfg(target_os = "macos")]
        Source::AppBundle => tr("macOS 应用包", "macOS app bundle"),
        Source::Unknown => tr("未识别", "Unknown"),
    }
}

fn guidance(source: Source, managed: bool) -> &'static str {
    if managed {
        return tr(
            "可在应用内更新。获取更新包后会自动验证，确认重启后自动安装。",
            "Update in the app. Desktop verifies the package automatically and installs it when you confirm the restart.",
        );
    }
    match source {
        Source::Development => tr(
            "请更新源码并重新构建桌面端和本地服务。检查更新只比较发布版本。",
            "Update your checkout and rebuild Desktop and the local service. Checking only compares release versions.",
        ),
        #[cfg(target_os = "macos")]
        Source::Homebrew => tr(
            "退出应用并停止本地服务后，运行 brew upgrade --cask gloridifice/tap/e-agent。",
            "Quit the app, stop the local service and run brew upgrade --cask gloridifice/tap/e-agent.",
        ),
        #[cfg(target_os = "macos")]
        Source::AppBundle => tr(
            "退出应用并停止本地服务后，用新版 DMG 中的应用替换当前应用。",
            "Quit the app and stop the service, then replace the app with the one in the new DMG.",
        ),
        #[cfg(windows)]
        Source::Portable => tr(
            "退出应用并停止本地服务后，更新整个便携包，保留已有的私有数据目录。",
            "Close the app and stop the service, then replace the portable package while keeping your private data directory.",
        ),
        #[cfg(all(windows, target_arch = "x86_64"))]
        Source::Setup => tr(
            "当前无法在应用内更新。请退出应用，再运行同一发布通道的新版安装程序。",
            "In-app updates are unavailable. Quit Desktop and run the latest installer from the same release channel.",
        ),
        Source::Unknown => tr(
            "请通过原安装渠道更新桌面端及其随附的本地服务。",
            "Update Desktop and its bundled service through the original installation channel.",
        ),
    }
}

impl Desktop {
    pub(super) fn update_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        let action = self.update.settings_action();
        #[cfg(not(all(any(windows, target_os = "linux"), target_arch = "x86_64")))]
        let action: Option<(&str, String, bool)> = None;
        let managed = action.is_some();
        let (label, status, enabled) = action.unwrap_or_else(|| {
            let check = tr("检查更新", "Check for updates");
            if self.demo {
                return (
                    check,
                    tr(
                        "演示模式下不联网检查更新。",
                        "Update checks are disabled in demo mode.",
                    )
                    .into(),
                    false,
                );
            }
            match &self.manual_check {
                ManualCheck::Idle => (check, String::new(), true),
                ManualCheck::Checking => (tr("正在检查…", "Checking…"), String::new(), false),
                ManualCheck::Current => (
                    check,
                    tr("未发现更新版本。", "No newer release found.").into(),
                    true,
                ),
                ManualCheck::Available(tag) => (
                    check,
                    format!("{} {tag}", tr("发现新版本", "New release:")),
                    true,
                ),
                ManualCheck::Failed(reason) => (
                    check,
                    format!("{} {reason}", tr("检查失败：", "Check failed:")),
                    true,
                ),
            }
        });
        let tag = releases::PREVIEW_TAG.unwrap_or(releases::STABLE_TAG);
        let channel = if cfg!(debug_assertions) {
            "Debug"
        } else if cfg!(feature = "preview") {
            "Preview"
        } else {
            "Release"
        };
        let build = crate::local_package_label().map_or_else(
            || format!("{tag} · {channel}"),
            |label| format!("{tag} · {label}"),
        );
        let mut actions = row().flex_wrap().gap(px(8.));
        if enabled {
            actions = actions.child(
                button_with(w, cx, "settings-update", Variant::Primary)
                    .child(glyph(Glyph::RefreshCw, 14.))
                    .child(label)
                    .on_click(click(cx, |s, w, cx| s.settings_update_click(w, cx))),
            );
        } else {
            actions = actions.child(disabled_button(cx, label));
        }
        if !managed && !self.demo {
            actions = actions.child(
                button_with(w, cx, "settings-releases", Variant::Default)
                    .child(tr("查看发布版本", "View releases"))
                    .child(glyph(Glyph::ArrowUpRight, 14.))
                    .on_click(click(cx, |_, _, cx| {
                        cx.open_url(&format!("https://github.com/{}/releases", releases::REPO))
                    })),
            );
        }
        surface::list()
            .child(section("e Desktop", cx))
            .child(grouped(
                [
                    property_row(
                        super::label(Glyph::AppWindow, tr("当前构建", "Current build")),
                        secondary_label(build, cx),
                        false,
                    ),
                    property_row(
                        super::label(Glyph::Folder, tr("安装来源", "Installed via")),
                        secondary_label(source_name(self.install_source), cx),
                        false,
                    ),
                ],
                cx,
            ))
            .child(section(tr("更新建议", "How to update"), cx).mt(px(8.)))
            .child(secondary_label(guidance(self.install_source, managed), cx))
            .child(actions)
            .when(!status.is_empty(), |body| {
                body.child(description(status, cx))
            })
    }

    pub(in crate::ui::menus) fn settings_update_click(&mut self, _w: &mut Window, cx: &mut Cx) {
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        if self.update.managed() {
            self.click_update(_w, cx);
            return;
        }
        if self.demo || matches!(self.manual_check, ManualCheck::Checking) {
            return;
        }
        self.manual_check = ManualCheck::Checking;
        let task = cx
            .background_executor()
            .spawn(async { releases::newer_release() });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |s, cx| {
                s.manual_check = match result {
                    Ok(Some(tag)) => ManualCheck::Available(tag),
                    Ok(None) => ManualCheck::Current,
                    Err(error) => ManualCheck::Failed(format!("{error:#}")),
                };
                cx.notify();
            });
        })
        .detach();
    }
}
