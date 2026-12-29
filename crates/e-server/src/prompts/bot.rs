use super::Authority;
use crate::storage::Store;
use anyhow::{ensure, Result};
use e_runtime::{
    bot::prompts::{Action, Group, Module, Page, Request, Settings, MAX_MODULE_BYTES},
    delegation_guidance::MAX_SECTION_BYTES,
    prompt::{PromptRegistry, Section},
};
use std::collections::HashMap;

#[derive(Clone, Copy)]
struct Template {
    id: &'static str,
    title: &'static str,
    group: Group,
    text: &'static str,
}

macro_rules! module {
    ($id:literal, $title:literal, $group:ident) => {
        Template {
            id: $id,
            title: $title,
            group: Group::$group,
            text: include_str!(concat!("bot/", $id, ".md")),
        }
    };
}

const MODULES: &[Template] = &[
    module!("identity", "Identity and operating rules", Fixed),
    module!("communication", "Communication style", Behavior),
    module!("delegation", "Task execution and delegation", Assignments),
];

const CUSTOM: Template = Template {
    id: "custom",
    title: "Custom instructions",
    group: Group::Custom,
    text: "",
};

// Only saved overrides survive retirement; a missing default contributes no text.
const RETIRED: &[&str] = &[
    "clarification",
    "research",
    "history",
    "memory",
    "continuity",
    "model_selection",
    "parallelism",
    "quality",
    "acceptance",
    "coordination",
];

fn modules(settings: &Settings) -> impl Iterator<Item = Template> + '_ {
    let saved = RETIRED.iter().filter_map(|&id| {
        settings.effective(id).map(|_| Template {
            id,
            title: id,
            ..CUSTOM
        })
    });
    MODULES.iter().copied().chain(saved).chain([CUSTOM])
}

#[derive(Default)]
pub(super) struct Revisions {
    global: u64,
    local: HashMap<String, u64>,
}

impl Revisions {
    pub(super) fn key(&self, id: &str) -> (u64, u64) {
        (self.global, self.local.get(id).copied().unwrap_or_default())
    }
}

fn compose(settings: &Settings) -> Result<Vec<Section>> {
    for (id, value) in settings.global.iter().chain(&settings.local) {
        ensure!(
            modules(settings).any(|m| m.id == id && m.group != Group::Fixed),
            "Unknown or fixed Bot prompt module"
        );
        if let Some(text) = &value.text {
            ensure!(
                !text.trim().is_empty(),
                "Enter prompt text or restore the default"
            );
            ensure!(
                text.len() <= MAX_MODULE_BYTES && !text.contains('\0'),
                "Each Bot prompt must fit in {MAX_MODULE_BYTES} UTF-8 bytes without NUL"
            );
        }
    }
    let mut registry = PromptRegistry::default();
    for module in modules(settings) {
        let value = settings.effective(module.id);
        if value.is_some_and(|v| !v.enabled) {
            continue;
        }
        let text = value
            .and_then(|v| v.text.as_deref())
            .unwrap_or_else(|| module.text.trim());
        let normalized = text.replace("\r\n", "\n");
        for (part, chunk) in chunks(&normalized).enumerate() {
            let id = if part == 0 {
                format!("bot.{}", module.id)
            } else {
                format!("bot.{}.{part}", module.id)
            };
            registry
                .add(Section {
                    id,
                    text: chunk.into(),
                })
                .map_err(anyhow::Error::msg)?;
        }
    }
    Ok(registry.finish())
}

fn chunks(mut rest: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        if rest.len() <= MAX_SECTION_BYTES {
            return Some(std::mem::take(&mut rest));
        }
        // Preview and native text injection rejoin sections with a blank line.
        let end = rest.floor_char_boundary(MAX_SECTION_BYTES);
        let (chunk, next) = match rest[..end].rfind("\n\n") {
            Some(at) if at > 0 => (&rest[..at], &rest[at + 2..]),
            _ => rest.split_at(end),
        };
        rest = next;
        Some(chunk)
    })
}

impl Authority {
    pub(crate) async fn bot_page(&self, store: &Store, request: Request) -> Result<Page> {
        let Request { id, action } = request;
        let (settings, sections) = match action {
            Action::Load | Action::Preview(_) => {
                let saved = store.bot_prompts(id, None).await?;
                let settings = match action {
                    Action::Preview(draft) => draft,
                    _ => saved,
                };
                let sections = compose(&settings)?;
                (settings, sections)
            }
            Action::Save(edit) => {
                let sections = compose(&edit.after)?;
                let global = edit.before.global != edit.after.global;
                let local = edit.before.local != edit.after.local;
                let settings = store.bot_prompts(id.clone(), Some(edit)).await?;
                let revisions = &mut self.state.write().unwrap().bot;
                if global {
                    revisions.global += 1;
                } else if local {
                    *revisions.local.entry(id).or_default() += 1;
                }
                (settings, sections)
            }
        };
        Ok(Page {
            modules: modules(&settings)
                .map(|m| Module {
                    id: m.id.into(),
                    title: m.title.into(),
                    group: m.group,
                    builtin: m.text.trim().replace("\r\n", "\n"),
                })
                .collect(),
            preview: sections
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
            settings,
        })
    }

