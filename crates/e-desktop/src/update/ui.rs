use super::{
    Discovery, LOCAL_RECHECK, Offer, Plan, PrepareError, Progress, REMOTE_RECHECK, RestartMode,
    manifest::UpdateKind,
    service::{self, Inspection},
    worker::Prepared,
};
use crate::{
    desktop::Desktop,
    i18n::tr,
    notifications::{Kind, Level, Notification, Source},
};
use e_native_ui::components::{action::ghost_button, tooltip};
use std::{f32::consts::TAU, time::Duration};
use yummy_gpui::kit::*;

#[cfg(test)]
#[path = "tests/linux_ui.rs"]
mod tests;

#[derive(Default)]
enum State {
    #[default]
    Quiet,
    Current,
    Checking,
    CheckFailed(String),
    Available(Box<Offer>),
    Transfer(u8),
    Verify,
    Ready(Prepared),
    #[cfg(any(target_os = "linux", test))]
    SavedPackage {
        tag: String,
        path: String,
    },
    RetryTransfer(Box<Offer>, String),
    Unavailable(String),
    Restarting,
}

#[derive(Default)]
enum ServiceCheck {
    #[default]
    Checking,
    Clear,
    Blocked(String),
}

#[derive(Default)]
pub(crate) struct UpdateUi {
    plan: Option<Plan>,
    state: State,
    outcome: Option<String>,
    service: ServiceCheck,
}

impl UpdateUi {
    pub(super) fn new(plan: Plan, outcome: Option<String>) -> Self {
        Self {
            plan: Some(plan),
            outcome,
            ..Self::default()
        }
    }

    pub(crate) fn managed(&self) -> bool {
        self.plan.is_some()
    }

    pub(crate) fn settings_action(&self) -> Option<(&'static str, String, bool)> {
        let local = self.plan.as_ref()?.source.local();
        let check = tr("检查更新", "Check for updates");
        Some(match &self.state {
            State::Quiet => (check, String::new(), true),
            State::Current => (
                check,
                tr("已是最新版本。", "You're up to date.").into(),
                true,
            ),
            State::Checking => (tr("正在检查…", "Checking…"), String::new(), false),
            State::Available(offer) => (
                if local {
                    tr("复制更新", "Copy update")
                } else {
                    tr("下载更新", "Download update")
                },
                format!(
                    "{} {}",
                    tr("发现新版本", "Update available:"),
                    offer.candidate.tag
                ),
                true,
            ),
            State::Transfer(n) => (
                if local {
                    tr("正在复制…", "Copying…")
                } else {
                    tr("正在下载…", "Downloading…")
                },
                format!("{n}%"),
                false,
            ),
            State::Verify => (tr("正在验证…", "Verifying…"), String::new(), false),
            State::Ready(ready) => (
                if ready.kind == UpdateKind::FullBundle || cfg!(windows) {
                    tr("选择重启方式", "Restart options")
                } else {
                    tr("查看安装说明", "Installation instructions")
                },
                format!("{} {}", tr("更新已验证", "Verified update:"), ready.tag),
                true,
            ),
            #[cfg(any(target_os = "linux", test))]
            State::SavedPackage { path, .. } => {
                (tr("安装包已保存", "Package saved"), path.clone(), true)
            }
            State::RetryTransfer(_, reason) => (tr("重试", "Retry"), reason.clone(), true),
            State::CheckFailed(reason) => (
                check,
                format!("{} {reason}", tr("检查失败：", "Check failed:")),
                true,
            ),
            State::Unavailable(reason) => (
                check,
                format!("{} {reason}", tr("更新不可用：", "Update unavailable:")),
                true,
            ),
            State::Restarting => (tr("正在重启…", "Restarting…"), String::new(), false),
        })
    }

    #[cfg(windows)]
    pub(crate) fn label(&self) -> Option<&str> {
        self.plan
            .as_ref()
            .filter(|p| p.trust.label == "rehearsal")
            .map(|p| p.tag.as_str())
    }
}

pub(crate) struct Confirmation<'a> {
    pub tag: &'a str,
    pub choices: &'static [RestartMode],
    pub summary: &'static str,
    pub notice: Option<&'a str>,
    pub saved_path: Option<&'a str>,
}

impl RestartMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::RevealPackage => tr("保存并显示安装包", "Save and show package"),
            #[cfg(any(target_os = "linux", test))]
            Self::CopyPackagePath => tr("复制安装包路径", "Copy package path"),
            Self::Update => tr("重启并更新", "Restart and update"),
            Self::RestoreTabs => tr("重启并自动恢复会话", "Restart and reopen conversations"),
            Self::SkipTabs => tr(
                "重启并不自动恢复会话",
                "Restart without reopening conversations",
            ),
        }
    }
}

