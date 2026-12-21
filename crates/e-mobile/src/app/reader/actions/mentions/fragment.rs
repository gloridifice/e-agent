use std::ops::Range;

#[derive(PartialEq)]
pub(super) struct Fragment {
    pub range: Range<usize>,
    pub needle: String,
}

impl Fragment {
    pub fn at(text: &str, cursor: usize) -> Option<Self> {
        let prefix = text.get(..cursor)?;
        let start = prefix.rmatch_indices('@').map(|(i, _)| i).find(|&i| {
            prefix[..i].chars().next_back().is_none_or(|c| {
                c.is_whitespace()
                    || "([{,:;，。：（【、".contains(c)
                    || ('\u{3400}'..='\u{9fff}').contains(&c)
            })
        })?;
        let token = &prefix[start + 1..];
        let (needle, end) = if let Some(body) = token.strip_prefix('"') {
            (body, cursor + usize::from(text[cursor..].starts_with('"')))
        } else {
            if token.contains(char::is_whitespace) || token.contains('@') {
                return None;
            }
            (token, cursor)
        };
        let needle = needle.replace('\\', "/");
        if needle.len() > 1024
            || needle.starts_with('/')
            || needle.contains([':', '"'])
            || needle.chars().any(char::is_control)
            || needle.split('/').any(|s| matches!(s, "." | ".."))
        {
            return None;
        }
        Some(Self {
            range: start..end,
            needle,
        })
    }

    pub fn replacement(&self, text: &str, path: &str) -> (String, usize) {
        let quoted = path.contains(char::is_whitespace) || path.contains('@');
        let mut value = if quoted {
            format!("@\"{path}\"")
        } else {
            format!("@{path}")
        };
        let mut cursor = self.range.start + value.len();
        if path.ends_with('/') {
            cursor -= usize::from(quoted);
        } else if let Some(space) = text[self.range.end..]
            .chars()
            .next()
            .filter(|ch| ch.is_whitespace())
        {
            cursor += space.len_utf8();
        } else {
            value.push(' ');
            cursor += 1;
        }
        (value, cursor)
    }
}
