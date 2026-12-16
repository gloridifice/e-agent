use e_agent::storage::{Inspection, UsedModel};
use e_runtime::BackendId;
use e_tui::Config;

pub(crate) async fn choose(
    inspection: &Inspection,
    config: &Config,
    required_backend: Option<BackendId>,
) -> anyhow::Result<Option<UsedModel>> {
    let accepts = |backend| {
        config.agents.contains(backend)
            && backend != BackendId::Dsh
            && required_backend.is_none_or(|id| id == backend)
    };
    if let Some((backend, provider, model)) = config
        .startup_model
        .route()
        .filter(|route| accepts(route.0))
    {
        return Ok(Some(UsedModel {
            backend,
            provider: provider.into(),
            model: model.into(),
        }));
    }
    Ok(inspection
        .last_used_model()
        .await?
        .filter(|route| accepts(route.backend)))
}
