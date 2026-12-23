use super::{
    Discovery, LOCAL_RECHECK, Offer, Plan, REMOTE_RECHECK,
    worker::{Prepared, Progress},
};
use crate::{
    desktop::Desktop,
    i18n::tr,
    notifications::{Kind, Level, Notification, Source},
    ui::Menu,
};
use e_native_ui::{
    Glyph,
    components::{
        action::ghost_button,
        feedback::{Indicator, indicator},
        glyph, tooltip,
    },
};
use std::time::Duration;
use yummy_gpui::kit::{prelude::FluentBuilder, *};

#[derive(Default)]
enum State {
    #[default]
    Quiet,
    Checking,
    Available(Box<Offer>),
    Transfer(u8),
    Verify,
    Ready(Prepared),
    Problem(String),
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
                Ok(Discovery::Blocked(reason)) => State::Problem(reason),
                Err(error) if local || manual => State::Problem(format!("{error:#}")),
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
            State::Problem(reason) => {
                self.update_report(reason.clone());
                self.check_update(true, cx);
            }
            State::Available(_) => {
                let State::Available(offer) =
                    std::mem::replace(&mut self.update.state, State::Transfer(0))
                else {
                    unreachable!()
                };
                let (tx, rx) = async_channel::bounded(4);
                let task = cx.background_executor().spawn(async move {
                    Prepared::prepare(&plan, &offer, |p| {
                        let _ = tx.send_blocking(p);
                    })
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
                    let finished = task.await;
                    let _ = view.update(cx, |s, cx| {
                        s.update.state = match finished {
                            Ok(ready) => State::Ready(ready),
                            Err(err) => State::Problem(format!("{err:#}")),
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
        let working = || {
            if cx.reduce_motion() {
                div().child(glyph(Glyph::LoaderCircle, 13.).text_color(rgb(colors.warning)))
            } else {
                indicator(Indicator::Working, cx)
            }
        };
        let (phase, icon, label) = match &self.update.state {
            State::Available(offer) => (
                "desktop-update-available",
                div().child(glyph(Glyph::ArrowDown, 15.).text_color(rgb(colors.accent))),
                format!(
                    "{} · {}",
                    if local {
                        tr("复制更新", "Copy update")
                    } else {
                        tr("下载更新", "Download update")
                    },
                    offer.candidate.tag
                ),
            ),
            State::Transfer(n) => (
                "desktop-update-transfer",
                working(),
                format!(
                    "{} {n}%",
                    if local {
                        tr("正在复制…", "Copying…")
                    } else {
                        tr("正在下载…", "Downloading…")
                    }
                ),
            ),
            State::Verify => (
                "desktop-update-verify",
                working(),
                tr("正在验证签名和文件…", "Verifying signature and files…").into(),
            ),
            State::Ready(ready) => (
                "desktop-update-ready",
                indicator(Indicator::Complete, cx),
                format!(
                    "{} · {}",
                    tr("已验证，准备重启", "Verified and ready to restart"),
                    ready.tag
                ),
            ),
            State::Problem(reason) => (
                "desktop-update-problem",
                indicator(Indicator::Blocked, cx),
                format!(
                    "{}: {reason}",
                    tr("无法更新，点击重试", "Cannot update; click to retry")
                ),
            ),
            _ => return None,
        };
        let label: SharedString = label.into();
        let actionable = matches!(
            self.update.state,
            State::Available(_) | State::Ready(_) | State::Problem(_)
        );
        Some(
            ghost_button(w, cx, phase)
                .px(px(5.))
                .w(px(24.))
                .justify_center()
                .role(Role::Button)
                .aria_label(label.clone())
                .tooltip(tooltip(label))
                .child(icon)
                .when(actionable, |el| {
                    el.on_click(cx.listener(|s, _, w, cx| s.click_update(w, cx)))
                }),
        )
    }

    pub(crate) fn update_confirmation(&self, cx: &App) -> Option<(String, Option<&'static str>)> {
        let State::Ready(ready) = &self.update.state else {
            return None;
        };
        Some((ready.tag.clone(), self.update_restart_blocker(cx)))
    }

    pub(crate) fn restart_for_update(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(reason) = self.update_restart_blocker(cx) {
            self.update_report(reason.to_owned());
            return;
        }
        let Some(plan) = self.update.plan.as_ref() else {
            return;
        };
        let State::Ready(ready) = std::mem::replace(&mut self.update.state, State::Restarting)
        else {
            return;
        };
        match ready.start(plan) {
            Ok(()) => w.remove_window(),
            Err(err) => {
                self.update.state = State::Problem(format!("{err:#}"));
                self.menu = None;
                cx.notify();
            }
        }
    }
}
