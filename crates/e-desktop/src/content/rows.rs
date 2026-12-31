use super::{Item, StepKind, compact, foldable_file};
use std::{collections::HashSet, ops::Range};

use e_native_ui::content::activity::{Block, Group, folded_middle, group_len};

fn grouping(item: &Item) -> Group {
    if !item.read_images().is_empty() || item.remote_image().is_some() {
        Group::Pictures
    } else if matches!(item, Item::Tool { label, detail, .. } if detail.skill_read.is_none() && foldable_file(label))
    {
        Group::Files
    } else {
        Group::Single
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fold {
    Middle(usize),
    Step {
        kind: StepKind,
        end: usize,
        show_images: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Activity {
    Work,
    Detail { gallery_from: Option<usize> },
    Progress,
    Responding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MessageKind {
    Activity(Activity),
    Emphasis,
    Callback { continuation: bool },
    Markdown,
    User,
}

impl MessageKind {
    fn classify(item: &Item, previous: Option<&Item>) -> Option<Self> {
        Some(match item {
            Item::Thinking(thought) if thought.text.trim().is_empty() => return None,
            Item::Tool { .. } | Item::Thinking(_) => Self::Activity(Activity::Work),
            Item::Progress(_) | Item::PreviewUnavailable => Self::Activity(Activity::Progress),
            Item::BotDispatch(_) => return None,
            Item::Status(_)
            | Item::Notice(_)
            | Item::CallbackSilent
            | Item::Failure { .. }
            | Item::TurnOutcome(_) => Self::Emphasis,
            Item::ChildResult { batch, .. } => Self::Callback {
                continuation: batch.as_ref().is_some_and(|batch| {
                    matches!(previous,
                    Some(Item::ChildResult { batch: Some(prior), .. }) if prior == batch)
                }),
            },
            Item::Answer(answer) if answer.text.trim().is_empty() => return None,
            Item::Answer(_) => Self::Markdown,
            Item::Btw(_) | Item::Skill { .. } | Item::User(_) => Self::User,
        })
    }

    fn block(self) -> Block {
        match self {
            Self::Activity(_) => Block::Activity,
            Self::Emphasis | Self::Callback { .. } => Block::Emphasis,
            Self::Markdown | Self::User => Block::Message,
        }
    }

    pub(super) fn continues_callback(self) -> bool {
        matches!(self, Self::Callback { continuation: true })
    }

    pub(super) fn gap_after(self, previous: Option<&Row>) -> f32 {
        if self.continues_callback() {
            Block::Activity.gap_after(Some(Block::Activity))
        } else {
            self.block().gap_after(previous.map(|row| row.kind.block()))
        }
    }
}

#[derive(PartialEq)]
pub struct Row {
    pub items: Range<usize>,
    pub fold: Option<Fold>,
    pub(super) kind: MessageKind,
}

impl Row {
    pub(super) fn grouped_callback(&self, next: Option<&Row>) -> bool {
        self.kind.continues_callback() || next.is_some_and(|row| row.kind.continues_callback())
    }

    pub(crate) fn detail(&self) -> bool {
        matches!(self.kind, MessageKind::Activity(Activity::Detail { .. }))
    }

    pub(crate) fn gallery_range(&self) -> Option<Range<usize>> {
        match (self.fold, self.kind) {
            (
                Some(Fold::Step {
                    show_images: true, ..
                }),
                _,
            ) => Some(self.items.clone()),
            (
                None,
                MessageKind::Activity(Activity::Detail {
                    gallery_from: Some(start),
                }),
            ) => Some(start..self.items.end),
            (None, MessageKind::Activity(Activity::Work)) => Some(self.items.clone()),
            _ => None,
        }
    }
}

pub(crate) fn bot_rows(items: &[Item]) -> (Vec<Row>, Vec<usize>) {
    let mut dispatches = Vec::new();
    let rows = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            if matches!(item, Item::BotDispatch(_)) {
                dispatches.push(i);
                return None;
            }
            let kind = MessageKind::classify(item, items[..i].last())?;
            if matches!(
                kind,
                MessageKind::Activity(_) | MessageKind::Callback { .. }
            ) || matches!(item, Item::CallbackSilent)
            {
                return None;
            }
            Some(Row {
                items: i..i + 1,
                fold: None,
                kind,
            })
        })
        .collect();
    (rows, dispatches)
}

// Standard mode folds only the middle of a closed activity block.
fn fold_middle(rows: &mut Vec<Row>, start: usize, expanded: &HashSet<usize>) {
    let work = |r: &Row| r.kind == MessageKind::Activity(Activity::Work);
    let group = &rows[start..];
    let indices = group
        .iter()
        .enumerate()
        .filter_map(|(i, r)| work(r).then_some(i));
    let Some((hidden, count)) = folded_middle(indices) else {
        return;
    };
    let first = group.iter().find(|r| work(r)).unwrap().items.start;
    let last = group.iter().rfind(|r| work(r)).unwrap().items.end;
    let key = group[hidden.start].items.start;
    let mut limit = key;
    if !expanded.iter().any(|at| (first..last).contains(at)) {
        rows.extract_if(start + hidden.start..start + hidden.end, |row| {
            if !work(row) {
                return false;
            }
            limit = row.items.end;
            true
        })
        .for_each(drop);
    }
    rows.insert(
        start + hidden.start,
        Row {
            items: key..limit,
            fold: Some(Fold::Middle(count)),
            kind: MessageKind::Activity(Activity::Work),
        },
    );
}

pub fn rows(items: &[Item], expanded: &HashSet<usize>, compact: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut block = 0;
    let mut i = 0;
    while i < items.len() {
        let start = i;
        let item = &items[i];
        i += 1;
        let Some(kind) = MessageKind::classify(item, items[..start].last()) else {
            continue;
        };
        if kind == MessageKind::Activity(Activity::Work) {
            if compact {
                if compact::hidden(item) {
                    continue;
                }
                let step = StepKind::of(item).unwrap();
                let mut open = expanded.contains(&start);
                for (at, next) in items.iter().enumerate().skip(i) {
                    if compact::hidden(next) {
                        continue;
                    }
                    if StepKind::of(next) != Some(step) {
                        break;
                    }
                    open |= expanded.contains(&at);
                    i = at + 1;
                }
                rows.push(Row {
                    items: start..if open { start } else { i },
                    fold: Some(Fold::Step {
                        kind: step,
                        end: i,
                        show_images: false,
                    }),
                    kind,
                });
                if open {
                    for at in start..i {
                        if compact::hidden(&items[at]) {
                            continue;
                        }
                        let gallery_from =
                            (at + 1 == i && step == StepKind::Image).then_some(start);
                        rows.push(Row {
                            items: at..at + 1,
                            fold: None,
                            kind: MessageKind::Activity(Activity::Detail { gallery_from }),
                        });
                    }
                }
                continue;
            }
            i = start + group_len(&items[start..], grouping);
        } else if !matches!(kind, MessageKind::Activity(_)) {
            if !compact {
                fold_middle(&mut rows, block, expanded);
            }
            block = rows.len() + 1;
        }
        rows.push(Row {
            items: start..i,
            fold: None,
            kind,
        });
    }
    // Only the live tail shows pictures automatically. Manual expansion owns its gallery.
    if compact {
        for row in &mut rows[block..] {
            if let Some(Fold::Step {
                kind: StepKind::Image,
                show_images,
                ..
            }) = &mut row.fold
            {
                *show_images = !row.items.is_empty();
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{
        ActivityTiming,
        status::{Phase, Retry, Status},
    };

    fn call(label: &str) -> Item {
        Item::Tool {
            label: label.into(),
            detail: Default::default(),
            snapshot: None,
            timing: Default::default(),
        }
    }

    #[test]
    fn compact_merges_only_adjacent_kinds_and_keeps_open_steps() {
        let mut items = vec![
            call("Read a"),
            call("Read b"),
            call("Edit c"),
            call("Read d"),
            Item::Thinking("why".into()),
            call("bash rg abc"),
        ];
        let plan = rows(&items, &HashSet::new(), true);
        assert_eq!(
            plan.iter().map(|r| r.items.clone()).collect::<Vec<_>>(),
            [0..2, 2..3, 3..4, 5..6]
        );
        let open = HashSet::from([0, 3, 5]);
        items.push(call("bash rg def"));
        items.push(Item::Answer("done".into()));
        let plan = rows(&items, &open, true);
        assert!(
            plan.iter()
                .flat_map(|r| r.items.clone())
                .eq([0, 1, 2, 3, 5, 6, 7])
        );
        assert_eq!(plan.iter().filter(|r| r.detail()).count(), 5);
        assert_eq!(plan.iter().filter(|r| r.items.is_empty()).count(), 3);
        assert_eq!(plan[3].items, 2..3);
    }

    #[test]
    fn pictures_have_one_gallery_until_answer_or_manual_expansion() {
        let mut items = vec![
            call("view_image a"),
            call("view_image b"),
            call("bash pwd"),
            call("view_image c"),
        ];
        let galleries = |items: &[Item], expanded| {
            rows(items, &expanded, true)
                .iter()
                .filter_map(Row::gallery_range)
                .collect::<Vec<_>>()
        };
        assert_eq!(galleries(&items, HashSet::new()), [0..2, 3..4]);
        assert_eq!(galleries(&items, HashSet::from([0])), [0..2, 3..4]);
        items.push(Item::Answer("done".into()));
        assert!(galleries(&items, HashSet::new()).is_empty());
        let manual = galleries(&items, HashSet::from([1]));
        assert_eq!(manual.len(), 1);
        assert_eq!(manual[0], 0..2);
    }

    #[test]
    fn callback_spacing_follows_delivery_boundaries_without_folding() {
        let mut items = (0..21)
            .map(|i| Item::ChildResult {
                task: Some(i.to_string()),
                batch: match i {
                    0..16 => Some("0".into()),
                    16..20 => Some("16".into()),
                    _ => None,
                },
                label: format!("Probe{i}"),
                watch: false,
                command: false,
                succeeded: true,
                summary: String::new(),
                command_log: None,
            })
            .collect::<Vec<_>>();
        items.insert(16, Item::Answer(" \t ".into()));
        let plan = rows(&items, &HashSet::new(), true);
        assert_eq!(plan.len(), 21);
        for (i, row) in plan.iter().enumerate() {
            let index = i + usize::from(i >= 16);
            assert_eq!(row.items, index..index + 1);
            assert!(row.fold.is_none());
            assert_eq!(row.grouped_callback(plan.get(i + 1)), i < 20);
            if let Some(previous) = plan[..i].last() {
                let expected = if i == 16 || i == 20 { 16. } else { 0. };
                assert_eq!(row.kind.gap_after(Some(previous)), expected, "row {i}");
            }
        }
    }

    #[test]
    fn compact_merges_across_settled_thoughts_but_not_progress() {
        let mut items = vec![
            call("bash a"),
            Item::Thinking(crate::port::Thought {
                text: "thinking".into(),
                timing: ActivityTiming::Running(std::time::Instant::now()),
            }),
        ];
        let ranges = |items: &[Item], expanded| {
            rows(items, &expanded, true)
                .into_iter()
                .map(|r| r.items)
                .collect::<Vec<_>>()
        };
        assert_eq!(ranges(&items, HashSet::new()), [0..1, 1..2]);
        if let Item::Thinking(t) = &mut items[1] {
            t.timing = ActivityTiming::Finished(std::time::Duration::ZERO);
        }
        assert_eq!(ranges(&items, HashSet::new()), [0..1]);
        items.extend([
            Item::Thinking("restored".into()),
            call("bash b"),
            Item::Progress("sending".into()),
            call("bash c"),
        ]);
        assert_eq!(ranges(&items, HashSet::new()), [0..4, 4..5, 5..6]);
        assert_eq!(ranges(&items, HashSet::from([1])), [0..4, 4..5, 5..6]);
        assert_eq!(
            ranges(&items, HashSet::from([0])),
            [0..0, 0..1, 3..4, 4..5, 5..6]
        );
    }

    #[test]
    fn only_closed_runs_fold_and_expanding_recovers_original_preview_indices() {
        let mut items = vec![Item::Thinking("step".into()); 5];
        for (label, timing) in [
            (
                "Read a",
                ActivityTiming::Finished(std::time::Duration::ZERO),
            ),
            ("Edit b", ActivityTiming::Running(std::time::Instant::now())),
        ] {
            items.push(Item::Tool {
                label: label.into(),
                detail: Default::default(),
                snapshot: None,
                timing,
            });
        }
        let closed = HashSet::new();
        let rows = |items: &[Item], expanded: &HashSet<usize>| super::rows(items, expanded, false);
        items.push(Item::Answer("first".into()));
        assert_eq!(rows(&items, &closed).len(), 7);
        items.pop();
        items.extend(vec![Item::Thinking("more".into()); 4]);
        assert_eq!(rows(&items, &closed).len(), 10);
        let mut retry = Status::new(Phase::Active, None);
        retry.retry = Some(Retry::default());
        for boundary in [
            Item::Status(retry),
            Item::Notice("notice".into()),
            Item::User("next".into()),
            Item::submitted("/skill review".into()),
            Item::Status(Status::new(Phase::Active, None)),
            Item::Status(Status::new(Phase::Success, None)),
            Item::Answer("done".into()),
            Item::TurnOutcome("failed".into()),
            Item::ChildResult {
                task: None,
                batch: None,
                label: "Review".into(),
                watch: false,
                command: false,
                succeeded: true,
                summary: "Done".into(),
                command_log: None,
            },
            Item::ChildResult {
                task: None,
                batch: None,
                label: "WarmBuild".into(),
                watch: false,
                command: true,
                succeeded: false,
                summary: "exit 101".into(),
                command_log: Some("build.log".into()),
            },
        ] {
            items.push(boundary);
            let folded = rows(&items, &closed);
            assert_eq!(folded.len(), 8);
            assert_eq!(folded[3].fold, Some(Fold::Middle(4)));
            assert_eq!(folded[3].items, 3..8);
            let open = rows(&items, &HashSet::from([3]));
            assert_eq!(open[6].items, 5..7);
            assert!(
                open.iter()
                    .flat_map(|row| row.items.clone())
                    .eq(0..items.len())
            );
            items.pop();
        }
    }
}
