//! Presentation-only highlighting for simple shell commands and command chains.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

#[derive(Clone, Copy)]
pub struct CommandColors {
    pub executable: Color,
    pub argument: Color,
    pub operator: Color,
}

impl CommandColors {
    fn style(self, role: Role) -> Style {
        let color = match role {
            Role::Executable => self.executable,
            Role::Assignment | Role::Argument | Role::Flag => self.argument,
            Role::Operator => self.operator,
        };
        let style = Style::default().fg(color);
        if role == Role::Flag {
            style.add_modifier(Modifier::ITALIC)
        } else {
            style
        }
    }
}

use e_frontend::command::{tokens, Role};

/// Highlight complete source before the caller wraps or clips it. Source line
/// breaks remain separate rows; no prompt, padding, background, or border is added.
pub fn highlight(source: &str, colors: CommandColors) -> Vec<Line<'static>> {
    let mut lines = vec![Line::default()];
    for token in tokens(source) {
        for part in source[token.range].split_inclusive('\n') {
            let text = part.strip_suffix('\n').unwrap_or(part);
            let text = if part.ends_with('\n') {
                text.strip_suffix('\r').unwrap_or(text)
            } else {
                text
            };
            if !text.is_empty() {
                lines
                    .last_mut()
                    .unwrap()
                    .spans
                    .push(Span::styled(text.to_owned(), colors.style(token.role)));
            }
            if part.ends_with('\n') {
                lines.push(Line::default());
            }
        }
    }
    lines
}

pub fn character_styles(source: &str, colors: CommandColors) -> Vec<Style> {
    tokens(source)
        .into_iter()
        .flat_map(|token| {
            std::iter::repeat_n(
                colors.style(token.role),
                source[token.range].chars().count(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLORS: CommandColors = CommandColors {
        executable: Color::Red,
        argument: Color::Green,
        operator: Color::Blue,
    };

    fn with_role(source: &str, role: Role) -> Vec<&str> {
        tokens(source)
            .into_iter()
            .filter(|token| token.role == role)
            .map(|token| &source[token.range])
            .collect()
    }

    #[test]
    fn flags_stop_at_values_and_reset_for_each_command() {
        let source = "MODE=debug cargo run -p e-pi --theme=ferra -- -literal&&rg -n x";
        assert_eq!(with_role(source, Role::Executable), ["cargo", "rg"]);
        assert_eq!(
            with_role(source, Role::Flag),
            ["-p", "--theme=", "--", "-n"]
        );
        let arguments = with_role(source, Role::Argument);
        for argument in ["run", "e-pi", "ferra", "-literal"] {
            assert!(arguments.contains(&argument));
        }
    }

    #[test]
    fn chains_and_redirects_distinguish_executables_from_targets() {
        let source = ">before cargo check&&echo ok>>out 2>&1;cat <out|head -n 5||echo no & wait|&sort &>>log";
        assert_eq!(
            with_role(source, Role::Executable),
            ["cargo", "echo", "cat", "head", "echo", "wait", "sort"]
        );
        assert_eq!(
            with_role(source, Role::Operator),
            [">", "&&", ">>", "2>&", ";", "<", "|", "||", "&", "|&", "&>>"]
        );
        let arguments = with_role(source, Role::Argument);
        for target in ["before", "out", "1", "log"] {
            assert!(arguments.contains(&target));
        }
    }

    #[test]
    fn quoted_and_escaped_operators_are_not_commands() {
        let source =
            r#""C:/Program Files/python.exe" --title="a && b" 'c;d|e>>f' a\&b "say \"hi\"""#;
        assert_eq!(
            with_role(source, Role::Executable),
            ["\"C:/Program Files/python.exe\""]
        );
        assert_eq!(with_role(source, Role::Flag), ["--title="]);
        assert!(with_role(source, Role::Operator).is_empty());
        assert!(with_role(source, Role::Argument).contains(&"\"a && b\""));
    }

    #[test]
    fn unicode_incomplete_quotes_and_escapes_preserve_every_byte() {
        for source in [
            "",
            "  \t",
            "echo 中文👩‍💻e\u{301}",
            "echo 'unfinished && cargo",
            "echo \"unfinished | rg",
            "echo trailing\\",
            "echo \\\n  --flag",
            "echo a\r\nrg b",
            "echo 'a\nb'",
            "echo --empty=",
        ] {
            assert_eq!(
                tokens(source)
                    .iter()
                    .map(|token| &source[token.range.clone()])
                    .collect::<String>(),
                source
            );
        }
        assert_eq!(
            with_role("echo 'unfinished && cargo", Role::Executable),
            ["echo"]
        );
    }

    #[test]
    fn escaped_line_breaks_do_not_consume_executable_or_redirect_positions() {
        let source = "cargo check && \\\n echo ok > \\\r\n out; \\\n rg -- \\\n -literal";
        assert_eq!(with_role(source, Role::Executable), ["cargo", "echo", "rg"]);
        assert_eq!(with_role(source, Role::Flag), ["--"]);
        let arguments = with_role(source, Role::Argument);
        assert!(arguments.contains(&"out"));
        assert!(arguments.contains(&"-literal"));
    }

    #[test]
    fn multiline_commands_keep_lexical_state_and_display_rows() {
        let source = "cargo --release\r\necho 'one\ntwo' &&\nrg \\\n --glob=*.rs";
        assert_eq!(with_role(source, Role::Executable), ["cargo", "echo", "rg"]);
        let lines = highlight(source, COLORS);
        assert_eq!(
            lines.iter().map(ToString::to_string).collect::<Vec<_>>(),
            [
                "cargo --release",
                "echo 'one",
                "two' &&",
                "rg \\",
                " --glob=*.rs"
            ]
        );
        assert_eq!(lines[4].spans[1].content, "--glob=");
        assert!(lines[4].spans[1]
            .style
            .add_modifier
            .contains(Modifier::ITALIC));
        assert!(!lines[4].spans[2]
            .style
            .add_modifier
            .contains(Modifier::ITALIC));
    }
}
