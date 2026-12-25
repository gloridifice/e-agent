//! Prompt providers run at registration, never on individual turns.
use crate::{delegation_guidance::MAX_SECTION_BYTES, BackendId};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frontend {
    Desktop,
    Tui,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub delegation: bool,
    pub background: bool,
    pub chart: bool,
    pub component: bool,
    pub common: String,
    pub desktop: String,
    pub tui: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            delegation: true,
            background: true,
            chart: true,
            component: true,
            common: String::new(),
            desktop: String::new(),
            tui: String::new(),
        }
    }
}

impl Settings {
    pub fn scoped(&self, kind: Frontend) -> Self {
        let mut copy = self.clone();
        match kind {
            Frontend::Desktop => copy.tui.clear(),
            Frontend::Tui => copy.desktop.clear(),
        }
        copy
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        for text in [&self.common, &self.desktop, &self.tui] {
            validate_text(text)?;
        }
        Ok(())
    }
}

fn validate_text(text: &str) -> Result<(), &'static str> {
    if text.len() > MAX_SECTION_BYTES {
        return Err("Each prompt must fit in 4,000 UTF-8 bytes");
    }
    if text.contains('\0') {
        return Err("Prompt text contains a null character");
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub before: Settings,
    pub after: Settings,
    pub sections: Vec<Section>,
}

pub struct PromptContext<'a> {
    pub config: &'a Settings,
    pub backend: Option<BackendId>,
    pub managed: bool,
    pub workspace_changed: bool,
}

pub trait PromptProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn filter(&self, _ctx: &PromptContext<'_>) -> bool {
        true
    }
    fn prompt<'a>(&'a self, ctx: &'a PromptContext<'_>) -> Cow<'a, str>;
}

/// A single declarative provider for templates and borrowed setting values.
pub struct Provider(
    pub &'static str,
    pub fn(&PromptContext<'_>) -> bool,
    pub for<'a> fn(&PromptContext<'a>) -> Cow<'a, str>,
);
impl PromptProvider for Provider {
    fn id(&self) -> &'static str {
        self.0
    }
    fn filter(&self, ctx: &PromptContext<'_>) -> bool {
        (self.1)(ctx)
    }
    fn prompt<'a>(&'a self, ctx: &'a PromptContext<'_>) -> Cow<'a, str> {
        (self.2)(ctx)
    }
}

#[derive(Default)]
pub struct PromptRegistry(Vec<Section>);
impl PromptRegistry {
    pub fn collect(
        &mut self,
        ctx: &PromptContext<'_>,
        providers: &[&dyn PromptProvider],
    ) -> Result<(), &'static str> {
        for provider in providers {
            if provider.filter(ctx) {
                let text = provider.prompt(ctx);
                if !text.trim().is_empty() {
                    self.add(Section {
                        id: provider.id().into(),
                        text: text.into_owned(),
                    })?;
                }
            }
        }
        Ok(())
    }
    pub fn add(&mut self, section: Section) -> Result<(), &'static str> {
        validate_text(&section.text)?;
        if self.0.iter().any(|s| s.id == section.id) {
            return Err("Duplicate prompt identifier");
        }
        self.0.push(section);
        Ok(())
    }
    pub fn finish(self) -> Vec<Section> {
        self.0
    }
    pub fn frontend(
        config: &Settings,
        providers: &[&dyn PromptProvider],
    ) -> Result<Vec<Section>, &'static str> {
        let mut registry = Self::default();
        registry.collect(
            &PromptContext {
                config,
                backend: None,
                managed: false,
                workspace_changed: false,
            },
            providers,
        )?;
        Ok(registry.finish())
    }
}

pub type Publish = fn(&Settings) -> Result<Vec<Section>, &'static str>;
pub const REFRESH_NOTICE: &str = "Prompt settings updated. Agent restarted.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_filters_before_reading_and_rejects_ambiguous_or_oversize_sections() {
        let hidden = Provider("hidden", |_| false, |_| panic!("filtered content was read"));
        let custom = Provider("custom", |_| true, |ctx| ctx.config.common.as_str().into());
        let mut settings = Settings {
            common: "🦀".repeat(MAX_SECTION_BYTES / 4),
            ..Default::default()
        };
        let sections = PromptRegistry::frontend(&settings, &[&hidden, &custom]).unwrap();
        assert_eq!(sections[0].text, settings.common);
        assert!(PromptRegistry::frontend(&settings, &[&custom, &custom]).is_err());
        settings.common.push('a');
        assert!(PromptRegistry::frontend(&settings, &[&custom]).is_err());
    }
}
