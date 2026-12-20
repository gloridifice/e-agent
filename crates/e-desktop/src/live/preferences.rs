use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use e_agent_store::offline::ConfigEdit;
use e_runtime::{
    BackendId,
    agent::ModelSelection,
    model_preferences::{
        ModelDefaultEfforts, ModelMarks, unique_backend_scope, unique_marked_route,
    },
    shared_session::Route,
};
use serde::Deserialize;
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, value};

use crate::{
    i18n::tr,
    port::{Event, ModelPreference},
};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) agents: e_runtime::AgentRegistry,
    startup_model: Option<Startup>,
    #[serde(deserialize_with = "scopes")]
    runtime_models: Vec<Scope>,
    pub(super) default_mode: Option<String>,
    paste_file_bytes: Option<toml::Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Startup {
    agent: String,
    provider: String,
    model: String,
}

#[derive(Default, Deserialize)]
struct Scope {
    backend: String,
    #[serde(default)]
    model_default_efforts: ModelDefaultEfforts,
    #[serde(default)]
    model_marks: ModelMarks,
}

fn scopes<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<Scope>, D::Error> {
    Vec::<toml::Table>::deserialize(de)?
        .into_iter()
        .map(|table| {
            if let Some(name) = table.get("backend").and_then(toml::Value::as_str)
                && BackendId::from_name(name).is_none()
            {
                return Ok(Scope {
                    backend: name.into(),
                    ..Default::default()
                });
            }
            table.try_into().map_err(serde::de::Error::custom)
        })
        .collect()
}

fn valid(provider: &str, model: &str) -> bool {
    [provider, model]
        .iter()
        .all(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
}

fn exact(backend: BackendId, provider: &str, model: &str) -> Route {
    Route {
        backend,
        model: Some(ModelSelection {
            provider: provider.into(),
            model: model.into(),
            reasoning_effort: None,
        }),
    }
}

fn path() -> Result<PathBuf> {
    Ok(crate::settings::config_dir()
        .context(tr(
            "无法确定配置目录",
            "Cannot locate the configuration directory",
        ))?
        .join("config.toml"))
}

fn read(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error.into()),
    }
}

impl Preferences {
    pub(super) fn load(report: impl FnOnce(anyhow::Error)) -> Self {
        let source = match path().and_then(|path| read(&path)) {
            Ok(source) => source,
            Err(error) => {
                report(error);
                return Self::default();
            }
        };
        toml::from_str(&source).unwrap_or_else(|error| {
            report(error.into());
            Self {
                agents: toml::from_str::<e_runtime::AgentSettings>(&source)
                    .map(|s| s.agents)
                    .unwrap_or_default(),
                ..Self::default()
            }
        })
    }

    pub(crate) fn paste_limit(&self) -> usize {
        self.paste_file_bytes
            .as_ref()
            .and_then(toml::Value::as_integer)
            .and_then(|n| n.try_into().ok())
            .unwrap_or(4096)
    }

    pub(crate) fn set_paste_limit(&mut self, bytes: usize) -> Result<()> {
        self.paste_file_bytes = Some(toml::Value::Integer(bytes.try_into()?));
        Ok(())
    }

    pub(super) fn configured_agents() -> Result<Option<e_runtime::AgentRegistry>> {
        #[derive(Deserialize)]
        struct Config {
            agents: Option<e_runtime::AgentRegistry>,
        }
        Ok(toml::from_str::<Config>(&read(&path()?)?)?.agents)
    }

    pub(super) fn save_agents(changes: &[(BackendId, bool)]) -> Result<Self> {
        Self::save_agents_at(&path()?, changes)
    }

    fn save_agents_at(path: &Path, changes: &[(BackendId, bool)]) -> Result<Self> {
        let edit = ConfigEdit::begin(path)?;
        let source = read(path)?;
        let mut prefs: Self = toml::from_str(&source)?;
        let mut doc: DocumentMut = source.parse()?;
        for &(backend, enabled) in changes {
            prefs.agents.set(backend, enabled);
        }
        let disabled: Array = prefs
            .agents
            .disabled_names()
            .iter()
            .map(String::as_str)
            .collect();
        if !doc.contains_key("agents") {
            doc["agents"] = Item::Table(Table::new());
        }
        doc["agents"]
            .as_table_like_mut()
            .context("Expected an [agents] table")?
            .insert("disabled", value(disabled));
        Self::persist(edit, doc)
    }

