use std::collections::{HashMap, HashSet};

use e_runtime::{
    session_diagnostics::{self as timing, Owner, Phase, Scope, Work},
    transcript_key::RowKey,
};

use super::{Item, TranscriptOrigin};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub key: RowKey,
    pub revision: u64,
}

struct Insert {
    stamp: Stamp,
    item: Item,
}

// Coordinates refer to the validated base. Apply updates before splicing from the right.
struct Splice {
    at: usize,
    remove: Vec<Stamp>,
    insert: Vec<Insert>,
}

enum Content {
    Replace(Box<Item>),
    Suffix(String),
}

struct Patch {
    at: usize,
    expected: Stamp,
    revision: u64,
    content: Content,
}

/// Live submission IDs scoped to the batch's actor stream, never history records.
#[derive(Clone, Default)]
pub struct InlineSubmissions {
    pub steering: Vec<u64>,
    pub unanswered_echo: Option<u64>,
}

pub struct Batch {
    pub view: u64,
    pub inline: Option<InlineSubmissions>,
    base: Option<u64>,
    revision: u64,
    pub origin: TranscriptOrigin,
    pub older: bool,
    last: Option<RowKey>,
    splices: Vec<Splice>,
    patches: Vec<Patch>,
}

impl Batch {
    pub fn reset(&self) -> bool {
        self.base.is_none()
    }

    pub fn materialized(&self) -> usize {
        self.splices.iter().map(|s| s.insert.len()).sum::<usize>()
            + self
                .patches
                .iter()
                .filter(|p| matches!(p.content, Content::Replace(_)))
                .count()
    }
}

pub struct Publisher {
    revision: u64,
    order: Vec<Stamp>,
    positions: HashMap<RowKey, usize>,
    last: Option<RowKey>,
    diagnostics: Owner,
}

impl Default for Publisher {
    fn default() -> Self {
        Self {
            revision: 0,
            order: Vec::new(),
            positions: HashMap::new(),
            last: None,
            diagnostics: Owner::new(Scope::View),
        }
    }
}

impl Publisher {
    fn batch(&mut self, view: u64, origin: TranscriptOrigin, older: bool, reset: bool) -> Batch {
        let base = (!reset && self.revision != 0).then_some(self.revision);
        self.revision = self
            .revision
            .checked_add(1)
            .expect("view revisions exhausted");
        Batch {
            view,
            inline: None,
            base,
            revision: self.revision,
            origin,
            older,
            last: self.last.clone(),
            splices: Vec::new(),
            patches: Vec::new(),
        }
    }

    pub fn publish<'a>(
        &mut self,
        view: u64,
        rows: impl Iterator<Item = (&'a RowKey, u64, &'a Item)>,
        origin: TranscriptOrigin,
        older: bool,
        last: Option<usize>,
        reset: bool,
    ) -> Batch {
        let span = self.diagnostics.span(Phase::Projection);
        let mut batch = self.batch(view, origin, older, reset);
        if batch.reset() {
            timing::count(
                if reset {
                    Work::LocalReset
                } else {
                    Work::AttachmentReset
                },
                1,
            );
            self.positions.clear();
            self.order.clear();
        }
        let mut order = Vec::with_capacity(rows.size_hint().0);
        let mut cursor = 0;
        let mut pending = Vec::new();
        for (key, revision, item) in rows {
            let stamp = Stamp {
                key: key.clone(),
                revision,
            };
            if let Some(&at) = self.positions.get(key) {
                assert!(at >= cursor, "transcript owner reordered or repeated");
                if at != cursor || !pending.is_empty() {
                    batch.splices.push(Splice {
                        at: cursor,
                        remove: self.order[cursor..at].to_vec(),
                        insert: std::mem::take(&mut pending),
                    });
                }
                cursor = at + 1;
                if self.order[at].revision != revision {
                    batch.patches.push(Patch {
                        at,
                        expected: self.order[at].clone(),
                        revision,
                        content: Content::Replace(Box::new(item.clone())),
                    });
                }
            } else {
                pending.push(Insert {
                    stamp: stamp.clone(),
                    item: item.clone(),
                });
            }
            order.push(stamp);
        }
        if cursor != self.order.len() || !pending.is_empty() {
            batch.splices.push(Splice {
                at: cursor,
                remove: self.order[cursor..].to_vec(),
                insert: pending,
            });
        }
        self.order = order;
        if !batch.splices.is_empty() {
            self.positions = positions(&self.order);
        }
        self.last = last.map(|index| self.order[index].key.clone());
        batch.last.clone_from(&self.last);
        if self.diagnostics.enabled() {
            timing::count(Work::MaterializedItem, batch.materialized());
        }
        span.finish(true);
        batch
    }

    pub fn suffix(
        &mut self,
        view: u64,
        key: &RowKey,
        revision: u64,
        text: String,
        older: bool,
    ) -> Option<Batch> {
        let at = *self.positions.get(key)?;
        let expected = self.order[at].clone();
        if revision <= expected.revision {
            return None;
        }
        let span = self.diagnostics.span(Phase::Projection);
        self.order[at].revision = revision;
        let mut batch = self.batch(view, TranscriptOrigin::Live, older, false);
        batch.patches.push(Patch {
            at,
            expected,
            revision,
            content: Content::Suffix(text),
        });
        timing::count(Work::Suffix, 1);
        span.finish(true);
        Some(batch)
    }
}