fn progress_arc(path: &mut PathBuilder, center: Point<Pixels>, radius: f32, percent: u8) {
    let radii = point(px(radius), px(radius));
    let top = center - point(px(0.), px(radius));
    path.move_to(top);
    if percent == 100 {
        path.arc_to(
            radii,
            px(0.),
            false,
            true,
            center + point(px(0.), px(radius)),
        );
        path.arc_to(radii, px(0.), false, true, top);
        path.close();
    } else {
        let (sin, cos) = (f32::from(percent) * TAU / 100.).sin_cos();
        let end = center + point(px(radius * sin), px(-radius * cos));
        path.arc_to(radii, px(0.), percent > 50, true, end);
    }
}

fn download_mark(color: Rgba, progress: Option<u8>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let center = bounds.center();
            let at = |x, y| center + point(px(x), px(y));
            let mut disc = PathBuilder::fill();
            progress_arc(&mut disc, center, 7.5, 100);
            disc.add_polygon(
                &[
                    at(-1., -4.7),
                    at(1., -4.7),
                    at(1., 1.),
                    at(3., -1.),
                    at(4.3, 0.3),
                    at(0., 4.6),
                    at(-4.3, 0.3),
                    at(-3., -1.),
                    at(-1., 1.),
                ],
                true,
            );
            if let Ok(path) = disc.build() {
                w.paint_path(path, color);
            }
            if let Some(percent) = progress {
                if percent < 100 {
                    let mut track = PathBuilder::stroke(px(1.5));
                    progress_arc(&mut track, center, 10.5, 100);
                    if let Ok(path) = track.build() {
                        w.paint_path(path, color.opacity(0.24));
                    }
                }
                if percent > 0 {
                    let mut stroke = PathBuilder::stroke(px(1.5));
                    progress_arc(&mut stroke, center, 10.5, percent);
                    if let Ok(path) = stroke.build() {
                        w.paint_path(path, color);
                    }
                }
            }
        },
    )
    .size(px(24.))
}