    pub(crate) async fn binding_inputs(
        &self,
        kind: Option<super::Frontend>,
        workspace_changed: bool,
        store: &Store,
        bot: Option<&str>,
    ) -> Result<super::Inputs> {
        // Capture the key before reading storage so a racing edit invalidates this candidate.
        let mut inputs = self.inputs(kind, workspace_changed, bot);
        if let Some(id) = bot {
            let settings = std::sync::Arc::make_mut(&mut inputs.config);
            settings.delegation = false;
            settings.background = false;
            inputs.bot_sections = compose(&store.bot_prompts(id.into(), None).await?)?.into();
        }
        Ok(inputs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_runtime::{
        bot::{
            prompts::{Edit, Override},
            Request as Catalog,
        },
        BackendId,
    };

    #[test]
    fn long_overrides_keep_utf8_and_respect_saved_retired_choices() -> Result<()> {
        let mut settings = Settings::default();
        let text = "字".repeat(MAX_SECTION_BYTES);
        let saved = Override {
            enabled: true,
            text: Some(text.clone()),
        };
        settings.global.insert("research".into(), saved);
        let sections = compose(&settings)?;
        let delivered: String = sections.iter().map(|s| s.text.as_str()).collect();
        assert!(delivered.ends_with(&text));
        settings.local.insert(
            "research".into(),
            Override {
                enabled: false,
                text: None,
            },
        );
        assert!(!compose(&settings)?.iter().any(|s| s.text.contains('字')));
        Ok(())
    }

    #[tokio::test]
    async fn scoped_drafts_preview_the_next_binding_without_changing_active_prompts() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let state = temp.path().join("state");
        let store = Store::open(Some(state.clone())).await?;
        let mut ids = Vec::new();
        for name in ["first", "second"] {
            let cwd = temp.path().join(name);
            std::fs::create_dir(&cwd)?;
            ids.push(
                store
                    .bot_request(Catalog::Create { cwd })
                    .await?
                    .selected
                    .unwrap(),
            );
        }
        let first = &ids[0];
        let second = &ids[1];
        let service = Authority::default();
        let request = |action| Request {
            id: first.clone(),
            action,
        };
        let original = service.bot_page(&store, request(Action::Load)).await?;
        let delegation = original
            .modules
            .iter()
            .find(|m| m.id == "delegation")
            .unwrap();
        assert!(original.preview.contains(&delegation.builtin));
        let active = service
            .binding_inputs(None, false, &store, Some(first))
            .await?;
        let other = service.key(None, Some(second));
        let ordinary = service.key(None, None);
        let custom = |text: &str| Override {
            enabled: true,
            text: Some(text.into()),
        };
        let mut draft = Settings::default();
        draft
            .global
            .insert("communication".into(), custom("Shared policy"));
        draft
            .local
            .insert("communication".into(), custom("Project policy"));
        draft.local.insert(
            "delegation".into(),
            Override {
                enabled: false,
                text: Some("Disabled instruction".into()),
            },
        );
        draft
            .local
            .insert("custom".into(), custom("Local appendix"));
        let preview = service
            .bot_page(&store, request(Action::Preview(draft.clone())))
            .await?;
        assert!(
            preview.preview.contains("Project policy")
                && preview.preview.ends_with("Local appendix")
        );
        assert!(
            !preview.preview.contains("Shared policy")
                && !preview.preview.contains("Disabled instruction")
        );
        assert_eq!(
            service
                .bot_page(&store, request(Action::Load))
                .await?
                .preview,
            original.preview
        );
        assert!(active.key == service.key(None, Some(first)));
        let save = || {
            request(Action::Save(Edit {
                before: original.settings.clone(),
                after: draft.clone(),
            }))
        };
        service.bot_page(&store, save()).await?;
        assert!(service.bot_page(&store, save()).await.is_err());
        assert!(active.key != service.key(None, Some(first)));
        assert!(other != service.key(None, Some(second)) && ordinary == service.key(None, None));
        let injected = |inputs: &super::super::Inputs| {
            inputs.compose(BackendId::Codex, true).unwrap().join("\n\n")
        };
        assert!(injected(&active).contains(&original.preview));
        drop(store);
        let store = Store::open(Some(state)).await?;
        let fresh = service
            .binding_inputs(None, false, &store, Some(first))
            .await?;
        assert!(injected(&fresh).contains(&preview.preview));
        let other = service
            .binding_inputs(None, false, &store, Some(second))
            .await?;
        assert!(
            injected(&other).contains("Shared policy")
                && !injected(&other).contains("Local appendix")
        );
        let inherited = Settings {
            global: draft.global.clone(),
            ..Settings::default()
        };
        let reset = service
            .bot_page(
                &store,
                request(Action::Save(Edit {
                    before: draft,
                    after: inherited,
                })),
            )
            .await?;
        assert!(injected(&other).contains(&reset.preview));
        assert!(
            other.key == service.key(None, Some(second))
                && fresh.key != service.key(None, Some(first))
        );
        Ok(())
    }
}
