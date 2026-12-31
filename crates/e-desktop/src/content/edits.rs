use super::*;
use crate::desktop::{Chat, Desktop};
use e_runtime::tool_observation::Operation;
use std::{collections::BTreeMap, ops::Range};

const VISIBLE_FILES: usize = 5;
const ROW: f32 = 26.;
const ROW_PADDING: f32 = 8.;
const INSET: f32 = 7.;
const ICON: f32 = 13.;
const GAP: f32 = 6.;

#[derive(Default)]
struct Counts {
    added: usize,
    removed: usize,
}

impl Counts {
    fn add(&mut self, diff: &str) {
        let mut lines = diff.lines().peekable();
        let mut in_hunk = false;
        while let Some(line) = lines.next() {
            if line.starts_with("diff --git ") {
                in_hunk = false;
            } else if line.starts_with("@@ ") {
                in_hunk = true;
            } else if !in_hunk
                && line.starts_with("--- ")
                && lines.peek().is_some_and(|next| next.starts_with("+++ "))
            {
                lines.next();
            } else if line.starts_with('+') {
                self.added += 1;
            } else if line.starts_with('-') {
                self.removed += 1;
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Overviews {
    pub pending: Vec<usize>,
    pub cards: BTreeMap<usize, Card>,
}

#[derive(Default)]
pub(crate) struct Card {
    collapsed: bool,
    scroll: ScrollHandle,
    files: BTreeMap<String, Vec<Source>>,
    counts: BTreeMap<String, Counts>,
    counting: Option<Task<()>>,
}

pub(crate) struct Selection {
    pub owner: Source,
    pub path: String,
    sources: Vec<Source>,
}

pub(super) struct Request {
    pub selection: Arc<Selection>,
    inputs: Vec<Input>,
}

impl Request {
    pub fn load(&self, limit: usize) -> ToolDetail {
        let mut fragments = ToolDetail::default();
        for (i, input) in self.inputs.iter().enumerate() {
            let detail = preview_body(input.snapshot.as_deref(), &input.fallback);
            input.visit(&detail, |target, section, text| {
                if target == self.selection.path {
                    fragments.push(section.clone(), text);
                }
            });
            if i + 1 == self.inputs.len() && fragments.raw.is_empty() {
                return detail.into_owned();
            }
            if fragments.raw.len() > limit {
                break;
            }
        }
        fragments
    }
}

struct Input {
    snapshot: Option<Arc<Snapshot>>,
    fallback: ToolDetail,
    single: Option<String>,
}

impl Input {
    fn new(item: &Item) -> Option<Self> {
        let detail = mutation(item)?;
        let Item::Tool { snapshot, .. } = item else {
            return None;
        };
        let mut paths = paths(detail);
        let first = paths.next()?;
        Some(Self {
            snapshot: snapshot.clone(),
            fallback: detail.clone(),
            single: paths.all(|path| path == first).then(|| first.to_owned()),
        })
    }

    fn visit(&self, detail: &ToolDetail, mut visit: impl FnMut(&str, &Section, &str)) {
        let mut previous = None;
        for (range, section) in &detail.sections {
            if let Section::Diff { path: target, .. } = section {
                let path = if target.is_empty() {
                    self.single.as_deref().unwrap_or_default()
                } else {
                    target.as_str()
                };
                let text = &detail.raw[range.clone()];
                // The primary diff can also appear as a target item.
                if previous != Some((section, text)) {
                    visit(path, section, text);
                    previous = Some((section, text));
                }
            }
        }
    }
}

impl Selection {
    pub(super) fn request(self: &Arc<Self>, chat: &Chat) -> Request {
        let t = &chat.transcript;
        let inputs = self
            .sources
            .iter()
            .filter_map(|&source| Input::new(&t.items[t.index.current(source)?]))
            .collect();
        Request {
            selection: self.clone(),
            inputs,
        }
    }
}

fn mutation(item: &Item) -> Option<&ToolDetail> {
    let Item::Tool { detail, .. } = item else {
        return None;
    };
    (detail.succeeded
        && !detail.restored
        && !protected(item)
        && matches!(
            detail.facts.operation,
            Some(Operation::Edit | Operation::Write)
        ))
    .then_some(detail)
}

fn paths(detail: &ToolDetail) -> impl Iterator<Item = &str> {
    detail
        .sections
        .iter()
        .filter_map(|(range, section)| match section {
            Section::Path => Some(&detail.raw[range.clone()]),
            Section::Diff { path, .. } => Some(path.as_str()),
            _ => None,
        })
        .filter(|path| !path.is_empty())
}

impl Card {
    fn count(&mut self, key: u64, token: usize, inputs: Vec<Input>, cx: &mut Context<Desktop>) {
        if inputs.is_empty() {
            return;
        }
        self.counting = Some(cx.spawn(async move |view, cx| {
            let counts = cx
                .background_executor()
                .spawn(async move {
                    let mut counts = BTreeMap::<String, Counts>::new();
                    for input in inputs {
                        let detail = preview_body(input.snapshot.as_deref(), &input.fallback);
                        input.visit(&detail, |path, _, text| {
                            counts.entry(path.to_owned()).or_default().add(text);
                        });
                    }
                    counts
                })
                .await;
            let _ = view.update(cx, |s, cx| {
                if let Some(card) = s
                    .chats
                    .get_mut(&key)
                    .and_then(|chat| chat.transcript.edits.cards.get_mut(&token))
                {
                    card.counts = counts;
                    cx.notify();
                }
            });
        }));
    }
}

impl Chat {
    pub(crate) fn track_edit_rows(&mut self, inserted: &[Range<usize>]) {
        let t = &mut self.transcript;
        for i in inserted.iter().cloned().flatten() {
            if matches!(t.items[i], Item::Tool { .. } | Item::Answer(_)) {
                t.edits.pending.push(t.index.token(i));
            }
        }
    }

    pub(crate) fn finish_edit_overview(&mut self, key: u64, cx: &mut Context<Desktop>) {
        let t = &mut self.transcript;
        if t.edits.pending.is_empty() {
            return;
        }
        let mut card = Card::default();
        let mut inputs = Vec::new();
        let mut anchor = None;
        for token in t.edits.pending.drain(..) {
            let Some(i) = t.index.resolve(token) else {
                continue;
            };
            if let Some(detail) = mutation(&t.items[i]) {
                let source = t.index.source(i);
                for path in paths(detail) {
                    let calls = card.files.entry(path.to_owned()).or_default();
                    if calls.last() != Some(&source) {
                        calls.push(source);
                    }
                }
                if self.remote.is_none()
                    && let Some(input) = Input::new(&t.items[i])
                {
                    inputs.push(input);
                }
                anchor = Some(i);
            } else if matches!(&t.items[i], Item::Answer(a) if !a.text.trim().is_empty()) {
                anchor = Some(i);
            }
        }
        if let Some(i) = anchor
            && !card.files.is_empty()
        {
            t.edits
                .cards
                .retain(|&token, _| t.index.resolve(token).is_some());
            let token = t.index.token(i);
            card.count(key, token, inputs, cx);
            t.edits.cards.insert(token, card);
            self.remeasure_item(i);
        }
    }

    pub(crate) fn clear_edit_overviews(&mut self) {
        self.preview.edit = None;
        for token in std::mem::take(&mut self.transcript.edits).cards.into_keys() {
            if let Some(i) = self.transcript.index.resolve(token) {
                self.remeasure_item(i);
            }
        }
    }

    fn edit_preview(&self, anchor: usize, path: &str) -> Option<(usize, Option<Arc<Selection>>)> {
        let t = &self.transcript;
        let sources = t.edits.cards.get(&anchor)?.files.get(path)?;
        let (i, owner) = sources
            .iter()
            .rev()
            .find_map(|&s| Some((t.index.current(s)?, s)))?;
        let selection = self.remote.is_none().then(|| {
            Arc::new(Selection {
                owner,
                path: path.to_owned(),
                sources: sources.clone(),
            })
        });
        Some((t.index.token(i), selection))
    }
}

impl Overviews {
    pub(super) fn card(
        &self,
        key: u64,
        token: usize,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Option<Stateful<Div>> {
        let card = self.cards.get(&token)?;
        let c = crate::theme::colors(cx);
        let n = card.files.len();
        let title = format!(
            "{n} {}",
            tr(
                "个文件变更",
                if n == 1 {
                    "file changed"
                } else {
                    "files changed"
                }
            )
        );
        let open = fade(("edit-open", token), !card.collapsed, 170., w, cx);
        if open != 0. && open != 1. {
            let view = cx.weak_entity();
            w.on_next_frame(move |_, cx| {
                let _ = view.update(cx, |s, _| {
                    if let Some(chat) = s.chats.get_mut(&key)
                        && let Some(i) = chat.transcript.index.resolve(token)
                    {
                        chat.remeasure_item(i);
                    }
                });
            });
        }
        let header = h_flex()
            .id(("edit-overview", token))
            .debug_selector(|| "edit-overview".into())
            .w_full()
            .gap(px(GAP))
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(c.accent)))
            .child(
                glyph(Glyph::ChevronRight, ICON)
                    .text_color(rgb(c.text_secondary))
                    .rotate(Radians(std::f32::consts::FRAC_PI_2 * open)),
            )
            .child(title)
            .child(
                div()
                    .min_w_0()
                    .text_size(type_size(12.))
                    .text_color(rgb(c.text_secondary))
                    .child(tr("仅包含 Edit 类工具产生的变更", "Edit tools only")),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                if let Some(chat) = s.chats.get_mut(&key)
                    && let Some(i) = chat.transcript.index.resolve(token)
                    && let Some(card) = chat.transcript.edits.cards.get_mut(&token)
                {
                    card.collapsed = !card.collapsed;
                    chat.remeasure_item(i);
                    cx.notify();
                }
            }));
        let (_, background, radius) = Reveal::activity_style(cx);
        let mut body = v_flex()
            .w_full()
            .min_w_0()
            .mt(px(10.))
            .px(px(10.))
            .py(px(8.))
            .rounded(radius)
            .bg(background)
            .text_size(type_size(13.))
            .line_height(type_size(23.))
            .text_color(rgb(c.text))
            .child(header);
        if open > 0. {
            let highlights =
                crate::motion::SlidingHighlights::new(("edit-file-hover", token), None, w);
            let height = ROW * n.min(VISIBLE_FILES) as f32;
            let scrollable = n > VISIBLE_FILES;
            let mut list =
                v_flex()
                    .id("edit-files")
                    .size_full()
                    .min_w_0()
                    .when(scrollable, |list| {
                        list.pr(px(10.))
                            .overflow_y_scroll()
                            .track_scroll(&card.scroll)
                    });
            for (i, path) in card.files.keys().enumerate() {
                let path = path.clone();
                list = list.child(
                    highlights
                        .item(i, h_flex().id(("edit-file", i)))
                        .w_full()
                        .min_w_0()
                        .flex_none()
                        .h(type_size(ROW))
                        .px(px(ROW_PADDING))
                        .gap(px(GAP))
                        .cursor_pointer()
                        .debug_selector(|| "edit-file".into())
                        .child(glyph(Glyph::FilePenLine, ICON).text_color(rgb(c.text_secondary)))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font(mono_font(cx))
                                .text_size(mono(cx, 12.))
                                .child(path.clone()),
                        )
                        .when_some(card.counts.get(&path), |row, counts| {
                            row.child(
                                h_flex()
                                    .flex_none()
                                    .gap(px(7.))
                                    .font(mono_font(cx))
                                    .text_size(mono(cx, 12.))
                                    .child(
                                        div()
                                            .text_color(rgb(c.diff_added))
                                            .child(format!("+{}", counts.added)),
                                    )
                                    .child(
                                        div()
                                            .text_color(rgb(c.diff_removed))
                                            .child(format!("-{}", counts.removed)),
                                    ),
                            )
                        })
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let Some((target, selection)) = s
                                .chats
                                .get(&key)
                                .and_then(|chat| chat.edit_preview(token, &path))
                            else {
                                return;
                            };
                            s.select_tool(key, target, true, w, cx);
                            if let Some(chat) = s.chats.get_mut(&key)
                                && selection.is_some()
                            {
                                chat.preview.detail = ScrollHandle::new();
                                chat.preview.edit = selection;
                            }
                        })),
                );
            }
            let viewport = div()
                .relative()
                .w_full()
                .flex_none()
                .h(type_size(height))
                .overflow_hidden()
                .child(highlights.paint(
                    rgb(c.hover),
                    rgb(c.active),
                    radius,
                    scrollable.then(|| card.scroll.clone()),
                    true,
                ))
                .child(list)
                .when(scrollable, |viewport| {
                    viewport.child(
                        base::Scrollbar::vertical(&card.scroll)
                            .mode(base::ScrollbarMode::Always)
                            .styles(|styles| {
                                styles.track(|track| track.width(px(10.))).thumb(|thumb| {
                                    thumb
                                        .width(px(4.))
                                        .radius(px(2.))
                                        .bg(rgb(c.activity_detail))
                                })
                            }),
                    )
                });
            let section = v_flex()
                .w_full()
                .pl(px(ICON + GAP - ROW_PADDING))
                .min_w_0()
                .overflow_hidden()
                .opacity(open)
                .h(type_size((INSET + height) * open))
                .child(div().flex_none().h(type_size(INSET)))
                .child(viewport);
            body = body.child(section);
        }
        Some(body.id(("edit-card", token)))
    }
}
