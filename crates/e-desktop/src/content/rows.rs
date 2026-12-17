use super::{Item, auto_preview, foldable_file};
use std::{collections::HashSet, ops::Range};

const EDGE: usize = 3;

fn groups_with_files(item: &Item) -> bool {
    matches!(item, Item::Tool { label, detail, .. } if detail.skill_read.is_none() && foldable_file(label))
}

#[derive(PartialEq)]
pub struct Row {
    pub items: Range<usize>,
    pub fold: Option<usize>,
}

pub fn rows(items: &[Item], expanded: &HashSet<usize>) -> Vec<Row> {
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
            if run > EDGE * 2
                && matches!(
                    item,
                    Item::Answer(_) | Item::TurnOutcome(_) | Item::ChildResult { .. }
                )
            {
                let hidden = run - EDGE * 2;
                let start = rows.len() - run + EDGE;
                let end = rows.len() - EDGE;
                let key = rows[start].items.start;
                let run_start = rows[rows.len() - run].items.start;
                let open = expanded.iter().any(|at| (run_start..first).contains(at));
                let limit = if open { key } else { rows[end].items.start };
                rows.splice(
                    start..if open { start } else { end },
                    [Row {
                        items: key..limit,
                        fold: Some(hidden),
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
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::ToolTiming;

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
        let closed = HashSet::new();
        items.push(Item::Answer("first".into()));
        assert_eq!(rows(&items, &closed).len(), 7);
        items.pop();
        items.extend(vec![Item::Thinking("more".into()); 4]);
        assert_eq!(rows(&items, &closed).len(), 10);
        items.push(Item::Notice("retry".into()));
        assert_eq!(rows(&items, &closed).len(), 11);
        items.pop();
        for boundary in [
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
            assert_eq!(folded[3].fold, Some(4));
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
