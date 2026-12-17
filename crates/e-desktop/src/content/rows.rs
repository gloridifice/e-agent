use super::{Item, auto_preview, foldable_file};
use std::{collections::HashMap, ops::Range};

const EDGE: usize = 3;

fn groups_with_files(item: &Item) -> bool {
    matches!(item, Item::Tool { label, detail, .. } if detail.skill_read.is_none() && foldable_file(label))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fold {
    Middle(usize),
    Tools { count: usize, live: bool },
}

impl Fold {
    pub fn live(self) -> bool {
        matches!(self, Self::Tools { live: true, .. })
    }
}

#[derive(PartialEq)]
pub struct Row {
    pub items: Range<usize>,
    pub fold: Option<Fold>,
}

pub fn rows(items: &[Item], expanded: &HashMap<usize, bool>, compact: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut run = 0;
    let mut i = 0;
    while i < items.len() {
        let first = i;
        let item = &items[i];
        i += 1;
        if matches!(item, Item::Thinking(s) if s.trim().is_empty()) {
            continue;
        }
        let pictures = !item.read_images().is_empty();
        if pictures || groups_with_files(item) {
            // Bound the work per virtualized row even for a long series of reads.
            while i - first < 32
                && items.get(i).is_some_and(|next| {
                    if pictures {
                        !next.read_images().is_empty()
                    } else {
                        next.read_images().is_empty() && groups_with_files(next)
                    }
                })
            {
                i += 1;
            }
        }
        if auto_preview(item) {
            run += 1;
        } else {
            let closed = matches!(
                item,
                Item::Answer(_) | Item::TurnOutcome(_) | Item::ChildResult { .. }
            ) || matches!(item, Item::Status(status) if status.retry.is_none());
            if compact {
                compact_run(&mut rows, run, items, expanded, !closed);
            } else if closed && run > EDGE * 2 {
                let hidden = run - EDGE * 2;
                let start = rows.len() - run + EDGE;
                let end = rows.len() - EDGE;
                let key = rows[start].items.start;
                let run_start = rows[rows.len() - run].items.start;
                let open = expanded.keys().any(|at| (run_start..first).contains(at));
                let limit = if open { key } else { rows[end].items.start };
                rows.splice(
                    start..if open { start } else { end },
                    [Row {
                        items: key..limit,
                        fold: Some(Fold::Middle(hidden)),
                    }],
                );
            }
            run = 0;
        }
        rows.push(Row {
            items: first..i,
            fold: None,
        });
    }
    if compact {
        compact_run(&mut rows, run, items, expanded, true);
    }
    rows
}

fn compact_run(
    rows: &mut Vec<Row>,
    run: usize,
    items: &[Item],
    expanded: &HashMap<usize, bool>,
    live: bool,
) {
    let start = rows.len() - run;
    let is_tool = |row: &Row| matches!(items[row.items.start], Item::Tool { .. });
    let Some(offset) = rows[start..].iter().position(is_tool) else {
        return;
    };
    let at = start + offset;
    let key = rows[at].items.start;
    let (count, last) = rows[at..]
        .iter()
        .filter(|row| is_tool(row))
        .fold((0, key), |(count, _), row| {
            (count + row.items.len(), row.items.end - 1)
        });
    if live && count == 1 {
        return;
    }
    // History can prepend calls to this run. A live expansion expires at the closing boundary.
    let open = expanded
        .iter()
        .any(|(at, was_live)| *was_live == live && (key..=last).contains(at));
    if !open {
        rows.extract_if(at.., |row| {
            if live && row.items.contains(&last) {
                row.items = last..last + 1;
                return false;
            }
            is_tool(row)
        })
        .for_each(drop);
    }
    rows.insert(
        at,
        Row {
            items: key..if open { key } else { key + 1 },
            fold: Some(Fold::Tools { count, live }),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{
        ToolTiming,
        status::{Phase, Retry, Status},
    };

    #[test]
    fn compact_counts_calls_keeps_thinking_and_closes_live_expansion() {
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
            read.clone(),
        ];
        let folded = rows(&items, &HashMap::new(), true);
        assert_eq!(
            folded[0].fold,
            Some(Fold::Tools {
                count: 4,
                live: true
            })
        );
        assert_eq!(
            folded
                .iter()
                .skip(1)
                .map(|r| r.items.clone())
                .collect::<Vec<_>>(),
            [2..3, 4..5]
        );
        let live = HashMap::from([(0, true)]);
        items.push(read.clone());
        let open = rows(&items, &live, true);
        assert!(open.iter().flat_map(|r| r.items.clone()).eq(0..6));
        items.push(Item::Answer("done".into()));
        let closed = rows(&items, &live, true);
        assert_eq!(closed.len(), 3);
        assert_eq!(
            closed[0].fold,
            Some(Fold::Tools {
                count: 5,
                live: false
            })
        );
        assert_eq!(closed[1].items, 2..3);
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
            Some(Fold::Tools {
                count: 1,
                live: false
            })
        );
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
        items.push(Item::Notice("retry".into()));
        assert_eq!(rows(&items, &closed).len(), 11);
        items.pop();
        let mut retry = Status::new(Phase::Active, None);
        retry.retry = Some(Retry::default());
        items.push(Item::Status(retry));
        assert_eq!(rows(&items, &closed).len(), 11);
        items.pop();
        for boundary in [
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
