use super::{
    Discovery, LOCAL_RECHECK, Offer, Plan, REMOTE_RECHECK, RestartMode,
    worker::{PrepareError, Prepared, Progress},
};
use crate::{
    desktop::Desktop,
    i18n::tr,
    notifications::{Kind, Level, Notification, Source},
    ui::Menu,
};
use e_native_ui::components::{action::ghost_button, tooltip};
use std::{f32::consts::TAU, time::Duration};
use yummy_gpui::kit::*;

#[derive(Default)]
enum State {
    #[default]
    Quiet,
    Checking,
    Available(Box<Offer>),
    Transfer(u8),
    Verify,
    Ready(Prepared),
    RetryTransfer(Box<Offer>, String),
    Unavailable(String),
    Restarting,
}

#[derive(Default)]
pub(crate) struct UpdateUi {
    plan: Option<Plan>,
    state: State,
    outcome: Option<String>,
}

impl UpdateUi {
    pub(super) fn new(plan: Plan, outcome: Option<String>) -> Self {
        Self {
            plan: Some(plan),
            outcome,
            ..Self::default()
        }
    }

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
    pub notice: Option<&'static str>,
}

impl RestartMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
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
                        if matches!(s.update.state, State::Quiet) {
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
        let local = plan.source.local();
        let check = cx.background_executor().spawn(async move { plan.check() });
        cx.spawn(async move |view, cx| {
            let next = match check.await {
                Ok(Discovery::Current) => State::Quiet,
                Ok(Discovery::Offered(offer)) => State::Available(offer),
                Ok(Discovery::Blocked(reason)) => State::Unavailable(reason),
                Err(error) if local || manual => State::Unavailable(format!("{error:#}")),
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

    fn click_update(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.update.plan.clone() else {
            return;
        };
        match &self.update.state {
            State::Ready(_) => {
                self.popup(Menu::DesktopUpdate, w, cx);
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
                format!(
                    "{} · {}",
                    if local {
                        tr("复制更新", "Copy update")
                    } else {
                        tr("下载更新", "Download update")
                    },
                    offer.candidate.tag
                ),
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
                    tr("已验证，准备重启", "Verified and ready to restart"),
                    ready.tag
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
        let State::Ready(ready) = &self.update.state else {
            return None;
        };
        let (choices, notice): (&[_], _) = if let Some(reason) = self.update_restart_blocker(cx) {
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
        })
    }

    pub(crate) fn restart_for_update(
        &mut self,
        mode: RestartMode,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(confirmation) = self.update_confirmation(cx) else {
            return;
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
            return;
        }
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
        let Some(plan) = self.update.plan.as_ref() else {
            return;
        };
        let State::Ready(ready) = std::mem::replace(&mut self.update.state, State::Restarting)
        else {
            return;
        };
        match ready.start(plan, mode) {
            Ok(()) => w.remove_window(),
            Err(err) => {
                self.update.state = State::Unavailable(format!("{err:#}"));
                self.menu = None;
                cx.notify();
            }
        }
    }
}
