use super::*;
use crate::desktop::Chat;
use bot_art::{Mood, avatar};
use e_native_ui::components::tooltip;
use e_runtime::bot::{Profile, TaskState};
use std::{collections::HashMap, path::PathBuf};

mod profile;
mod status;
mod tasks;
pub(crate) use tasks::BotFrame;

const BADGE_NORMAL: Duration = Duration::from_secs(10);
const BADGE_CYCLE: Duration = Duration::from_secs(13);
const BADGE_FADE: Duration = Duration::from_millis(150);

#[derive(Default)]
pub(crate) struct BotUi {
    pub(crate) roots: HashMap<PathBuf, PathBuf>,
    pub(crate) resolving: bool,
    pub(crate) pending: Option<Key>,
    pub(crate) index: std::rc::Rc<e_agent_store::offline::BotIndex>,
    pub(super) sheet: Option<profile::Sheet>,
}

pub(super) fn height(normal: f32, bot: bool) -> f32 {
    if bot { normal + 4. } else { normal }
}

pub(super) struct Activity {
    mood: Mood,
    emoji: &'static str,
    label: String,
    busy: bool,
}

impl Activity {
    fn new(chat: &Chat) -> Self {
        Self::from_status(chat, chat.session.status)
    }

    fn from_status(chat: &Chat, status: Status) -> Self {
        let (mood, emoji, label, busy) = match status {
            Status::Blocked => (
                Mood::Wait,
                "⏳",
                tr("需要处理", "Needs attention").into(),
                false,
            ),
            Status::Failed => (Mood::Error, "⚠️", tr("任务失败", "Failed").into(), false),
            _ if chat.session.connection_error.is_some() => (
                Mood::Error,
                "⚠️",
                tr("连接失败", "Connection failed").into(),
                false,
            ),
            Status::Working if chat.transcript.timing_tools => return Self::working(),
            Status::Working => (Mood::Think, "🤔", tr("正在思考…", "Thinking…").into(), true),
            Status::ChildrenOnly => return Self::working(),
            Status::Unread => (Mood::Done, "", tr("有新消息", "New message").into(), false),
            Status::Idle if chat.composer.editor.is_none() => {
                (Mood::Sleep, "", String::new(), false)
            }
            Status::Idle => (Mood::Idle, "", String::new(), false),
        };
        Self {
            mood,
            emoji,
            label,
            busy,
        }
    }

    fn working() -> Self {
        Self {
            mood: Mood::Work,
            emoji: "🛠️",
            label: tr("正在处理…", "Working…").into(),
            busy: true,
        }
    }

    fn badge(&self, key: Key, w: &mut Window, cx: &App) -> Div {
        row()
            .flex_none()
            .gap(px(4.))
            .text_size(px(13.))
            .when(self.mood == Mood::Done, |r| {
                r.child(
                    glyph(Glyph::CircleCheck, 13.)
                        .text_color(rgb(crate::theme::colors(cx).success)),
                )
            })
            .when(!self.emoji.is_empty(), |r| r.child(self.emoji))
            .when(self.busy, |r| r.child(dots(key, w, cx)))
    }
}

fn dots(key: Key, w: &mut Window, cx: &App) -> Div {
    let phase = if cx.reduce_motion() || !w.is_window_active() {
        0.
    } else {
        w.request_animation_frame();
        w.with_global_id(("bot-work-dots", key).into(), |id, w| {
            w.with_element_state(id, |start: Option<Instant>, _| {
                let start = start.unwrap_or_else(Instant::now);
                (start.elapsed().as_secs_f32(), start)
            })
        })
    };
    row().gap(px(2.)).children((0..3).map(|i| {
        let t = (phase - i as f32 * 0.12).rem_euclid(1.2);
        let dy = (t.min(0.45) / 0.45 * std::f32::consts::PI).sin() * 2.;
        div()
            .relative()
            .top(px(if cx.reduce_motion() { 0. } else { dy }))
            .size(px(2.))
            .rounded_full()
            .bg(rgb(crate::theme::colors(cx).text_secondary))
    }))
}

fn unread_badge(count: u64, cx: &App) -> Option<Div> {
    if count == 0 {
        return None;
    }
    let colors = e_native_ui::theme::palette(e_native_ui::theme::Preset::Ferra, cx);
    let label = if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    };
    Some(
        row()
            .absolute()
            .top(px(-6.))
            .right(px(2.))
            .h(px(14.))
            .min_w(px(14.))
            .px(px(3.))
            .justify_center()
            .rounded_full()
            .bg(rgb(colors.link_hover))
            .text_color(rgb(colors.panel))
            .text_size(px(10.))
            .line_height(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label),
    )
}

