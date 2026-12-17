use super::{Kind, Query};
use crate::{i18n::tr, ui::commands::QUIT};
use e_runtime::{BackendId, shared_session::Route};
use std::{collections::HashSet, ops::Range};
use unicode_segmentation::UnicodeSegmentation;

pub(super) const SKILL_PREFIX: &str = "/skill:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::ui) enum Source {
    Local,
    Native,
    Extension,
    Skill,
    Argument,
    Model,
    Folder,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Suggestion {
    pub value: String,
    pub description: String,
    pub source: Source,
}

impl Suggestion {
    pub fn new(source: Source, value: impl Into<String>, description: impl Into<String>) -> Self {
        let mut description = description.into();
        if description.contains(['\r', '\n', '\t']) {
            description = description.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        Self {
            source,
            value: value.into(),
            description,
        }
    }

    pub fn name(&self) -> &str {
        match self.source {
            Source::Skill => self.value.trim_start_matches(SKILL_PREFIX),
            Source::File | Source::Folder => {
                self.value.trim_end_matches('/').rsplit('/').next().unwrap()
            }
            Source::Argument | Source::Model => &self.value,
            _ => self.value.trim_start_matches('/'),
        }
    }

    pub fn aliases(&self) -> &'static [&'static str] {
        if self.source == Source::Local && self.value == QUIT[0] {
            &QUIT[1..]
        } else {
            &[]
        }
    }

    fn score(&self, needle: &str, skill_prefix: bool) -> Option<u8> {
        std::iter::once(self.name())
            .chain(self.aliases().iter().map(|s| s.trim_start_matches('/')))
            .filter_map(|name| rank(&name.to_lowercase(), needle))
            .min()
            .or_else(|| {
                (needle.len() > 1
                    && !(skill_prefix && self.source == Source::Skill)
                    && self.description.to_lowercase().contains(needle))
                .then_some(4)
            })
    }
}

impl Query {
    pub fn commands(&self, mut catalog: Vec<Suggestion>) -> Vec<Suggestion> {
        let skill_prefix = self.kind == Kind::Command
            && self.needle.len() >= 2
            && "skill".starts_with(&self.needle);
        if skill_prefix && catalog.iter().any(|row| row.source == Source::Skill) {
            catalog.push(Suggestion::new(
                Source::Native,
                SKILL_PREFIX,
                tr("浏览可用技能", "Browse available skills"),
            ));
        }
        let mut items: Vec<_> = catalog
            .into_iter()
            .filter(|row| self.kind != Kind::Skill || row.source == Source::Skill)
            .filter_map(|row| Some((row.score(&self.needle, skill_prefix)?, row)))
            .collect();
        let mut best = [u8::MAX; Source::File as usize + 1];
        for (score, row) in &items {
            let group = &mut best[row.source as usize];
            *group = (*group).min(*score);
        }
        items.sort_by_key(|(score, row)| (best[row.source as usize], row.source, *score));
        items.into_iter().map(|(_, row)| row).collect()
    }

    pub fn arguments(&self, routes: &[Route]) -> Vec<Suggestion> {
        if self.kind == Kind::Compact {
            return [
                (
                    "set-model",
                    tr(
                        "设置压缩模型 · 提供商/模型",
                        "Set compaction model · provider/model",
                    ),
                ),
                (
                    "unset-model",
                    tr("恢复默认压缩模型", "Restore default compaction model"),
                ),
            ]
            .into_iter()
            .filter(|(name, _)| name.starts_with(&self.needle))
            .map(|(name, detail)| Suggestion::new(Source::Argument, name, detail))
            .collect();
        }
        let mut seen = HashSet::new();
        let models = routes
            .iter()
            .filter(|route| route.backend == BackendId::Pi)
            .filter_map(|route| route.model.as_ref())
            .filter(|model| {
                !model.provider.is_empty()
                    && !model.model.is_empty()
                    && seen.insert((&model.provider, &model.model))
            })
            .map(|model| {
                Suggestion::new(
                    Source::Model,
                    format!("{}/{}", model.provider, model.model),
                    "",
                )
            })
            .collect();
        self.commands(models)
    }
}

// Both inputs are already case-folded. Path lookup calls this for every indexed entry.
pub(super) fn rank(name: &str, needle: &str) -> Option<u8> {
    if name == needle {
        return Some(0);
    }
    if name.starts_with(needle) {
        return Some(1);
    }
    if name.contains(needle) {
        return Some(2);
    }
    let mut chars = name.chars();
    needle.chars().all(|c| chars.any(|x| x == c)).then_some(3)
}

pub(super) fn highlights(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return vec![];
    }
    let lower = text.to_lowercase();
    let skip = lower
        .find(needle)
        .map_or(0, |start| lower[..start].chars().count());
    let mut wanted = needle.chars().peekable();
    let mut spans: Vec<Range<usize>> = vec![];
    let positions = text.grapheme_indices(true).flat_map(|(start, g)| {
        g.chars()
            .flat_map(char::to_lowercase)
            .map(move |_| start..start + g.len())
    });
    for (ch, span) in lower.chars().zip(positions).skip(skip) {
        if wanted.next_if_eq(&ch).is_some() {
            if let Some(last) = spans.last_mut().filter(|last| last.end >= span.start) {
                last.end = span.end;
            } else {
                spans.push(span);
            }
            if wanted.peek().is_none() {
                return spans;
            }
        }
    }
    vec![]
}