impl Desktop {
    pub(crate) fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        if let Some(outcome) = self.update.outcome.take() {
            self.update_report(outcome);
        }
        let Some(plan) = &self.update.plan else {
            return;
        };
        let local = plan.source.local();
        cx.spawn(async move |view, cx| {
            if !local {
                cx.background_executor()
                    .timer(Duration::from_secs(20))
                    .await;
            }
            loop {
                if view
                    .update(cx, |s, cx| {
                        if matches!(
                            s.update.state,
                            State::Quiet | State::Current | State::CheckFailed(_)
                        ) {
                            s.check_update(false, cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(if local { LOCAL_RECHECK } else { REMOTE_RECHECK })
                    .await;
            }
        })
        .detach();
    }

    fn check_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        let Some(plan) = self.update.plan.clone() else {
            return;
        };
        self.update.state = State::Checking;
        cx.notify();
        let local = plan.source.local();
        let check = cx.background_executor().spawn(async move { plan.check() });
        cx.spawn(async move |view, cx| {
            let next = match check.await {
                Ok(Discovery::Current) => State::Current,
                Ok(Discovery::Offered(offer)) => State::Available(offer),
                Ok(Discovery::Blocked(reason)) => State::Unavailable(reason),
                Err(error) if local => State::Unavailable(format!("{error:#}")),
                Err(error) if manual => State::CheckFailed(format!("{error:#}")),
                Err(error) => {
                    eprintln!("Desktop update discovery: {error:#}");
                    State::Quiet
                }
            };
            let _ = view.update(cx, |s, cx| {
                s.update.state = next;
                cx.notify();
            });
        })
        .detach();
    }

    fn update_report(&mut self, message: String) {
        self.report(Notification::new(
            Source::Local,
            Kind::Transient,
            Level::Warning,
            None,
            message,
        ));
    }

    #[cfg(any(target_os = "linux", test))]
    fn finish_package_save(
        &mut self,
        result: anyhow::Result<(String, String)>,
    ) -> Option<&std::path::Path> {
        self.update.state = match result {
            Ok((tag, path)) => {
                self.report(Notification::new(
                    Source::Local,
                    Kind::Transient,
                    Level::Success,
                    None,
                    format!("{}: {path}", tr("安装包已保存", "Package saved")),
                ));
                State::SavedPackage { tag, path }
            }
            Err(error) => State::Unavailable(format!("{error:#}")),
        };
        match &self.update.state {
            State::SavedPackage { path, .. } => Some(std::path::Path::new(path)),
            _ => None,
        }
    }

    pub(crate) fn click_update(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "linux", test))]
        if matches!(self.update.state, State::SavedPackage { .. }) {
            self.open_update_menu(w, cx);
            return;
        }
        let Some(plan) = self.update.plan.clone() else {
            return;
        };
        match &self.update.state {
            State::Quiet | State::Current | State::CheckFailed(_) => self.check_update(true, cx),
            State::Ready(ready) => {
                let full = ready.kind == UpdateKind::FullBundle;
                if !self.open_update_menu(w, cx) {
                    return;
                }
                if full {
                    self.check_update_service(plan, None, w, cx);
                }
                return;
            }
            State::Unavailable(reason) => {
                self.update_report(reason.clone());
                self.check_update(true, cx);
            }
            State::Available(_) | State::RetryTransfer(..) => {
                let offer = match std::mem::replace(&mut self.update.state, State::Transfer(0)) {
                    State::Available(offer) | State::RetryTransfer(offer, _) => offer,
                    _ => unreachable!(),
                };
                let (tx, rx) = async_channel::bounded(4);
                let task = cx.background_executor().spawn(async move {
                    let result = Prepared::prepare(&plan, &offer, |p| {
                        let _ = tx.send_blocking(p);
                    });
                    (offer, result)
                });
                cx.spawn(async move |view, cx| {
                    while let Ok(progress) = rx.recv().await {
                        if view
                            .update(cx, |s, cx| {
                                s.update.state = match progress {
                                    Progress::Transfer(n) => State::Transfer(n),
                                    Progress::Verify => State::Verify,
                                };
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    let (offer, finished) = task.await;
                    let _ = view.update(cx, |s, cx| {
                        s.update.state = match finished {
                            Ok(ready) => State::Ready(ready),
                            Err(PrepareError::Transfer(err)) => {
                                State::RetryTransfer(offer, format!("{err:#}"))
                            }
                            Err(PrepareError::Unavailable(err)) => {
                                State::Unavailable(format!("{err:#}"))
                            }
                        };
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn update_button(
        &self,
        w: &mut Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let colors = crate::theme::colors(cx);
        let local = self.update.plan.as_ref()?.source.local();
        let (color, progress, label, actionable) = match &self.update.state {
            State::Available(offer) => (
                colors.text_muted,
                None,
                {
                    let action = if local {
                        tr("复制更新", "Copy update")
                    } else {
                        tr("下载更新", "Download update")
                    };
                    #[cfg(target_os = "linux")]
                    let action = match self.update.plan.as_ref()?.installation.package() {
                        super::manifest::Package::Deb => {
                            tr("下载 DEB 安装包", "Download DEB package")
                        }
                        super::manifest::Package::Rpm => {
                            tr("下载 RPM 安装包", "Download RPM package")
                        }
                        _ => action,
                    };
                    format!("{action} · {}", offer.candidate.tag)
                },
                true,
            ),
            State::Transfer(n) => (
                colors.accent,
                Some(*n),
                format!(
                    "{} {n}%",
                    if local {
                        tr("正在复制…", "Copying…")
                    } else {
                        tr("正在下载…", "Downloading…")
                    }
                ),
                false,
            ),
            State::Verify => (
                colors.accent,
                Some(100),
                tr("正在验证签名和文件…", "Verifying signature and files…").into(),
                false,
            ),
            State::Ready(ready) => (
                colors.success,
                None,
                format!(
                    "{} · {}",
                    if ready.kind == UpdateKind::FullBundle || cfg!(windows) {
                        tr("已验证，准备重启", "Verified and ready to restart")
                    } else {
                        tr(
                            "已验证，查看安装说明",
                            "Verified; see installation instructions",
                        )
                    },
                    ready.tag
                ),
                true,
            ),
            #[cfg(any(target_os = "linux", test))]
            State::SavedPackage { path, .. } => (
                colors.success,
                None,
                format!(
                    "{}: {path}",
                    tr(
                        "安装包已保存，点击查看路径",
                        "Package saved; click for the path"
                    )
                ),
                true,
            ),
            State::RetryTransfer(_, reason) => (
                colors.error,
                None,
                format!(
                    "{}: {reason}",
                    if local {
                        tr("复制失败，点击重试", "Copy failed; click to retry")
                    } else {
                        tr("下载失败，点击重试", "Download failed; click to retry")
                    }
                ),
                true,
            ),
            State::Unavailable(reason) => (
                colors.error,
                None,
                format!(
                    "{}: {reason}",
                    tr(
                        "无法安装更新，点击重新检查",
                        "Cannot install update; click to check again"
                    )
                ),
                true,
            ),
            _ => return None,
        };
        let label: SharedString = label.into();
        let button = ghost_button(w, cx, "desktop-update")
            .px_0()
            .w(px(28.))
            .justify_center()
            .role(Role::Button)
            .aria_label(label.clone())
            .tooltip(tooltip(label))
            .child(download_mark(rgb(color), progress));
        Some(if actionable {
            button.on_click(cx.listener(|s, _, w, cx| s.click_update(w, cx)))
        } else {
            button.cursor_default()
        })
    }

    pub(crate) fn update_confirmation(&self, cx: &App) -> Option<Confirmation<'_>> {
        use RestartMode::*;
        #[cfg(any(target_os = "linux", test))]
        if let State::SavedPackage { tag, path } = &self.update.state {
            return Some(Confirmation {
                tag,
                choices: &[CopyPackagePath],
                summary: tr(
                    "关闭客户端后用系统包管理器安装。",
                    "Close Desktop and install with your package manager.",
                ),
                saved_path: Some(path),
                notice: None,
            });
        }
        let State::Ready(ready) = &self.update.state else {
            return None;
        };
        #[cfg(target_os = "linux")]
        if let UpdateKind::Managed(package) = ready.kind {
            return Some(Confirmation {
                tag: &ready.tag,
                choices: &[RevealPackage],
                saved_path: None,
                summary: if package == super::manifest::Package::Deb {
                    tr(
                        "关闭客户端后用系统包管理器安装 DEB。",
                        "Close Desktop and install the DEB with your package manager.",
                    )
                } else {
                    tr(
                        "关闭客户端后用系统包管理器安装 RPM。",
                        "Close Desktop and install the RPM with your package manager.",
                    )
                },
                notice: None,
            });
        }
        let full = ready.kind == UpdateKind::FullBundle;
        let service_blocker = if full {
            match &self.update.service {
                ServiceCheck::Checking => {
                    Some(tr("正在检查本地服务…", "Checking the local service…"))
                }
                ServiceCheck::Clear => None,
                ServiceCheck::Blocked(reason) => Some(reason.as_str()),
            }
        } else {
            None
        };
        let (choices, notice): (&[_], _) =
            if let Some(reason) = service_blocker.or_else(|| self.update_restart_blocker(cx)) {
                (&[], Some(reason))
            } else {
                let mut open = self
                    .chats
                    .iter()
                    .filter(|(key, chat)| chat.session.recoverable && self.is_open_chat(**key))
                    .peekable();
                if open.peek().is_none() {
                    (&[Update], None)
                } else if open.any(|(_, chat)| chat.remote.is_some()) {
                    (
                        &[SkipTabs],
                        Some(tr(
                            "远程会话标签页不会自动恢复。",
                            "Remote conversation tabs cannot reopen automatically.",
                        )),
                    )
                } else {
                    (&[RestoreTabs, SkipTabs], None)
                }
            };
        Some(Confirmation {
            tag: &ready.tag,
            choices,
            notice,
            saved_path: None,
            summary: if full {
                tr(
                    "更新将重启本地服务。",
                    "This update will restart the local service.",
                )
            } else {
                tr(
                    "只重启桌面，服务和数据不变。",
                    "Only Desktop will restart. The service and your data stay in place.",
                )
            },
        })
    }

    pub(crate) fn restart_for_update(
        &mut self,
        mode: RestartMode,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_restart_for_update(mode, cx) {
            return;
        }
        #[cfg(any(target_os = "linux", test))]
        if mode == RestartMode::CopyPackagePath {
            if let State::SavedPackage { path, .. } = &self.update.state {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                self.report(Notification::new(
                    Source::Local,
                    Kind::Transient,
                    Level::Success,
                    None,
                    tr("已复制安装包路径", "Package path copied"),
                ));
                cx.notify();
            }
            return;
        }
        #[cfg(target_os = "linux")]
        if mode == RestartMode::RevealPackage {
            let Some(plan) = self.update.plan.clone() else {
                return;
            };
            let State::Ready(ready) = std::mem::replace(&mut self.update.state, State::Verify)
            else {
                return;
            };
            self.menu = None;
            let save = cx
                .background_executor()
                .spawn(async move { ready.save_package(&plan) });
            cx.spawn(async move |view, cx| {
                let result = save.await;
                let _ = view.update(cx, |s, cx| {
                    if let Some(path) = s.finish_package_save(result) {
                        cx.reveal_path(path);
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return;
        }
        if matches!(&self.update.state, State::Ready(ready) if ready.kind == UpdateKind::FullBundle)
        {
            if let Some(plan) = self.update.plan.clone() {
                self.check_update_service(plan, Some(mode), w, cx);
            }
        } else {
            self.start_update_restart(mode, w, cx);
        }
    }

    fn check_update_service(
        &mut self,
        plan: Plan,
        restart: Option<RestartMode>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update.service = ServiceCheck::Checking;
        let opened = self.opened_menu;
        let inspection = cx
            .background_executor()
            .spawn(async move { service::inspect(&plan.state_dir, &plan.install) });
        cx.spawn_in(w, async move |view, cx| {
            let status = inspection.await;
            let _ = view.update_in(cx, |s, w, cx| {
                if s.opened_menu != opened || !s.update_menu_open() {
                    return;
                }
                s.update.service = match status {
                    Ok(Inspection::Clear) => ServiceCheck::Clear,
                    Ok(Inspection::Foreign) => ServiceCheck::Blocked(tr("本地服务来自其他安装目录。", "The local service is running from another installation.").into()),
                    Ok(Inspection::Active(n)) => ServiceCheck::Blocked(format!("{} {n}", tr("请等待活动任务结束，当前任务数：", "Wait for active work to finish. Active conversations:"))),
                    Ok(Inspection::OtherClients) => ServiceCheck::Blocked(tr("请关闭其他连接到本地服务的窗口、终端或远程客户端。", "Disconnect other windows, terminals or remote clients first.").into()),
                    Err(error) => {
                        eprintln!("Desktop update service inspection: {error:#}");
                        ServiceCheck::Blocked(tr("无法检查本地服务。请重新打开更新菜单重试。", "Could not check the local service. Reopen the update menu to retry.").into())
                    }
                };
                if let Some(mode) = restart
                    && matches!(s.update.service, ServiceCheck::Clear)
                    && s.can_restart_for_update(mode, cx)
                {
                    s.start_update_restart(mode, w, cx);
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn can_restart_for_update(&mut self, mode: RestartMode, cx: &App) -> bool {
        let Some(confirmation) = self.update_confirmation(cx) else {
            return false;
        };
        if !confirmation.choices.contains(&mode) {
            self.update_report(
                confirmation
                    .notice
                    .unwrap_or_else(|| {
                        tr(
                            "重启选项已变化，请重新打开更新菜单。",
                            "Restart options changed. Reopen the update menu.",
                        )
                    })
                    .into(),
            );
            return false;
        }
        true
    }

    fn start_update_restart(&mut self, mode: RestartMode, w: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.update.plan.as_ref() else {
            return;
        };
        #[cfg(target_os = "linux")]
        let reservation = match plan.reserve_image() {
            Ok(reservation) => reservation,
            Err(error) => {
                eprintln!("Desktop update reservation: {error:#}");
                self.update.service = ServiceCheck::Blocked(
                    if matches!(
                        error.downcast_ref::<std::fs::TryLockError>(),
                        Some(std::fs::TryLockError::WouldBlock)
                    ) {
                        tr(
                            "此 AppImage 正在使用。请先关闭其他窗口或等待更新完成。",
                            "AppImage in use. Close other windows or wait for the update.",
                        )
                    } else {
                        tr(
                            "无法锁定此 AppImage，尚未重启。",
                            "Could not lock this AppImage. Desktop has not restarted.",
                        )
                    }
                    .into(),
                );
                cx.notify();
                return;
            }
        };
        if let Err(error) = self.checkpoint_update_restart(cx) {
            self.update_report(format!(
                "{}: {error:#}",
                tr(
                    "无法保存桌面状态，尚未重启。",
                    "Could not save Desktop state; restart was not started.",
                )
            ));
            return;
        }
        let State::Ready(ready) = std::mem::replace(&mut self.update.state, State::Restarting)
        else {
            return;
        };
        match ready.start(
            plan,
            mode,
            #[cfg(target_os = "linux")]
            reservation,
        ) {
            Ok(()) => w.remove_window(),
            Err(err) => {
                self.update.state = State::Unavailable(format!("{err:#}"));
                self.menu = None;
                cx.notify();
            }
        }
    }
}
