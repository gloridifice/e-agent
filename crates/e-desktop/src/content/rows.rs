use super::{Item, foldable_file};
use std::{collections::HashMap, ops::Range};

const EDGE: usize = 3;

fn groups_with_files(item: &Item) -> bool {
    matches!(item, Item::Tool { label, detail, .. } if detail.skill_read.is_none() && foldable_file(label))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fold {
    Middle(usize),
    Entries { count: usize, live: bool },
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
    Markdown,
    User,
}

impl MessageKind {
    fn classify(item: &Item) -> Option<Self> {
        Some(match item {
            Item::Thinking(text) if text.trim().is_empty() => return None,
            Item::Tool { .. } | Item::Thinking(_) => Self::Activity(Activity::Work),
            Item::Progress(_) => Self::Activity(Activity::Progress),
            Item::Status(_) | Item::Notice(_) | Item::ChildResult { .. } | Item::TurnOutcome(_) => {
                Self::Emphasis
            }
            Item::Answer(_) => Self::Markdown,
            Item::Btw(_) | Item::Skill { .. } | Item::User(_) => Self::User,
        })
    }

    fn margin(self) -> u8 {
        match self {
            Self::Activity(_) | Self::Emphasis => 16,
            Self::Markdown | Self::User => 22,
        }
    }

    pub(super) fn gap_after(self, previous: Option<&Row>) -> f32 {
        match previous {
            None => 0.,
            Some(row) if row.is_activity() && matches!(self, Self::Activity(_)) => 0.,
            Some(row) => self.margin().max(row.kind.margin()).into(),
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
    pub fn is_activity(&self) -> bool {
        matches!(self.kind, MessageKind::Activity(_))
    }
}

// A logical block occupies a suffix of the flat virtual-row plan. No message bodies are copied.
#[derive(Default)]
struct ActivityGroup {
    start: usize,
    count: usize,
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
            if live && self.count == 1 {
                return;
            }
            (
                first,
                last + 1,
                Fold::Entries {
                    count: self.count,
                    live,
                },
            )
        } else {
            if live {
                return;
            }
            let n = group.iter().filter(|row| work(row)).count();
            if n <= EDGE * 2 {
                return;
            }
            let mut indices = group
                .iter()
                .enumerate()
                .filter(|(_, row)| work(row))
                .map(|(i, _)| i);
            (
                indices.nth(EDGE).unwrap(),
                indices.rev().nth(EDGE - 1).unwrap(),
                Fold::Middle(n - EDGE * 2),
            )
        };
        let key = group[at].items.start;
        let open = expanded
            .iter()
            .any(|(at, was_live)| *was_live == live && range.contains(at));
        let mut limit = key;
        if !open {
            let latest = range.end - 1;
            rows.extract_if(self.start + at..self.start + end, |row| {
                if !work(row) {
                    return false;
                }
                if live && row.items.contains(&latest) {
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
        i += 1;
        let Some(kind) = MessageKind::classify(item) else {
            continue;
        };
        let has_images =
            |item: &Item| !item.read_images().is_empty() || item.remote_image().is_some();
        let pictures = has_images(item);
        if pictures || groups_with_files(item) {
            // Bound the work per virtualized row even for a long series of reads.
            while i - first < 32
                && items.get(i).is_some_and(|next| {
                    if pictures {
                        has_images(next)
                    } else {
                        !has_images(next) && groups_with_files(next)
                    }
                })
            {
                i += 1;
            }
        }
        match kind {
            MessageKind::Activity(Activity::Work) => group.count += i - first,
            MessageKind::Activity(_) => {}
            _ => {
                group.finish(&mut rows, expanded, compact, false);
                group = ActivityGroup {
                    start: rows.len() + 1,
                    count: 0,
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
    fn compact_counts_mixed_work_and_closes_live_expansion() {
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
        let folded = rows(&items, &HashMap::new(), true);
        assert_eq!(
            folded[0].fold,
            Some(Fold::Entries {
                count: 5,
                live: true
            })
        );
        assert_eq!(folded.len(), 2);
        assert_eq!(folded[1].items, 4..5);
        let live = HashMap::from([(0, true)]);
        items.push(read.clone());
        let open = rows(&items, &live, true);
        assert!(open.iter().flat_map(|r| r.items.clone()).eq(0..6));
        items.push(Item::Answer("done".into()));
        let closed = rows(&items, &live, true);
        assert_eq!(closed.len(), 2);
        assert_eq!(
            closed[0].fold,
            Some(Fold::Entries {
                count: 6,
                live: false
            })
        );
        assert_eq!(closed[1].items, 6..7);
        let reopened = rows(&items, &HashMap::from([(0, false)]), true);
        assert!(
            reopened
                .iter()
                .flat_map(|r| r.items.clone())
                .eq(0..items.len())
        );
        let single = rows(
            &[read, Item::Status(Status::new(Phase::Active, None))],
            &HashMap::new(),
            true,
        );
        assert_eq!(
            single[0].fold,
            Some(Fold::Entries {
                count: 1,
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
            Some(Fold::Entries {
                count: 3,
                live: true
            })
        );
        assert_eq!(
            plan.iter().map(|row| row.items.clone()).collect::<Vec<_>>(),
            [0..1, 1..3, 3..4, 5..6]
        );
        let open = rows(&items, &HashMap::from([(1, true)]), true);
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
                label: "Review".into(),
                succeeded: true,
                summary: "Done".into(),
                command_log: None,
            },
            Item::ChildResult {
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