struct AssignmentActivity {
    working: usize,
    alert: Option<Status>,
}

impl Desktop {
    fn assignment_activity(&self, profile: &Profile) -> AssignmentActivity {
        let mut activity = AssignmentActivity {
            working: 0,
            alert: None,
        };
        for state in self.assignment_states(profile) {
            if state.session_working() {
                activity.working += 1;
            } else if state == Status::Blocked
                || (state == Status::Failed && activity.alert.is_none())
            {
                activity.alert = Some(state);
            }
        }
        activity
    }

    fn bot_activity(&self, key: Key, assignments: &AssignmentActivity) -> Activity {
        let chat = &self.chats[&key];
        let activity = Activity::new(chat);
        if matches!(activity.mood, Mood::Wait | Mood::Error) {
            return activity;
        }
        if let Some(alert) = assignments.alert {
            return Activity::from_status(chat, alert);
        }
        if assignments.working > 0 && matches!(activity.mood, Mood::Idle | Mood::Sleep | Mood::Done)
        {
            return Activity::working();
        }
        activity
    }

    fn bot_badge(
        &self,
        key: Key,
        activity: Activity,
        count: usize,
        w: &mut Window,
        cx: &App,
    ) -> Div {
        let clock = &self.message_clock;
        let now = clock.now();
        let elapsed = w.with_global_id(("bot-badge-cycle", key).into(), |id, w| {
            w.with_element_state(id, |start: Option<Option<Instant>>, _| {
                let start = (count > 0).then(|| start.flatten().unwrap_or(now));
                (start.map(|at| now.saturating_duration_since(at)), start)
            })
        });
        let (alpha, wake) = elapsed.map_or((0., None), |elapsed| {
            let phase = Duration::new(
                elapsed.as_secs() % BADGE_CYCLE.as_secs(),
                elapsed.subsec_nanos(),
            );
            let showing_count = phase >= BADGE_NORMAL;
            let next = if showing_count {
                BADGE_CYCLE
            } else {
                BADGE_NORMAL
            };
            let fade_elapsed = if showing_count {
                phase - BADGE_NORMAL
            } else if elapsed >= BADGE_CYCLE {
                phase
            } else {
                BADGE_FADE
            };
            let progress = if !cx.reduce_motion() && fade_elapsed < BADGE_FADE {
                w.request_animation_frame();
                let t = fade_elapsed.as_secs_f32() / BADGE_FADE.as_secs_f32();
                t * t * (3. - 2. * t)
            } else {
                1.
            };
            let alpha = if showing_count {
                progress
            } else {
                1. - progress
            };
            (alpha, Some(next - phase))
        });
        let layer = || row().absolute().inset_0().justify_end();
        row()
            .relative()
            .flex_none()
            .w(px(36.))
            .h(px(20.))
            .when_some(wake, |slot, after| clock.wake_after(slot, after))
            .when(alpha < 1., |slot| {
                slot.child(
                    layer()
                        .opacity(1. - alpha)
                        .child(activity.badge(key, w, cx)),
                )
            })
            .when(alpha > 0., |slot| {
                slot.child(
                    layer()
                        .opacity(alpha)
                        .gap(px(4.))
                        .text_size(px(13.))
                        .text_color(rgb(crate::theme::colors(cx).text_secondary))
                        .child(clock.spinner(13., cx))
                        .child(count.to_string()),
                )
            })
    }

    pub(super) fn bot_tab(
        &self,
        key: Key,
        profile: &Profile,
        w: &mut Window,
        cx: &mut Cx,
    ) -> AnyElement {
        let activity = self.bot_activity(key, &self.assignment_activity(profile));
        avatar(profile, activity.mood, 16., w, cx)
    }

