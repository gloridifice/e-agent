use std::time::Duration;

use e_runtime::{agent::ModelProvider, RuntimeError, RuntimeErrorKind as Kind};
use serde_json::{json, Value};

use super::{catalog, error, tools, AUTH};
use e_agent_acp::{rpc_error, RpcError, Transport};

pub(super) const CONTROL: Duration = e_agent_kernel::timing::CONTROL_TIMEOUT;

pub(super) async fn initialize(
    transport: &mut Transport,
    limit: Duration,
) -> Result<Value, RuntimeError> {
    let result = exchange(transport, "initialize", initialize_params(), limit).await?;
    validate_initialize(result)
}

pub(super) fn initialize_params() -> Value {
    json!({
        "protocolVersion":1,
        "clientCapabilities":{"_meta":{"parameterizedModelPicker":true}},
        "clientInfo":{"name":"e-agent", "version":env!("CARGO_PKG_VERSION")},
    })
}

pub(super) fn validate_initialize(result: Value) -> Result<Value, RuntimeError> {
    if result["protocolVersion"].as_u64() != Some(1) {
        return Err(error(
            Kind::Unsupported,
            "Cursor Agent did not negotiate ACP v1; use a compatible native Cursor Agent CLI",
        ));
    }
    if !result["authMethods"]
        .as_array()
        .is_some_and(|methods| methods.iter().any(|method| method["id"] == "cursor_login"))
    {
        return Err(error(Kind::Unsupported, "ACP launcher did not identify itself as the supported Cursor Agent CLI; do not use Cursor IDE or Grok CLI"));
    }
    Ok(result)
}

pub(super) async fn read_metadata(
    transport: &mut Transport,
    limit: Duration,
    notification: impl FnMut(&str, Value) -> Result<(), RuntimeError>,
) -> Result<ModelProvider, RuntimeError> {
    const UNSUPPORTED: &str = "Cursor Agent did not provide a qualified ACP model directory";
    let result = transport
        .exchange(
            "cursor/list_available_models",
            json!({}),
            limit,
            notification,
            refuse,
        )
        .await?
        .map_err(|rpc| {
            if rpc.code == -32601 {
                error(Kind::Unsupported, UNSUPPORTED)
            } else {
                setup_error(rpc)
            }
        })?;
    model_metadata(result)
}

pub(super) fn model_metadata(result: Value) -> Result<ModelProvider, RuntimeError> {
    catalog::metadata(&result).ok_or_else(|| {
        error(
            Kind::Unsupported,
            "Cursor Agent did not provide a qualified ACP model directory",
        )
    })
}

pub(super) async fn exchange(
    transport: &mut Transport,
    method: &str,
    params: Value,
    limit: Duration,
) -> Result<Value, RuntimeError> {
    transport
        .exchange(method, params, limit, |_, _| Ok(()), refuse)
        .await?
        .map_err(setup_error)
}

pub(super) fn setup_error(rpc: RpcError) -> RuntimeError {
    if rpc.code == -32000 {
        error(Kind::Rejected, AUTH)
    } else {
        error(Kind::Rejected, "Cursor rejected an ACP setup or model control request; verify CLI compatibility and native account access")
    }
}

pub(super) fn refuse(id: Value, method: &str, _: Value) -> Value {
    if method == "session/request_permission" {
        tools::permission(id, None)
    } else {
        rpc_error(
            id,
            -32601,
            "This client does not support the requested Cursor ACP operation",
        )
    }
}