fn positions(order: &[Stamp]) -> HashMap<RowKey, usize> {
    order
        .iter()
        .enumerate()
        .map(|(index, stamp)| (stamp.key.clone(), index))
        .collect()
}

#[derive(Default)]
pub struct Index {
    pub view: u64,
    revision: u64,
    waiting: Option<u64>,
    order: Vec<Stamp>,
    positions: HashMap<RowKey, usize>,
    tokens: std::sync::Arc<[usize]>,
    by_token: HashMap<usize, usize>,
    next_token: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Source {
    view: u64,
    token: usize,
    revision: u64,
}

pub struct Anchor {
    tokens: std::sync::Arc<[usize]>,
    at: usize,
}

impl Anchor {
    pub fn restore(&self, index: &Index) -> Option<usize> {
        self.tokens[self.at..]
            .iter()
            .chain(self.tokens[..self.at].iter().rev())
            .find_map(|token| index.resolve(*token))
    }
}

pub enum Applied {
    Ignore,
    Resync(u64),
    Suffix(usize),
    Changed {
        first: usize,
        last_answer: Option<usize>,
        inserted: Vec<std::ops::Range<usize>>,
    },
}

impl Index {
    pub fn stamp(&self, index: usize) -> Option<&Stamp> {
        self.order.get(index)
    }

    pub fn position(&self, key: &RowKey) -> Option<usize> {
        self.positions.get(key).copied()
    }

    pub fn token(&self, at: usize) -> usize {
        self.tokens[at]
    }

    pub fn resolve(&self, token: usize) -> Option<usize> {
        self.by_token.get(&token).copied()
    }

    pub fn next_token(&self) -> usize {
        self.next_token
    }

    pub fn source(&self, at: usize) -> Source {
        Source {
            view: self.view,
            token: self.token(at),
            revision: self.order[at].revision,
        }
    }

    pub fn current(&self, source: Source) -> Option<usize> {
        self.resolve(source.token)
            .filter(|&i| self.source(i) == source)
    }

    pub fn anchor(&self, at: usize) -> Anchor {
        Anchor {
            at: at.min(self.tokens.len()),
            tokens: self.tokens.clone(),
        }
    }

    fn reindex(&mut self, replaced: bool) {
        self.by_token.clear();
        let mut tokens = Vec::with_capacity(self.order.len());
        for (i, row) in self.order.iter().enumerate() {
            let kept = self
                .positions
                .get(&row.key)
                .filter(|_| !replaced || row.key.history_sequence().is_some());
            let token = if let Some(&old) = kept {
                self.tokens[old]
            } else {
                let next = self.next_token;
                self.next_token = next.checked_add(1).expect("render tokens exhausted");
                next
            };
            tokens.push(token);
            self.by_token.insert(token, i);
        }
        self.tokens = tokens.into();
        self.positions = positions(&self.order);
    }