    pub(super) fn bot_row(
        &self,
        row_view: Stateful<Div>,
        key: Key,
        profile: &Profile,
        bg: Rgba,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let c = crate::theme::colors(cx);
        let assignments = self.assignment_activity(profile);
        let activity = self.bot_activity(key, &assignments);
        let icon = avatar(profile, activity.mood, 20., w, cx);
        let unread = self
            .bot_unread
            .get(&profile.id)
            .map_or(0, |view| view.count);
        let label = activity.label.clone();
        let badge = self
            .bot_badge(key, activity, assignments.working, w, cx)
            .id(("bot-status", key))
            .when(!label.is_empty(), |r| r.tooltip(tooltip(label)));
        let line = row_view
            .pl(px(7.))
            .pr(px(10.))
            .cursor_pointer()
            .bg(bg)
            .rounded(px(crate::theme::radius(cx).md.into()))
            .text_color(rgb(c.text))
            .child(
                row()
                    .id(("bot-avatar", key))
                    .flex_none()
                    .w(px(27.))
                    .h_full()
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .child(icon)
                            .children(unread_badge(unread, cx)),
                    )
                    .tooltip(tooltip(tr("更换头像", "Change avatar")))
                    .on_click(click(cx, move |s, w, cx| {
                        s.open_bot_profile(key, true, w, cx)
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .mr(px(7.))
                    .truncate()
                    .min_w_0()
                    .child(profile.name.clone()),
            )
            .child(badge)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    s.session_context(key, w, cx);
                }),
            );
        Source::Session(key).bind(line, false, cx)
    }
}

const NAME_HEIGHT: f32 = 29.;
const HEAD_GAP: f32 = 6.;
const HEAD_TOP: f32 = 5.;
const FADE: f32 = 28.;

fn halftone(bounds: Bounds<Pixels>, face: f32, panel: u32, w: &mut Window) {
    // Sample both silhouettes on one staggered screen so the dots meet without a seam.
    let half = f32::from(bounds.size.width) / 2.;
    let height = f32::from(bounds.size.height);
    let origin = point(bounds.center().x, bounds.top());
    let pitch = 5.;
    let step = pitch * 0.866;
    let r = NAME_HEIGHT / 2.;
    let columns = ((half + FADE) / pitch).ceil() as i32;
    for row in -2..=((height + FADE) / step).ceil() as i32 {
        let y = row as f32 * step;
        for col in -columns..=columns {
            let x = (col as f32 + (row & 1) as f32 * 0.5) * pitch;
            let avatar = x.hypot(y - face / 2.) - face / 2.;
            let name = (x.abs() - half + r).max(0.).hypot(y - height + r) - r;
            let distance = avatar.min(name);
            if !(-4.0..FADE).contains(&distance) {
                continue;
            }
            let t = ((distance - 5.) / (FADE - 5.)).clamp(0., 1.);
            let radius = px(3.5 * (1. - t));
            let center = origin + point(px(x), px(y));
            let dot = Bounds::new(
                center - point(radius, radius),
                gpui::size(radius * 2., radius * 2.),
            );
            w.paint_quad(gpui::fill(dot, rgb(panel)).corner_radii(radius));
        }
    }
}

pub(super) fn head(
    k: Key,
    bot: &BotFrame,
    width: f32,
    w: &mut Window,
    cx: &mut Cx,
) -> (Div, Pixels) {
    let c = crate::theme::colors(cx);
    let size = if width < 440. { 42. } else { 50. };
    let icon = avatar(&bot.profile, bot.activity.mood, size, w, cx);
    let controls = column()
        .absolute()
        .top(px(HEAD_TOP))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    halftone(bounds, size, c.panel, w);
                },
            )
            .absolute()
            .inset_0(),
        )
        .items_center()
        .gap(px(HEAD_GAP))
        .max_w(px((width * 0.44).min(180.)))
        .child(
            div()
                .id(("bot-head-face", k))
                .block_mouse_except_scroll()
                .rounded_full()
                .bg(rgb(c.panel))
                .cursor_pointer()
                .child(icon)
                .tooltip(tooltip(tr("更换头像", "Change avatar")))
                .on_click(click(cx, move |s, w, cx| {
                    s.open_bot_profile(k, true, w, cx)
                })),
        )
        .child(
            row()
                .id(("bot-head-name", k))
                .block_mouse_except_scroll()
                .rounded_full()
                .max_w_full()
                .h(px(NAME_HEIGHT))
                .pl(px(12.))
                .pr(px(7.))
                .gap(px(3.))
                .border_1()
                .border_color(rgb(c.border).opacity(0.75))
                .bg(rgb(c.panel))
                .text_size(type_size(14.))
                .cursor_pointer()
                .hover(move |r| r.bg(rgb(c.hover)))
                .child(div().min_w_0().truncate().child(bot.profile.name.clone()))
                .child(glyph(Glyph::ChevronRight, 13.).text_color(rgb(c.text_secondary)))
                .tooltip(tooltip(tr("编辑 Bot 资料", "Edit Bot profile")))
                .on_click(click(cx, move |s, w, cx| {
                    s.open_bot_profile(k, false, w, cx)
                })),
        );
    (
        controls,
        px(HEAD_TOP + size + HEAD_GAP + NAME_HEIGHT + FADE),
    )
}
