use super::{Item, foldable_file};
use std::{collections::HashMap, ops::Range};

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
    Entries { count: usize, live: bool },
    Tools { count: usize, latest: Option<usize> },
}

impl Fold {
    pub fn live(self) -> bool {
        matches!(self, Self::Entries { live: true, .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Activity {
    Work,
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
            Item::Thinking(text) if text.trim().is_empty() => return None,
            Item::Tool { .. } | Item::Thinking(_) => Self::Activity(Activity::Work),
            Item::Progress(_) => Self::Activity(Activity::Progress),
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

    fn continues_callback(self) -> bool {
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

    pub fn is_activity(&self) -> bool {
        matches!(self.kind, MessageKind::Activity(_))
    }
}

// A logical block occupies a suffix of the flat virtual-row plan. No message bodies are copied.
#[derive(Default)]
struct ActivityGroup {
    start: usize,
    count: usize,
    tools: usize,
    latest_tool: usize,
}

impl ActivityGroup {
    fn finish(
        &self,
        rows: &mut Vec<Row>,
        expanded: &HashMap<usize, bool>,
        compact: bool,
        live: bool,
    ) {
        if self.count == 0 {
            return;
        }
        let work = |row: &Row| row.kind == MessageKind::Activity(Activity::Work);
        let group = &rows[self.start..];
        let first = group.iter().position(work).unwrap();
        let last = group.iter().rposition(work).unwrap();
        let range = group[first].items.start..group[last].items.end;
        let (at, end, fold) = if compact {
            let fold = if self.tools != 0 {
                Fold::Tools {
                    count: self.tools,
                    latest: live.then_some(self.latest_tool),
                }
            } else {
                if live && self.count == 1 {
                    return;
                }
                Fold::Entries {
                    count: self.count,
                    live,
                }
            };
            (first, last + 1, fold)
        } else {
            if live {
                return;
            }
            let indices = group
                .iter()
                .enumerate()
                .filter_map(|(i, row)| work(row).then_some(i));
            let Some((hidden, count)) = folded_middle(indices) else {
                return;
            };
            (hidden.start, hidden.end, Fold::Middle(count))
        };
        let key = group[at].items.start;
        let open = expanded.iter().any(|(at, was_live)| {
            (matches!(fold, Fold::Tools { .. }) || *was_live == live) && range.contains(at)
        });
        let mut limit = key;
        if !open {
            let latest = range.end - 1;
            rows.extract_if(self.start + at..self.start + end, |row| {
                if !work(row) {
                    return false;
                }
                if fold.live() && row.items.contains(&latest) {
                    row.items = latest..latest + 1;
                    limit = latest;
                    return false;
                }
                limit = row.items.end;
                true
            })
            .for_each(drop);
        }
        rows.insert(
            self.start + at,
            Row {
                items: key..limit,
                fold: Some(fold),
                kind: MessageKind::Activity(Activity::Work),
            },
        );
    }
}

pub fn rows(items: &[Item], expanded: &HashMap<usize, bool>, compact: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut group = ActivityGroup::default();
    let mut i = 0;
    while i < items.len() {
        let first = i;
        let item = &items[i];
        i += group_len(&items[first..], grouping);
        let Some(kind) = MessageKind::classify(item, items[..first].last()) else {
            continue;
        };
        match kind {
            MessageKind::Activity(Activity::Work) => {
                group.count += i - first;
                if matches!(item, Item::Tool { .. }) {
                    group.tools += i - first;
                    group.latest_tool = i - 1;
                }
            }
            MessageKind::Activity(_) => {}
            _ => {
                group.finish(&mut rows, expanded, compact, false);
                group = ActivityGroup {
                    start: rows.len() + 1,
                    ..ActivityGroup::default()
                };
            }
        }
        rows.push(Row {
            items: first..i,
            fold: None,
            kind,
        });
    }
    group.finish(&mut rows, expanded, compact, true);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{
        ToolTiming,
        status::{Phase, Retry, Status},
    };

    #[test]
    fn compact_shows_latest_until_closure_and_preserves_manual_expansion() {
        let read = Item::Tool {
            label: "Read a".into(),
            detail: Default::default(),
            snapshot: None,
            timing: Default::default(),
        };
        let mut items = vec![
            read.clone(),
            read.clone(),
            Item::Thinking("next".into()),
            read.clone(),
            Item::Thinking("latest".into()),
        ];
        let collapsed = HashMap::new();
        let folded = rows(&items, &collapsed, true);
        assert_eq!(folded.len(), 1);
        assert_eq!(
            folded[0].fold,
            Some(Fold::Tools {
                count: 3,
                latest: Some(3)
            })
        );
        assert_eq!(folded[0].items, 0..5);
        let expanded = HashMap::from([(0, false)]);
        items.push(read.clone());
        let open = rows(&items, &expanded, true);
        assert!(open.iter().flat_map(|r| r.items.clone()).eq(0..6));
        items.push(Item::Answer("done".into()));
        let closed = rows(&items, &collapsed, true);
        assert_eq!(closed.len(), 2);
        assert_eq!(
            closed[0].fold,
            Some(Fold::Tools {
                count: 4,
                latest: None
            })
        );
        assert_eq!(closed[1].items, 6..7);
        let still_open = rows(&items, &expanded, true);
        assert!(still_open[0].items.is_empty());
        assert!(still_open.iter().flat_map(|r| r.items.clone()).eq(0..7));

        let single = rows(&[read], &collapsed, true);
        assert_eq!(single.len(), 1);
        assert_eq!(
            single[0].fold,
            Some(Fold::Tools {
                count: 1,
                latest: Some(0)
            })
        );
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
                succeeded: true,
                summary: String::new(),
                command_log: None,
            })
            .collect::<Vec<_>>();
        items.insert(16, Item::Answer(" \t ".into()));
        let plan = rows(&items, &HashMap::new(), true);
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
    fn compact_thinking_only_keeps_the_live_excerpt_and_closed_count() {
        let mut items = vec![
            Item::Thinking("first".into()),
            Item::Thinking("latest".into()),
        ];
        let live = rows(&items, &HashMap::new(), true);
        assert_eq!(live[1].items, 1..2);
        items.push(Item::Answer("done".into()));
        let closed = rows(&items, &HashMap::from([(0, true)]), true);
        assert_eq!(closed.len(), 2);
        assert_eq!(
            closed[0].fold,
            Some(Fold::Entries {
                count: 2,
                live: false
            })
        );
    }

    #[test]
    fn temporary_progress_preserves_the_open_group_and_does_not_count_as_work() {
        let read = Item::Tool {
            label: "Read path".into(),
            detail: Default::default(),
            snapshot: None,
            timing: Default::default(),
        };
        let items = [
            Item::User("request".into()),
            Item::Thinking("check".into()),
            read.clone(),
            read,
            Item::Thinking(" \n".into()),
            Item::Progress("sending".into()),
        ];
        let plan = rows(&items, &HashMap::new(), true);
        assert_eq!(
            plan[1].fold,
            Some(Fold::Tools {
                count: 2,
                latest: Some(3)
            })
        );
        assert_eq!(
            plan.iter().map(|row| row.items.clone()).collect::<Vec<_>>(),
            [0..1, 1..4, 5..6]
        );
        let open = rows(&items, &HashMap::from([(1, false)]), true);
        assert_eq!(open[3].items, 2..4);
        assert_eq!(open.last().unwrap().items, 5..6);
    }

    #[test]
    fn only_closed_runs_fold_and_expanding_recovers_original_preview_indices() {
        let mut items = vec![Item::Thinking("step".into()); 5];
        for (label, timing) in [
            ("Read a", ToolTiming::Finished(std::time::Duration::ZERO)),
            ("Edit b", ToolTiming::Running(std::time::Instant::now())),
        ] {
            items.push(Item::Tool {
                label: label.into(),
                detail: Default::default(),
                snapshot: None,
                timing,
            });
        }
        let closed = HashMap::new();
        let rows =
            |items: &[Item], expanded: &HashMap<usize, bool>| super::rows(items, expanded, false);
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
                succeeded: true,
                summary: "Done".into(),
                command_log: None,
            },
            Item::ChildResult {
                task: None,
                batch: None,
                label: "WarmBuild".into(),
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
            let open = rows(&items, &HashMap::from([(3, false)]));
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
