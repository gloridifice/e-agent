use serde_json::Value;
pub(super) fn model_name(model: &Value) -> Option<String> {
    model
        .get("name")
        .or_else(|| model.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}
pub(super) fn is_automatic(reason: Option<&str>) -> bool {
    matches!(reason, Some("threshold" | "overflow"))
}
