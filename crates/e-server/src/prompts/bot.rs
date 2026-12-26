use super::Authority;
use crate::storage::Store;
use anyhow::{ensure, Result};
use e_runtime::{
    bot::prompts::{Action, Group, Module, Page, Request, Settings},
    delegation_guidance::MAX_SECTION_BYTES,
    prompt::{PromptRegistry, Section},
};
use std::collections::HashMap;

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
    module!("identity", "Identity and autonomy", Fixed),
    module!("boundaries", "Operating boundaries", Fixed),
    module!("communication", "Communication style", Behavior),
    module!("clarification", "Clarifying requirements", Behavior),
    module!("research", "Direct research", Behavior),
    module!("history", "Conversation history", Behavior),
    module!("memory", "Project memory", Behavior),
    module!("delegation", "Delegate execution", Assignments),
    module!("continuity", "Reuse sessions", Assignments),
    module!("model_selection", "Model selection", Assignments),
    module!("parallelism", "Parallel assignments", Assignments),
    module!("quality", "Quality review", Delivery),
    module!("acceptance", "Independent verification", Delivery),
    module!("coordination", "Quiet coordination", Delivery),
    Template {
        id: "custom",
        title: "Custom instructions",
        group: Group::Custom,
        text: "",
    },
];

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
            MODULES
                .iter()
                .any(|m| m.id == id && m.group != Group::Fixed),
            "Unknown or fixed Bot prompt module"
        );
        if let Some(text) = &value.text {
            ensure!(
                !text.trim().is_empty(),
                "Enter prompt text or restore the default"
            );
            ensure!(
                text.len() <= MAX_SECTION_BYTES && !text.contains('\0'),
                "Each Bot prompt must fit in {MAX_SECTION_BYTES} UTF-8 bytes without NUL"
            );
        }
    }
    let mut registry = PromptRegistry::default();
    for module in MODULES {
        let value = settings.effective(module.id);
        if value.is_some_and(|v| !v.enabled) {
            continue;
        }
        let text = value
            .and_then(|v| v.text.as_deref())
            .unwrap_or_else(|| module.text.trim());
        if !text.is_empty() {
            registry
                .add(Section {
                    id: format!("bot.{}", module.id),
                    text: text.into(),
                })
                .map_err(anyhow::Error::msg)?;
        }
    }
    Ok(registry.finish())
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
            modules: MODULES
                .iter()
                .map(|m| Module {
                    id: m.id.into(),
                    title: m.title.into(),
                    group: m.group,
                    builtin: m.text.trim().into(),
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
            .insert("research".into(), custom("Shared policy"));
        draft
            .local
            .insert("research".into(), custom("Project policy"));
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
