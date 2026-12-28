use super::*;
use crate::port::Item;
use e_runtime::bot::{SessionLink, Snapshot};
use std::{borrow::Cow, collections::HashSet};

fn sessions<'a>(
    owner: &str,
    snapshot: &'a Snapshot,
    dispatches: impl Iterator<Item = &'a SessionLink>,
) -> Vec<Cow<'a, SessionLink>> {
    let mut seen = HashSet::new();
    let mut links = Vec::new();
    for task in &snapshot.tasks {
        if task.owner == owner && seen.insert(&task.target) {
            links.push(Cow::Owned(SessionLink::from(task)));
        }
    }
    for link in dispatches {
        if link.owner == owner && seen.insert(&link.target) {
            links.push(Cow::Borrowed(link));
        }
    }
    links
}

impl BotFrame {
    pub(in crate::ui) fn status_panel(
        &self,
        key: Key,
        chat: &Chat,
        width: f32,
        branches: &Branches,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let panel = chat.panels.status.as_ref().unwrap();
        let links =
            sessions(
                &self.profile.id,
                &self.snapshot,
                panel.dispatches.iter().rev().filter_map(|&i| {
                    match chat.transcript.items.get(i)? {
                        Item::BotDispatch(link) => Some(link),
                        _ => None,
                    }
                }),
            );
        let colors = crate::theme::colors(cx);
        let radius = px(crate::theme::radius(cx).md.into());
        let header = |group: &'static str, title: &'static str, count: usize, open: bool| {
            row()
                .id((group, key))
                .w_full()
                .flex_none()
                .py(px(7.))
                .px(px(6.))
                .gap(px(8.))
                .rounded(radius)
                .cursor_pointer()
                .text_size(type_size(13.))
                .text_color(rgb(colors.text))
                .hover(move |s| s.bg(rgb(colors.hover).opacity(NAV_HOVER)))
                .aria_label(format!("{title} {count}"))
                .child(
                    glyph(
                        if open {
                            Glyph::ChevronDown
                        } else {
                            Glyph::ChevronRight
                        },
                        14.,
                    )
                    .text_color(rgb(colors.text_secondary)),
                )
                .child(title)
                .child(
                    div()
                        .text_size(type_size(11.))
                        .text_color(rgb(colors.text_secondary))
                        .child(count.to_string()),
                )
        };
        let files = &panel.files.documents;
        let mut list = column()
            .id(("bot-status", key))
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(7.))
            .py(px(9.))
            .overflow_y_scroll()
            .track_scroll(&panel.scroll)
            .child(
                header(
                    "bot-sessions",
                    tr("会话", "Sessions"),
                    links.len(),
                    !panel.sessions_folded,
                )
                .on_click(click(cx, move |s, _, _| {
                    if let Some(panel) =
                        s.chats.get_mut(&key).and_then(|c| c.panels.status.as_mut())
                    {
                        panel.sessions_folded = !panel.sessions_folded;
                    }
                })),
            );
        if !panel.sessions_folded {
            for link in &links {
                list = list.child(w.with_element_namespace(link.target.clone(), |w| {
                    self.session_row(key, link, width, branches, w, cx)
                }));
            }
        }
        list = list.child(
            header(
                "bot-attachments",
                tr("附件", "Attachments"),
                files.len(),
                panel.attachments_open,
            )
            .mt(px(16.))
            .on_click(click(cx, move |s, _, _| {
                if let Some(panel) = s.chats.get_mut(&key).and_then(|c| c.panels.status.as_mut()) {
                    panel.attachments_open = !panel.attachments_open;
                }
            })),
        );
        if panel.attachments_open {
            for (i, doc) in files.iter().enumerate() {
                list = list.child(files::status_file(i, doc, w, cx));
            }
        }
        div().flex().flex_col().flex_1().min_h_0().child(list)
    }
}
