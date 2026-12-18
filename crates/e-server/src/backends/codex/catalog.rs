use std::{collections::HashSet, path::Path};

use e_runtime::{
    agent::{ModelProvider, MODEL_DISCOVERY_TIMEOUT},
    RuntimeError,
};
use serde::Deserialize;
use serde_json::json;
use tokio::time::timeout;

use super::{
    protocol::{self, Model, Page},
    wire::{decode_value, fault, Wire},
};

const MAX_PROVIDERS: usize = 32;
const PAGE_SIZE: usize = 64;
const MAX_PAGES: usize = 8;
const MAX_TOTAL_MODELS: usize = 2048;

#[derive(Deserialize)]
struct Providers {
    data: Vec<Provider>,
}

#[derive(Deserialize)]
struct Provider {
    id: String,
    name: String,
}

pub(crate) async fn discover(
    executable: &Path,
    cwd: &Path,
) -> Result<Vec<ModelProvider>, RuntimeError> {
    let mut wire = Wire::spawn(executable, cwd)?;
    let result = timeout(MODEL_DISCOVERY_TIMEOUT, probe(&mut wire))
        .await
        .map_err(|_| fault("Codex model discovery deadline elapsed"))
        .and_then(|result| result);
    wire.shutdown().await?;
    result
}

pub(crate) async fn usage(cwd: &Path) -> Option<Vec<crate::usage::window::Window>> {
    let exe = super::CodexFactory::default()
        .probe_executable(cwd)
        .await
        .ok()?;
    let mut wire = Wire::spawn(&exe, cwd).ok()?;
    let result = timeout(MODEL_DISCOVERY_TIMEOUT, async {
        wire.initialize(true).await?;
        wire.exchange("account/rateLimits/read", json!({})).await
    })
    .await;
    wire.shutdown().await.ok()?;
    windows(&result.ok()?.ok()?)
}

fn windows(data: &serde_json::Value) -> Option<Vec<crate::usage::window::Window>> {
    let mut windows = Vec::new();
    let mut append = |id: &str, limits: &serde_json::Value| {
        let group = if id == "codex" { "" } else { id };
        for key in ["primary", "secondary"] {
            let w = &limits[key];
            if let (Some(used), Some(minutes)) =
                (w["usedPercent"].as_f64(), w["windowDurationMins"].as_u64())
            {
                windows.extend(crate::usage::window::Window::new(
                    group,
                    minutes.try_into().unwrap_or_default(),
                    100. - used,
                    w["resetsAt"]
                        .as_i64()
                        .and_then(|t| chrono::DateTime::from_timestamp(t, 0)),
                ));
            }
        }
    };
    if let Some(map) = data["rateLimitsByLimitId"]
        .as_object()
        .filter(|m| !m.is_empty())
    {
        for (id, limits) in map {
            append(id, limits);
        }
    } else {
        append("", data.get("rateLimits")?);
    }
    Some(windows)
}

#[test]
fn usage_reports_only_advertised_windows_without_duplicating_the_default_bucket() {
    let week = json!({"windowDurationMins":10080, "usedPercent":17});
    let weekly = json!({"primary":week, "secondary":null});
    let both = json!({"primary":{"windowDurationMins":300,"usedPercent":96}, "secondary":week});
    for (payload, expected) in [
        (json!({"rateLimits":weekly}), vec![(10080, 83)]),
        (
            json!({"rateLimits":both, "rateLimitsByLimitId":{"codex":both}}),
            vec![(300, 4), (10080, 83)],
        ),
    ] {
        let actual = windows(&payload)
            .unwrap()
            .into_iter()
            .map(|w| (w.minutes, w.remaining))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }
}

async fn probe(wire: &mut Wire) -> Result<Vec<ModelProvider>, RuntimeError> {
    wire.initialize(true).await?;
    let listed: Providers = decode_value(wire.exchange("modelProvider/list", json!({})).await?)?;
    let mut seen = HashSet::new();
    if listed.data.len() > MAX_PROVIDERS
        || listed
            .data
            .iter()
            .any(|provider| !protocol::valid_id(&provider.id) || !seen.insert(provider.id.as_str()))
    {
        return Err(fault(
            "Codex returned an invalid or oversized provider directory",
        ));
    }
    let mut providers = Vec::new();
    let mut remaining = MAX_TOTAL_MODELS;
    for provider in listed.data {
        let catalog = models(wire, &provider.id, &provider.name, remaining).await?;
        remaining -= catalog.models.len();
        if !catalog.models.is_empty() {
            providers.push(catalog);
        }
    }
    Ok(providers)
}

pub(crate) async fn live_models(
    wire: &mut Wire,
    provider: &str,
) -> Result<ModelProvider, RuntimeError> {
    models(wire, provider, provider, PAGE_SIZE * MAX_PAGES).await
}

async fn models(
    wire: &mut Wire,
    provider: &str,
    name: &str,
    max_models: usize,
) -> Result<ModelProvider, RuntimeError> {
    let mut cursor = None;
    let mut cursors = HashSet::new();
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for _ in 0..MAX_PAGES {
        let page: Page<Model> = decode_value(
            wire.exchange(
                "model/list",
                json!({"cursor":cursor,"limit":PAGE_SIZE,"includeHidden":false,"modelProvider":provider}),
            )
            .await?,
        )?;
        if page.data.len() > PAGE_SIZE {
            return Err(fault("Codex exceeded the model catalog page limit"));
        }
        for model in page.data.into_iter().filter(|model| !model.hidden) {
            let model = model.descriptor()?;
            if models.len() >= max_models || !seen.insert(model.id.clone()) {
                return Err(fault(
                    "Codex returned an oversized or ambiguous model catalog",
                ));
            }
            models.push(model);
        }
        let Some(next) = page.next_cursor else {
            return Ok(ModelProvider {
                id: provider.to_owned(),
                name: protocol::label(name, provider),
                models,
            });
        };
        if next.is_empty() || next.len() > 1024 || !cursors.insert(next.clone()) {
            return Err(fault(
                "Codex returned an invalid or repeated model catalog cursor",
            ));
        }
        cursor = Some(next);
    }
    Err(fault(
        "Codex model catalog exceeded the supported page count",
    ))
}
