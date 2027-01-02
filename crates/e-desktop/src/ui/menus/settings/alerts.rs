use super::*;
use crate::desktop::alerts::{Mode, Preferences};
use e_native_ui::components::form::{StepValue, StepperIds, stepper};

pub(in crate::ui::menus) fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::System => tr("系统提示", "System"),
        Mode::Sound => tr("仅声音提示", "Sound only"),
        Mode::Off => tr("关闭", "Off"),
    }
}

pub(in crate::ui::menus) fn mode_selector(
    current: Mode,
    select: fn(&mut Desktop, Mode),
    w: &mut Window,
    cx: &Cx,
) -> Div {
    let modes = [
        #[cfg(any(windows, target_os = "macos"))]
        Mode::System,
        Mode::Sound,
        Mode::Off,
    ];
    let selected = modes
        .iter()
        .position(|mode| *mode == current)
        .unwrap_or(modes.len() - 1);
    let options = Segments::settings("alert-mode", selected, w);
    let mut tabs = options
        .container(cx)
        .w(rems(7.5 * modes.len() as f32))
        .max_w_full();
    for (i, mode) in modes.into_iter().enumerate() {
        tabs = tabs.child(
            options
                .item(i, ("alert-mode-option", i), mode_label(mode), cx)
                .on_click(click(cx, move |s, _, _| select(s, mode))),
        );
    }
    tabs
}

impl Desktop {
    pub(super) fn alert_settings(
        &self,
        narrow: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> (AnyElement, Option<Div>) {
        let mut prefs = self.alerts.preferences;
        let tabs = mode_selector(prefs.mode, |s, mode| s.alerts.configure(mode), w, cx);
        let alerts = if prefs.mode == Mode::Off {
            let (icon, title) = Group::Alerts.heading();
            property_row(label(icon, title), tabs, narrow).into_any_element()
        } else {
            self.settings_view
                .parent_row(Group::Alerts, None, tabs, narrow, cx)
                .into_any_element()
        };
        if prefs.mode == Mode::Off || !self.settings_view.expanded(Group::Alerts) {
            return (alerts, None);
        }
        let mut area = card(cx);
        type Switch = fn(&mut Preferences) -> &mut bool;
        let switches: [(&str, Switch); 4] = [
            (tr("任务完成", "Task completed"), |p| &mut p.completed),
            (tr("任务失败", "Task failed"), |p| &mut p.failed),
            (tr("等待审批", "Approval needed"), |p| &mut p.approval),
            (tr("等待回答", "Question pending"), |p| &mut p.question),
        ];
        for (i, (name, field)) in switches.into_iter().enumerate() {
            area = area.when(i != 0, |a| a.child(surface::divider(cx))).child(
                switch_row(
                    ("alert-kind", i),
                    name,
                    div().child(name),
                    *field(&mut prefs),
                )
                .on_toggle(
                    w,
                    cx,
                    click(cx, move |s, _, _| {
                        let value = field(&mut s.alerts.preferences);
                        *value = !*value;
                        s.alerts.configure(s.alerts.preferences.mode);
                    }),
                ),
            );
        }
        area = area.child(surface::divider(cx));
        let test = if prefs.mode == Mode::Sound {
            tr("试听", "Preview sound")
        } else {
            tr("发送测试通知", "Send test notification")
        };
        let preview = button(w, cx, "alert-test")
            .child(test)
            .on_click(click(cx, |s, _, _| s.alerts.preview()));
        if prefs.mode == Mode::Sound {
            let choices = Segments::settings("alert-tone", usize::from(prefs.soft), w);
            let mut tones = choices.container(cx).w(rems(12.)).max_w_full();
            for (i, name) in [tr("清脆", "Bright"), tr("柔和", "Soft")]
                .into_iter()
                .enumerate()
            {
                tones = tones.child(
                    choices
                        .item(i, ("alert-tone-choice", i), name, cx)
                        .on_click(click(cx, move |s, _, _| s.alerts.preferences.soft = i == 1)),
                );
            }
            let volume_label = tr("音量", "Volume");
            let volume = stepper(
                StepperIds {
                    value: "alert-volume".into(),
                    decrease: "alert-quieter".into(),
                    increase: "alert-louder".into(),
                },
                volume_label,
                StepValue {
                    value: prefs.volume.into(),
                    range: 0..=100,
                    unit: "%",
                },
                w,
                cx,
                |delta| {
                    click(cx, move |s, _, _| {
                        let volume = &mut s.alerts.preferences.volume;
                        *volume = (i16::from(*volume) + delta * 5).clamp(0, 100) as u8;
                    })
                },
            );
            area = area
                .child(surface::property_row(
                    label(Glyph::AudioLines, tr("提示音", "Tone")),
                    choice_buttons().child(tones).child(preview),
                    narrow,
                ))
                .child(surface::divider(cx))
                .child(surface::property_row(
                    label(Glyph::SlidersHorizontal, volume_label),
                    volume,
                    narrow,
                ));
        } else {
            let title = tr("通知权限", "Notification permission");
            let label =
                column()
                    .gap(px(2.5))
                    .child(title)
                    .when_some(self.alerts.allowed, |d, allowed| {
                        let status = if allowed {
                            tr("系统通知已允许", "System notifications allowed")
                        } else {
                            tr(
                                "请在系统设置中允许通知",
                                "Allow notifications in system settings",
                            )
                        };
                        d.child(description(status, cx).text_size(type_size(12.)))
                    });
            area = area.child(
                self.settings_view.help.row(
                    property_row(label, preview, narrow)
                        .id("notification-permission")
                        .aria_label(title),
                    tr(
                        "发送测试通知可检查系统权限",
                        "Send a test notification to check permission",
                    ),
                    w,
                    cx,
                ),
            );
        }
        (alerts, Some(branch(area, cx)))
    }
}