    pub(super) fn save_paste_limit(bytes: usize) -> Result<usize> {
        Self::save_limit_at(&path()?, bytes)
    }

    fn save_limit_at(path: &Path, bytes: usize) -> Result<usize> {
        let edit = ConfigEdit::begin(path)?;
        let mut doc: DocumentMut = read(path)?.parse()?;
        doc["paste_file_bytes"] = value(i64::try_from(bytes)?);
        Ok(Self::persist(edit, doc)?.paste_limit())
    }

    pub(super) fn save(route: &Route, edit: ModelPreference) -> Result<Self> {
        Self::save_at(&path()?, route, edit)
    }

    fn save_at(path: &Path, route: &Route, edit: ModelPreference) -> Result<Self> {
        let transaction = ConfigEdit::begin(path)?;
        let source = read(path)?;
        let mut prefs: Self = toml::from_str(&source)?;
        let mut doc: DocumentMut = source.parse()?;
        let changed = prefs.toggle(route, &edit)?;
        if matches!(edit, ModelPreference::Startup) {
            if let Some(startup) = &prefs.startup_model {
                let mut table = InlineTable::new();
                table.insert("agent", startup.agent.as_str().into());
                table.insert("provider", startup.provider.as_str().into());
                table.insert("model", startup.model.as_str().into());
                doc["startup_model"] = value(table);
            } else {
                doc.remove("startup_model");
            }
        }
        for index in changed {
            let scope = &prefs.runtime_models[index];
            let scopes = doc["runtime_models"].or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
            if scopes.get(index).is_none() {
                let mut table = Table::new();
                table["backend"] = value(&scope.backend);
                if let Some(list) = scopes.as_array_of_tables_mut() {
                    list.push(table);
                } else {
                    scopes
                        .as_array_mut()
                        .context("runtime_models")?
                        .push(table.into_inline_table());
                }
            }
            if matches!(edit, ModelPreference::Effort(_)) {
                let mut defaults = Array::new();
                for entry in Vec::from(scope.model_default_efforts.clone()) {
                    let mut item = InlineTable::new();
                    item.insert("provider", entry.provider.into());
                    item.insert("model", entry.model.into());
                    item.insert("effort", entry.effort.into());
                    defaults.push(item);
                }
                scopes[index]["model_default_efforts"] = value(defaults);
                continue;
            }
            let mut marks = Array::new();
            for mark in Vec::from(scope.model_marks.clone()) {
                let mut item = InlineTable::new();
                item.insert("letter", mark.letter.to_string().into());
                item.insert("provider", mark.provider.into());
                item.insert("model", mark.model.into());
                marks.push(item);
            }
            scopes[index]["model_marks"] = value(marks);
        }
        Self::persist(transaction, doc)
    }

    fn persist(edit: ConfigEdit<'_>, doc: DocumentMut) -> Result<Self> {
        let output = doc.to_string();
        let confirmed = toml::from_str(&output)?;
        edit.persist(&output)?;
        Ok(confirmed)
    }

    fn scope(&self, backend: BackendId) -> Option<&Scope> {
        unique_backend_scope(&self.runtime_models, backend, |scope| &scope.backend)
            .ok()
            .flatten()
    }

    pub(crate) fn effort(&self, backend: BackendId, provider: &str, model: &str) -> Option<&str> {
        self.scope(backend)?
            .model_default_efforts
            .get(provider, model)
    }

    fn startup(&self) -> Option<Route> {
        let model = self.startup_model.as_ref()?;
        let backend = BackendId::from_name(&model.agent)?;
        (backend != BackendId::Dsh && valid(&model.provider, &model.model))
            .then(|| exact(backend, &model.provider, &model.model))
    }

    fn marked(&self, letter: char) -> Option<Route> {
        let (backend, mark) =
            unique_marked_route(letter, |backend| Some(&self.scope(backend)?.model_marks))?;
        Some(exact(backend, &mark.provider, &mark.model))
    }

    pub(crate) fn project(&self, available: &mut Vec<Route>, fallback: Option<Route>) -> Event {
        let find = |target: &Route| {
            available
                .iter()
                .position(|r| crate::port::same_model(r, target))
        };
        let marks = ('a'..='z')
            .filter_map(|letter| {
                let route = self.marked(letter)?;
                Some((letter, available[find(&route)?].clone()))
            })
            .collect();
        let startup = self.startup().filter(|r| self.agents.contains(r.backend));
        if let Some(first) = startup
            .clone()
            .or_else(|| fallback.filter(|r| self.agents.contains(r.backend)))
        {
            let first = find(&first).map(|i| available.remove(i)).unwrap_or(first);
            available.insert(0, first);
        }
        Event::Preferences(startup, marks)
    }

