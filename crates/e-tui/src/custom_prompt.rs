use e_runtime::prompt::{Edit, PromptRegistry, Provider, Section, Settings};

pub fn publish(settings: &Settings) -> Result<Vec<Section>, &'static str> {
    PromptRegistry::frontend(
        settings,
        &[&Provider(
            "tui.custom",
            |_| true,
            |ctx| ctx.config.tui.as_str().into(),
        )],
    )
}

#[derive(Clone)]
pub struct CustomPrompt {
    tui: bool,
    text: String,
}

impl std::fmt::Debug for CustomPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomPrompt")
            .field("tui", &self.tui)
            .finish_non_exhaustive()
    }
}

impl CustomPrompt {
    pub(crate) fn parse(args: &str) -> Option<Self> {
        let mut body = args.trim_start();
        let mut tui = false;
        while body.starts_with("--") {
            let (option, rest) = body.split_once(char::is_whitespace)?;
            body = rest.trim_start();
            match option {
                "--" => break,
                "--tui" if !tui => tui = true,
                _ => return None,
            }
        }
        (!body.is_empty()).then(|| Self {
            tui,
            text: body.to_owned(),
        })
    }

    pub fn edit(self, before: Settings) -> Result<Edit, &'static str> {
        let mut after = before.clone();
        if self.tui {
            after.tui = self.text;
        } else {
            after.common = self.text;
        }
        after.validate()?;
        let sections = publish(&after)?;
        Ok(Edit {
            before,
            after,
            sections,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn customprompt_preserves_body_and_replaces_only_selected_scope() {
        let settings = Settings {
            common: "shared".into(),
            tui: "local".into(),
            ..Default::default()
        };
        let edit = CustomPrompt::parse(" --tui -- --literal  你好\n--tui  ")
            .unwrap()
            .edit(settings)
            .unwrap();
        assert_eq!(edit.after.common, "shared");
        assert_eq!(edit.sections[0].text, "--literal  你好\n--tui  ");
        let common = CustomPrompt::parse(" hello --tui")
            .unwrap()
            .edit(edit.after)
            .unwrap();
        assert_eq!(common.after.common, "hello --tui");
        assert_eq!(common.after.tui, "--literal  你好\n--tui  ");
        for bad in ["", " --tui ", "--tui --tui x", " --invalid x", "-- "] {
            assert!(CustomPrompt::parse(bad).is_none());
        }
    }
}
