use super::*;
use crate::desktop::alerts::{Mode, Preferences};
use e_native_ui::components::form::{StepValue, StepperIds, stepper};

impl Desktop {
    pub(super) fn alert_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let mut prefs = self.alerts.preferences;
        let modes = [
            #[cfg(any(windows, target_os = "macos"))]
            (Mode::System, tr("系统提示", "System")),
            (Mode::Sound, tr("仅声音提示", "Sound only")),
            (Mode::Off, tr("关闭", "Off")),
        ];
        let selected = modes
            .iter()
            .position(|(mode, _)| *mode == prefs.mode)
            .unwrap_or(modes.len() - 1);
        let options = Segments::new("alert-mode", selected, w);
        let mut tabs = options.container(cx);
        for (i, (mode, name)) in modes.into_iter().enumerate() {
            tabs = tabs.child(
                options
                    .item(i, ("alert-mode-option", i), name, cx)
                    .on_click(click(cx, move |s, _, _| s.alerts.configure(mode))),
            );
        }
        let mut area = column()
            .flex_none()
            .gap(px(10.))
            .mt(px(10.))
            .child(section(tr("通知", "Notifications"), cx))
            .child(tabs);
        if prefs.mode == Mode::Off {
            return area;
        }
        type Switch = fn(&mut Preferences) -> &mut bool;
        let switches: [(&str, Switch); 4] = [
            (tr("任务完成", "Task completed"), |p| &mut p.completed),
            (tr("任务失败", "Task failed"), |p| &mut p.failed),
            (tr("等待审批", "Approval needed"), |p| &mut p.approval),
            (tr("等待回答", "Question pending"), |p| &mut p.question),
        ];
        for (i, (name, field)) in switches.into_iter().enumerate() {
            area = area.child(
                Toggle::new(("alert-kind", i), name, *field(&mut prefs)).on_toggle(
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
        if prefs.mode == Mode::Sound {
            let choices = Segments::new("alert-tone", usize::from(prefs.soft), w);
            let mut tones = choices.container(cx);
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
            let label = tr("音量", "Volume");
            let volume = stepper(
                StepperIds {
                    value: "alert-volume".into(),
                    decrease: "alert-quieter".into(),
                    increase: "alert-louder".into(),
                },
                label,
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
                .child(property(tr("提示音", "Tone"), tones, narrow, cx))
                .child(property(label, volume, narrow, cx));
        } else {
            let status = match self.alerts.allowed {
                Some(true) => tr("系统通知已允许", "System notifications allowed"),
                Some(false) => tr(
                    "请在系统设置中允许通知",
                    "Allow notifications in system settings",
                ),
                None => tr(
                    "发送测试通知可检查系统权限",
                    "Send a test notification to check permission",
                ),
            };
            area = area.child(description(status, cx));
        }
        let test = if prefs.mode == Mode::Sound {
            tr("试听", "Preview sound")
        } else {
            tr("发送测试通知", "Send test notification")
        };
        area.child(
            row().child(
                button(w, cx, "alert-test")
                    .child(test)
                    .on_click(click(cx, |s, _, _| s.alerts.preview())),
            ),
        )
    }
}
