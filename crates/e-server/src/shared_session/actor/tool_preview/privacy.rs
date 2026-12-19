//! Local display policy. Never use this more permissive check to authorize sharing.

pub(super) fn protected(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("private key-----")
        || lower.contains("private key block-----")
        || lower.split("://").skip(1).any(private_url)
    {
        return true;
    }
    let mut rest = lower.as_str();
    while !rest.is_empty() {
        let start = rest.trim_start_matches(|c: char| !part(c));
        let len = start.find(|c: char| !part(c)).unwrap_or(start.len());
        let (word, tail) = start.split_at(len);
        rest = tail;
        if private_file(word) || key_material(word) {
            return true;
        }
        if word == "bearer" && tail.starts_with(char::is_whitespace) && !tail.trim().is_empty() {
            return true;
        }
        if matches!(word, "-u" | "--user" | "--proxy-user")
            && tail
                .trim_start_matches('=')
                .split_whitespace()
                .next()
                .is_some_and(|v| v.contains(':') && !v.contains("://"))
        {
            return true;
        }
        if credential_name(word) {
            let value = tail.trim_start_matches(['\\', '\'', '"']).trim_start();
            if value.starts_with(['=', ':'])
                || (word.starts_with('-')
                    && tail.starts_with(char::is_whitespace)
                    && !value.is_empty())
            {
                return true;
            }
        }
    }
    false
}

fn part(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn credential_name(word: &str) -> bool {
    [
        "authorization",
        "password",
        "passwd",
        "secret",
        "secret_key",
        "secret-key",
        "secretkey",
        "secret_access_key",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "private_key",
        "private-key",
        "privatekey",
    ]
    .iter()
    .any(|suffix| word.ends_with(suffix))
}

fn key_material(word: &str) -> bool {
    ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-"]
        .iter()
        .any(|prefix| word.strip_prefix(prefix).is_some_and(|s| s.len() >= 8))
}

fn private_file(name: &str) -> bool {
    matches!(
        name,
        ".env"
            | ".netrc"
            | ".npmrc"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
            | "credentials"
            | "credentials.json"
    ) || (name.starts_with(".env.")
        && !matches!(name, ".env.example" | ".env.sample" | ".env.template"))
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || (matches!(
            name.split(['-', '_', '.']).next(),
            Some("secret" | "secrets")
        ) && matches!(
            name.rsplit_once('.'),
            Some((_, "txt" | "json" | "yaml" | "yml" | "toml"))
        ))
}

fn private_url(url: &str) -> bool {
    let end = url
        .find([' ', '\t', '\r', '\n', '\'', '"', '<', '>'])
        .unwrap_or(url.len());
    let url = &url[..end];
    if url
        .split(['/', '?', '#'])
        .next()
        .is_some_and(|host| host.contains('@'))
    {
        return true;
    }
    url.split(['?', '#']).skip(1).any(|query| {
        url::form_urlencoded::parse(query.as_bytes()).any(|(name, value)| {
            if value.is_empty() {
                return false;
            }
            let name = name.to_ascii_lowercase();
            credential_name(&name)
                || matches!(
                    name.as_str(),
                    "key"
                        | "auth"
                        | "sig"
                        | "signature"
                        | "credential"
                        | "x-amz-signature"
                        | "x-goog-signature"
                )
        })
    })
}