    fn valid(&self, batch: &Batch, items: &[Item]) -> bool {
        let reset = batch.base.is_none();
        let base = if reset { &[][..] } else { &self.order };
        if !reset
            && (self.view != batch.view
                || batch.base != Some(self.revision)
                || batch.revision != self.revision + 1
                || items.len() != base.len())
        {
            return false;
        }
        let mut inserted = HashSet::new();
        let mut end = 0;
        for change in &batch.splices {
            if change.at < end
                || change.at > base.len()
                || change.remove.len() > base.len() - change.at
            {
                return false;
            }
            end = change.at + change.remove.len();
            if base[change.at..end] != change.remove {
                return false;
            }
            for row in &change.insert {
                if (!reset && self.positions.contains_key(&row.stamp.key))
                    || !inserted.insert(&row.stamp.key)
                {
                    return false;
                }
            }
        }
        let mut next = 0;
        for patch in &batch.patches {
            if patch.at < next
                || base.get(patch.at) != Some(&patch.expected)
                || patch.revision <= patch.expected.revision
                || batch
                    .splices
                    .iter()
                    .any(|s| (s.at..s.at + s.remove.len()).contains(&patch.at))
            {
                return false;
            }
            if matches!(patch.content, Content::Suffix(_))
                && !matches!(items[patch.at], Item::Answer(_) | Item::Thinking(_))
            {
                return false;
            }
            next = patch.at + 1;
        }
        if let Some(key) = &batch.last
            && !inserted.contains(key)
        {
            let Some(index) = self.position(key).filter(|_| !reset) else {
                return false;
            };
            if batch
                .splices
                .iter()
                .any(|s| (s.at..s.at + s.remove.len()).contains(&index))
            {
                return false;
            }
        }
        true
    }

    pub fn apply(&mut self, items: &mut Vec<Item>, batch: Batch) -> Applied {
        if batch.view < self.view
            || (batch.view == self.view && batch.revision <= self.revision)
            || self.waiting.is_some_and(|view| {
                batch.view < view || (view == batch.view && batch.base.is_some())
            })
        {
            return Applied::Ignore;
        }
        if !self.valid(&batch, items) {
            return if self.waiting.replace(batch.view) == Some(batch.view) {
                Applied::Ignore
            } else {
                Applied::Resync(batch.view)
            };
        }
        let reset = batch.base.is_none();
        if reset {
            items.clear();
            self.order.clear();
        }
        let replaced = self.view != batch.view;
        self.view = batch.view;
        self.revision = batch.revision;
        self.waiting = None;
        let mut first = if reset { 0 } else { items.len() };
        let only_suffix = !reset && batch.splices.is_empty() && batch.patches.len() == 1;
        for patch in batch.patches {
            self.order[patch.at].revision = patch.revision;
            first = first.min(patch.at);
            match patch.content {
                Content::Replace(item) => items[patch.at] = *item,
                Content::Suffix(text) => {
                    let (Item::Answer(super::Answer { text: body, .. })
                    | Item::Thinking(super::Thought { text: body, .. })) = &mut items[patch.at]
                    else {
                        unreachable!()
                    };
                    body.push_str(&text);
                    if only_suffix {
                        return Applied::Suffix(patch.at);
                    }
                }
            }
        }
        let mut inserted = Vec::new();
        let mut delta = 0isize;
        for splice in &batch.splices {
            let start = splice.at.checked_add_signed(delta).unwrap();
            first = first.min(start);
            if !splice.insert.is_empty() {
                inserted.push(start..start + splice.insert.len());
            }
            delta += splice.insert.len() as isize - splice.remove.len() as isize;
        }
        if !batch.splices.is_empty() || reset {
            for splice in batch.splices.into_iter().rev() {
                let range = splice.at..splice.at + splice.remove.len();
                self.order.splice(
                    range.clone(),
                    splice.insert.iter().map(|entry| entry.stamp.clone()),
                );
                items.splice(range, splice.insert.into_iter().map(|entry| entry.item));
            }
            self.reindex(replaced);
        }
        Applied::Changed {
            first,
            last_answer: batch.last.and_then(|key| self.position(&key)),
            inserted,
        }
    }
}

#[cfg(test)]
mod tests;
