#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Executable,
    Argument,
    Flag,
    Operator,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Token<'a> {
    pub text: &'a str,
    pub role: Role,
}

fn operator(source: &str) -> Option<(usize, bool)> {
    for redirect in ["&>>", "&>"] {
        if source.starts_with(redirect) {
            return Some((redirect.len(), true));
        }
    }
    let digits = source.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &source[digits..];
    for redirect in [">>", ">", "<"] {
        if let Some(tail) = rest.strip_prefix(redirect) {
            return Some((
                digits + redirect.len() + usize::from(tail.starts_with('&')),
                true,
            ));
        }
    }
    ["&&", "||", "|&", ";", "|", "&"]
        .into_iter()
        .find(|separator| source.starts_with(separator))
        .map(|separator| (separator.len(), false))
}

fn word_end(source: &str) -> (usize, Option<usize>) {
    let mut chars = source.char_indices();
    let mut quote = None;
    let mut equal = None;
    while let Some((offset, ch)) = chars.next() {
        if ch == '\\' && quote != Some('\'') {
            chars.next();
        } else if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() {
            match ch {
                '\'' | '"' => quote = Some(ch),
                ';' | '&' | '|' | '<' | '>' => return (offset, equal),
                ch if ch.is_whitespace() => return (offset, equal),
                '=' if equal.is_none() => equal = Some(offset),
                _ => {}
            }
        }
    }
    (source.len(), equal)
}

pub fn tokens(source: &str) -> Vec<Token<'_>> {
    let mut result = Vec::new();
    let mut rest = source;
    let mut executable = true;
    let mut flags = true;
    let mut redirect_target = false;
    while !rest.is_empty() {
        let whitespace = rest
            .find(|ch: char| !ch.is_whitespace())
            .unwrap_or(rest.len());
        let (length, role) = if whitespace > 0 {
            if rest[..whitespace].contains('\n') {
                executable = true;
                flags = true;
                redirect_target = false;
            }
            (whitespace, Role::Argument)
        } else if let Some((length, redirect)) = operator(rest) {
            redirect_target = redirect;
            if !redirect {
                executable = true;
                flags = true;
            }
            (length, Role::Operator)
        } else if rest.starts_with("\\\n") {
            (2, Role::Argument)
        } else if rest.starts_with("\\\r\n") {
            (3, Role::Argument)
        } else {
            let (length, equal) = word_end(rest);
            let word = &rest[..length];
            let role = if redirect_target {
                redirect_target = false;
                Role::Argument
            } else if executable {
                executable = false;
                Role::Executable
            } else if flags && word.starts_with('-') && word != "-" {
                if word == "--" {
                    flags = false;
                }
                if let Some(equal) = equal {
                    result.push(Token {
                        text: &word[..=equal],
                        role: Role::Flag,
                    });
                    result.push(Token {
                        text: &word[equal + 1..],
                        role: Role::Argument,
                    });
                    rest = &rest[length..];
                    continue;
                }
                Role::Flag
            } else {
                Role::Argument
            };
            (length, role)
        };
        result.push(Token {
            text: &rest[..length],
            role,
        });
        rest = &rest[length..];
    }
    result
}
