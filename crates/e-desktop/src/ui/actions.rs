use super::*;
use crate::desktop::actions::{ActionKind, Animation as Effect, Button, Phase};
use e_native_ui::{
    components::{
        action::{TOOL_HEIGHT, icon_button},
        motion::hover_state,
        tooltip,
    },
    lucide_path,
};

impl Button {
    pub(super) fn label(&self) -> String {
        let state = match self.phase {
            Phase::Idle if self.action.kind == ActionKind::Process => tr("启动", "Start"),
            Phase::Idle => tr("运行", "Run"),
            Phase::Starting => tr("启动中", "Starting"),
            Phase::Running if self.can_stop() => tr("运行中，点击停止", "Running, click to stop"),
            Phase::Running => tr("运行中", "Running"),
            Phase::Stopping => tr("正在停止", "Stopping"),
        };
        format!("{} · {state}", self.action.name)
    }
}

pub(super) fn toolbar(
    chat: Key,
    buttons: &[Button],
    room: f32,
    secondary_opacity: f32,
    w: &mut Window,
    cx: &Cx,
) -> Div {
    let slots = ((room / (TOOL_HEIGHT + 4.)).floor() as usize).max(1);
    let count = if buttons.len() <= slots {
        buttons.len()
    } else {
        slots - 1
    };
    w.with_element_namespace(("workspace-actions", chat), |w| {
        let mut bar = row().flex_none().gap(px(4.));
        for button in &buttons[..count] {
            bar = bar.child(
                action_button(chat, button, w, cx).when(button.phase == Phase::Idle, |b| {
                    b.opacity(secondary_opacity)
                }),
            );
        }
        if count < buttons.len() {
            let label = tr("更多工作区操作", "More workspace actions");
            bar = bar.child(
                icon_button(w, cx, ("more-actions", chat))
                    .opacity(secondary_opacity)
                    .aria_label(label)
                    .tooltip(tooltip(label))
                    .child(glyph(Glyph::Ellipsis, 16.))
                    .on_click(click(cx, move |s, w, cx| {
                        s.popup(Menu::WorkspaceActions(chat, count), w, cx)
                    })),
            );
        }
        bar
    })
}

fn action_button(chat: Key, button: &Button, w: &mut Window, cx: &Cx) -> Stateful<Div> {
    let colors = crate::theme::colors(cx);
    let id = button.id;
    let key = ElementId::from(("action-hover", id));
    let (hover, change) = hover_state(&key, w);
    let action = &button.action;
    let (name, fallback, color, effect) = if button.can_stop() && hover {
        (&action.stop_icon, "square", colors.error, Effect::None)
    } else if button.phase == Phase::Idle {
        let default = if action.kind == ActionKind::Process {
            "play"
        } else {
            "terminal"
        };
        (&action.icon, default, colors.text_secondary, Effect::None)
    } else {
        let color = if button.phase == Phase::Running {
            colors.success
        } else {
            colors.text_secondary
        };
        (
            &action.running_icon,
            "loader-circle",
            color,
            action.running_animation,
        )
    };
    let path = name
        .as_deref()
        .and_then(lucide_path)
        .unwrap_or_else(|| lucide_path(fallback).unwrap());
    let icon = svg().path(path).size(px(16.)).text_color(rgb(color));
    let icon = match if cx.reduce_motion() {
        Effect::None
    } else {
        effect
    } {
        Effect::None => icon.into_any_element(),
        Effect::Spin => icon
            .with_timed_transformation(TimedTransformation::rotation(
                Duration::from_millis(1200),
                Transformation::default(),
            ))
            .into_any_element(),
        Effect::Pulse => icon
            .with_animation(
                ("action-pulse", id),
                Animation::new(Duration::from_millis(1400)).repeat(),
                |icon, t| icon.opacity(0.7 + 0.3 * (t * std::f32::consts::TAU).cos()),
            )
            .into_any_element(),
    };
    let label = button.label();
    let mut tip = format!("{label}\n{}", action.command);
    if button.output.is_some() {
        tip.push_str(tr("\n右键查看输出", "\nRight-click to view output"));
    }
    let enabled = button.phase == Phase::Idle || button.can_stop();
    row().id(key).on_hover(change).child(
        icon_button(w, cx, ("workspace-action", id))
            .aria_label(label)
            .tooltip(move |w, cx| {
                let width = (w.rem_size() * 28.).min(w.viewport_size().width * 0.8);
                component::tooltip::Tooltip::new(tip.clone())
                    .max_w(width)
                    .whitespace_normal()
                    .build(w, cx)
            })
            .child(icon)
            .when(!enabled, |b| b.cursor_default())
            .when(enabled, |b| {
                b.on_click(click(cx, move |s, w, cx| {
                    s.invoke_action(chat, id, false, w, cx)
                }))
            })
            .when_some(button.output, |b, output| {
                b.on_mouse_up(
                    MouseButton::Right,
                    cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.show_action_output(chat, output, w, cx);
                    }),
                )
            }),
    )
}