    pub(crate) fn toggle(&mut self, route: &Route, edit: &ModelPreference) -> Result<Vec<usize>> {
        let model = route
            .model
            .as_ref()
            .filter(|m| route.backend != BackendId::Dsh && valid(&m.provider, &m.model))
            .context(tr("请选择具体模型", "Choose an exact model"))?;
        let target = exact(route.backend, &model.provider, &model.model);
        if matches!(edit, ModelPreference::Startup) {
            self.startup_model = (self.startup().as_ref() != Some(&target)).then(|| Startup {
                agent: route.backend.name().into(),
                provider: model.provider.clone(),
                model: model.model.clone(),
            });
            return Ok(Vec::new());
        }
        ensure!(
            unique_backend_scope(&self.runtime_models, route.backend, |s| &s.backend).is_ok(),
            "{}",
            tr(
                "模型配置中存在重复的代理",
                "Duplicate backend in model preferences"
            )
        );
        let index = self
            .runtime_models
            .iter()
            .position(|s| s.backend == route.backend.name())
            .unwrap_or_else(|| {
                self.runtime_models.push(Scope {
                    backend: route.backend.name().into(),
                    ..Default::default()
                });
                self.runtime_models.len() - 1
            });
        let letter = match edit {
            ModelPreference::Effort(effort) => {
                ensure!(!effort.trim().is_empty(), "Invalid effort");
                let defaults = &mut self.runtime_models[index].model_default_efforts;
                if defaults.get(&model.provider, &model.model) == Some(effort.as_str()) {
                    defaults.remove(&model.provider, &model.model);
                } else {
                    defaults.set(&model.provider, &model.model, effort);
                }
                return Ok(vec![index]);
            }
            ModelPreference::Mark(letter) => *letter,
            ModelPreference::Startup => unreachable!(),
        };
        ensure!(
            letter.is_ascii_lowercase(),
            "{}",
            tr("请使用小写英文字母", "Use a lowercase ASCII letter")
        );
        let remove = self.marked(letter).as_ref() == Some(&target);
        let mut changed = Vec::new();
        for (index, scope) in self.runtime_models.iter_mut().enumerate() {
            let Some(backend) = BackendId::from_name(&scope.backend) else {
                continue;
            };
            if scope.model_marks.get(letter).is_some() || backend == route.backend {
                scope.model_marks.remove_letter(letter);
                if !remove && backend == route.backend {
                    scope
                        .model_marks
                        .toggle(letter, &model.provider, &model.model);
                }
                changed.push(index);
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ModelPreference::{Effort, Mark, Startup};

    #[test]
    fn uncatalogued_startup_and_fallback_are_not_letter_choices() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("config.toml");
        let pi = exact(BackendId::Pi, "p", "shared");
        let codex = exact(BackendId::Codex, "p", "shared");
        let prefs = Preferences::save_at(&path, &pi, Mark('p'))?;
        let mut routes = vec![codex.clone()];
        assert!(
            matches!(prefs.project(&mut routes, Some(pi.clone())), Event::Preferences(None, marks) if marks.is_empty())
        );
        assert_eq!(routes[0], pi);
        let prefs = Preferences::save_at(&path, &pi, Startup)?;
        let mut routes = vec![codex.clone()];
        assert!(
            matches!(prefs.project(&mut routes, Some(codex.clone())), Event::Preferences(Some(route), marks) if route == pi && marks.is_empty())
        );
        assert_eq!(routes, [pi, codex]);
        Ok(())
    }

    #[test]
    fn disabled_startup_and_last_used_stay_saved_but_cannot_reenter_the_catalog() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "agents = { disabled = ['future'] }\nstartup_model = { agent = 'pi', provider = 'p', model = 'm' }\n",
        )?;
        let concurrent_edit = ConfigEdit::begin(&path)?;
        let edits = [(BackendId::Pi, false), (BackendId::Codex, false)];
        assert!(Preferences::save_agents_at(&path, &edits).is_err());
        drop(concurrent_edit);
        Preferences::save_agents_at(&path, &edits)?;
        let saved: Preferences = toml::from_str(&read(&path)?)?;
        let mut routes = Vec::new();
        assert!(matches!(
            saved.project(&mut routes, saved.startup()),
            Event::Preferences(None, _)
        ));
        assert!(routes.is_empty());
        let restored = Preferences::save_agents_at(&path, &[(BackendId::Pi, true)])?;
        assert_eq!(restored.agents.disabled_names(), &["future", "codex"]);
        restored.project(&mut routes, None);
        assert_eq!(routes, [exact(BackendId::Pi, "p", "m")]);
        Ok(())
    }

