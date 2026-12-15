//! Data-only model mark and effort preferences shared by the frontend and server.

use serde::{Deserialize, Serialize};

use crate::BackendId;

pub fn unique_backend_scope<T>(
    scopes: &[T],
    backend: BackendId,
    name: impl Fn(&T) -> &str,
) -> Result<Option<&T>, DuplicateBackendScope> {
    let mut matching = scopes.iter().filter(|scope| name(scope) == backend.name());
    let first = matching.next();
    if matching.next().is_some() {
        return Err(DuplicateBackendScope);
    }
    Ok(first)
}

#[derive(Debug)]
pub struct DuplicateBackendScope;

pub fn unique_marked_route<'a>(
    letter: char,
    marks: impl Fn(BackendId) -> Option<&'a ModelMarks>,
) -> Option<(BackendId, &'a ModelMark)> {
    use BackendId::*;
    let mut routes = [Pi, Dsh, Codex, Antigravity, Cursor]
        .into_iter()
        .filter_map(|backend| Some((backend, marks(backend)?.get(letter)?)));
    let route = routes.next()?;
    routes.next().is_none().then_some(route)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelMark {
    pub letter: char,
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<ModelMark>", into = "Vec<ModelMark>")]
pub struct ModelMarks(Vec<ModelMark>);

impl TryFrom<Vec<ModelMark>> for ModelMarks {
    type Error = String;

    fn try_from(marks: Vec<ModelMark>) -> Result<Self, Self::Error> {
        for (index, mark) in marks.iter().enumerate() {
            if !mark.letter.is_ascii_lowercase() {
                return Err("model mark must be a lowercase ASCII letter".into());
            }
            if marks[..index].iter().any(|other| {
                other.letter == mark.letter
                    || (other.provider == mark.provider && other.model == mark.model)
            }) {
                return Err("duplicate model mark letter or route".into());
            }
        }
        Ok(Self(marks))
    }
}

impl From<ModelMarks> for Vec<ModelMark> {
    fn from(marks: ModelMarks) -> Self {
        marks.0
    }
}

impl ModelMarks {
    pub fn get(&self, letter: char) -> Option<&ModelMark> {
        self.0.iter().find(|mark| mark.letter == letter)
    }

    pub fn letter(&self, provider: &str, model: &str) -> Option<char> {
        self.0
            .iter()
            .find(|mark| mark.provider == provider && mark.model == model)
            .map(|mark| mark.letter)
    }

    pub fn remove_letter(&mut self, letter: char) {
        self.0.retain(|mark| mark.letter != letter);
    }

    pub fn toggle(&mut self, letter: char, provider: &str, model: &str) {
        if !letter.is_ascii_lowercase() {
            return;
        }
        let remove = self.letter(provider, model) == Some(letter);
        self.0.retain(|mark| {
            mark.letter != letter && (mark.provider != provider || mark.model != model)
        });
        if !remove {
            self.0.push(ModelMark {
                letter,
                provider: provider.into(),
                model: model.into(),
            });
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelDefaultEffort {
    pub provider: String,
    pub model: String,
    pub effort: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<ModelDefaultEffort>", into = "Vec<ModelDefaultEffort>")]
pub struct ModelDefaultEfforts(Vec<ModelDefaultEffort>);

impl TryFrom<Vec<ModelDefaultEffort>> for ModelDefaultEfforts {
    type Error = String;

    fn try_from(entries: Vec<ModelDefaultEffort>) -> Result<Self, Self::Error> {
        for (index, entry) in entries.iter().enumerate() {
            if [&entry.provider, &entry.model, &entry.effort]
                .iter()
                .any(|value| value.trim().is_empty())
            {
                return Err(
                    "model default effort requires nonempty provider, model and effort".into(),
                );
            }
            if entries[..index]
                .iter()
                .any(|other| other.provider == entry.provider && other.model == entry.model)
            {
                return Err("duplicate model default effort route".into());
            }
        }
        Ok(Self(entries))
    }
}

impl From<ModelDefaultEfforts> for Vec<ModelDefaultEffort> {
    fn from(defaults: ModelDefaultEfforts) -> Self {
        defaults.0
    }
}

impl ModelDefaultEfforts {
    pub fn get(&self, provider: &str, model: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|entry| entry.provider == provider && entry.model == model)
            .map(|entry| entry.effort.as_str())
    }

    pub fn remove(&mut self, provider: &str, model: &str) {
        self.0
            .retain(|entry| entry.provider != provider || entry.model != model);
    }

    pub fn set(&mut self, provider: &str, model: &str, effort: &str) {
        if let Some(entry) = self
            .0
            .iter_mut()
            .find(|entry| entry.provider == provider && entry.model == model)
        {
            entry.effort = effort.into();
        } else {
            self.0.push(ModelDefaultEffort {
                provider: provider.into(),
                model: model.into(),
                effort: effort.into(),
            });
        }
    }
}
