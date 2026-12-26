use super::*;
use e_runtime::bot::prompts::{Edit, Layer, Settings};

const GLOBAL: &str = "global";

impl Store {
    pub async fn bot_prompts(&self, id: String, edit: Option<Edit>) -> Result<Settings> {
        self.request(move |db| {
            let behavior = if edit.is_some() {
                TransactionBehavior::Immediate
            } else {
                TransactionBehavior::Deferred
            };
            let tx = Transaction::new_unchecked(&db.sql, behavior)?;
            let owner = require_bot(&tx, &id)?;
            let mut current = Settings {
                global: read(&tx, GLOBAL)?,
                local: read(&tx, owner.as_str())?,
            };
            if let Some(Edit { before, after }) = edit {
                if current != before {
                    return Err(Error::Conflict(
                        "Bot prompts changed. Reopen the editor to review them.",
                    ));
                }
                if current.global != after.global {
                    write(&tx, GLOBAL, &after.global)?;
                }
                if current.local != after.local {
                    write(&tx, owner.as_str(), &after.local)?;
                }
                current = after;
            }
            tx.commit()?;
            Ok(current)
        })
        .await
        .map_err(redact)
    }
}

fn read(tx: &Transaction<'_>, scope: &str) -> Result<Layer> {
    let json: Option<String> = tx
        .query_row(
            "SELECT overrides FROM bot_prompt_overrides WHERE scope=?",
            [scope],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_default())
}

fn write(tx: &Transaction<'_>, scope: &str, layer: &Layer) -> Result<()> {
    if layer.is_empty() {
        tx.execute("DELETE FROM bot_prompt_overrides WHERE scope=?", [scope])?;
    } else {
        tx.execute(
            "INSERT INTO bot_prompt_overrides(scope, overrides) VALUES(?,?)
             ON CONFLICT(scope) DO UPDATE SET overrides=excluded.overrides",
            params![scope, serde_json::to_string(layer)?],
        )?;
    }
    Ok(())
}