    #[test]
    fn edits_move_ambiguous_marks_and_preserve_unrelated_config() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("config.toml");
        let route = exact(BackendId::Codex, "p", "shared");
        Preferences::save_at(&path, &route, Startup)?;
        let extra = r#"
# externally added
language = 'en'
[[runtime_models]]
backend = 'pi'
[[runtime_models.model_marks]]
letter = 'a'
provider = 'p'
model = 'shared'
[[runtime_models]]
backend = 'codex'
model_marks = [{letter = 'a', provider = 'p', model = 'shared'}]
prompt_macros = [{id = 'one', prompt = 'keep this'}]
[[runtime_models]]
backend = 'future'
model_marks = {custom = 'untouched'}
"#;
        fs::write(&path, read(&path)? + extra)?;
        assert_eq!(Preferences::save_limit_at(&path, 12345)?, 12345);
        let prefs = Preferences::save_at(&path, &route, Mark('a'))?;
        assert_eq!(prefs.paste_limit(), 12345);
        assert_eq!(prefs.marked('a'), Some(route.clone()));
        assert_eq!(prefs.startup(), Some(route.clone()));
        let prefs = Preferences::save_at(&path, &route, Mark('z'))?;
        assert_eq!(prefs.marked('a'), None);
        assert_eq!(prefs.marked('z'), Some(route.clone()));
        let prefs = Preferences::save_at(&path, &route, Mark('z'))?;
        assert_eq!(prefs.marked('z'), None);
        assert!(
            Preferences::save_at(&path, &route, Startup)?
                .startup()
                .is_none()
        );
        let saved = read(&path)?;
        assert!(saved.contains("# externally added\nlanguage = 'en'"));
        assert!(saved.contains("model_marks = {custom = 'untouched'}"));
        assert!(saved.contains("prompt = 'keep this'"));
        Ok(())
    }

    #[test]
    fn effort_toggle_preserves_other_providers_and_startup() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("config.toml");
        let first = exact(BackendId::Pi, "one", "shared");
        let second = exact(BackendId::Pi, "two", "shared");
        Preferences::save_at(&path, &first, Startup)?;
        Preferences::save_at(&path, &first, Effort("high".into()))?;
        Preferences::save_at(&path, &second, Effort("low".into()))?;
        let prefs = Preferences::save_at(&path, &first, Effort("medium".into()))?;
        assert_eq!(prefs.effort(BackendId::Pi, "one", "shared"), Some("medium"));
        let prefs = Preferences::save_at(&path, &first, Effort("medium".into()))?;
        assert_eq!(prefs.effort(BackendId::Pi, "one", "shared"), None);
        assert_eq!(prefs.effort(BackendId::Pi, "two", "shared"), Some("low"));
        assert_eq!(prefs.startup(), Some(first));
        Ok(())
    }

    #[test]
    fn saves_inline_scopes_and_refuses_invalid_edits_without_overwriting() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("config.toml");
        fs::write(&path, "runtime_models = [{backend = 'pi'}]")?;
        let pi = exact(BackendId::Pi, "p", "m");
        let codex = exact(BackendId::Codex, "p", "m");
        Preferences::save_at(&path, &pi, Mark('x'))?;
        let prefs = Preferences::save_at(&path, &codex, Mark('x'))?;
        assert_eq!(prefs.marked('x'), Some(codex));
        let saved = read(&path)?;
        assert!(Preferences::save_at(&path, &exact(BackendId::Dsh, "p", "m"), Startup).is_err());
        assert_eq!(read(&path)?, saved);
        for invalid in [
            "runtime_models = [",
            "runtime_models = [{backend = 'pi'}, {backend = 'pi'}]",
        ] {
            fs::write(&path, invalid)?;
            assert!(Preferences::save_at(&path, &pi, Mark('a')).is_err());
            assert_eq!(read(&path)?, invalid);
        }
        Ok(())
    }
}
