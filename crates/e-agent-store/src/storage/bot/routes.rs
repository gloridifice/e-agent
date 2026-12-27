use super::*;
use e_runtime::bot::{model_efforts, valid_route_part as valid, MAX_CHOICES};

pub(super) fn save_choices(tx: &Transaction<'_>, routes: &[Choice]) -> Result<()> {
    validate_choices(routes)?;
    let exact: Vec<_> = routes.iter().filter(|c| !c.bot_decides).collect();
    tx.execute(
        "INSERT INTO bot_routes VALUES(1, ?) ON CONFLICT(singleton) DO UPDATE SET choices=excluded.choices",
        [serde_json::to_string(&exact)?],
    )?;
    let mut insert = tx.prepare("INSERT INTO bot_dynamic_routes(position,choice) VALUES(?,?)")?;
    for (position, choice) in routes.iter().enumerate().filter(|(_, c)| c.bot_decides) {
        insert.execute(params![position as i64, serde_json::to_string(choice)?])?;
    }
    Ok(())
}

pub(super) fn choices(sql: &Connection) -> Result<Vec<Choice>> {
    let raw: Option<String> = sql
        .query_row(
            "SELECT choices FROM bot_routes WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else { return Ok(vec![]) };
    let mut choices: Vec<Choice> = serde_json::from_str(&raw)?;
    if choices.iter().any(|c| c.bot_decides) {
        return Err(Error::Invalid("unexpected dynamic Bot route"));
    }
    let mut stmt =
        sql.prepare("SELECT position,choice FROM bot_dynamic_routes ORDER BY position")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let pos = usize::from(row.get::<_, u16>(0)?);
        let choice: Choice = serde_json::from_str(&row.get::<_, String>(1)?)?;
        if !choice.bot_decides || pos > choices.len() || choices.len() >= MAX_CHOICES {
            return Err(Error::Invalid("invalid dynamic Bot route"));
        }
        choices.insert(pos, choice);
    }
    validate_choices(&choices)?;
    Ok(choices)
}

pub(super) fn grants(sql: &Connection) -> Result<Vec<Grant>> {
    let mut catalogs = std::collections::HashMap::new();
    let mut enabled = Vec::new();
    for choice in choices(sql)?.into_iter().filter(|c| c.enabled) {
        let backend = choice.route.backend;
        let directory = match catalogs.entry(backend) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let raw: Option<Vec<u8>> = sql
                    .query_row(
                        "SELECT catalog FROM detached_model_catalogs WHERE backend=?",
                        [backend.name()],
                        |row| row.get(0),
                    )
                    .optional()?;
                entry.insert(raw.map(|bytes| {
                    serde_json::from_slice::<Vec<ModelProvider>>(&bytes).unwrap_or_default()
                }))
            }
        };
        let efforts = match directory {
            Some(providers) => {
                let Some(levels) = model_efforts(providers, &choice.route) else {
                    continue;
                };
                if choice
                    .route
                    .model
                    .as_ref()
                    .and_then(|m| m.reasoning_effort.as_ref())
                    .is_some_and(|e| !levels.contains(e))
                {
                    continue;
                }
                levels
            }
            // Pre-catalog exact grants still require native confirmation. Never infer levels.
            None => Vec::new(),
        };
        if !choice.bot_decides || !efforts.is_empty() {
            enabled.push(Grant { choice, efforts });
        }
    }
    Ok(enabled)
}

fn validate_choices(choices: &[Choice]) -> Result<()> {
    if choices.len() > MAX_CHOICES {
        return Err(Error::Limit("too many Bot routes"));
    }
    for (i, choice) in choices.iter().enumerate() {
        validate_route(&choice.route)?;
        if choice.bot_decides
            && choice
                .route
                .model
                .as_ref()
                .is_some_and(|m| m.reasoning_effort.is_some())
        {
            return Err(Error::Invalid(
                "dynamic Bot route cannot have a fixed effort",
            ));
        }
        validate_text(&choice.note, 1024)?;
        if choices[..i]
            .iter()
            .any(|other| other.route == choice.route && other.bot_decides == choice.bot_decides)
        {
            return Err(Error::Invalid("duplicate Bot route"));
        }
    }
    Ok(())
}

pub(super) fn validate_route(route: &Route) -> Result<()> {
    if !matches!(route.backend, BackendId::Pi | BackendId::Codex)
        || !route.model.as_ref().is_some_and(|model| {
            valid(&model.provider)
                && valid(&model.model)
                && model.reasoning_effort.as_deref().is_none_or(valid)
        })
    {
        return Err(Error::Invalid("invalid Bot assignment route"));
    }
    Ok(())
}
