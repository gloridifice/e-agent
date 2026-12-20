use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use e_runtime::{
    agent::{ActivityState, TimelineFact},
    tool_snapshot::ToolSnapshot,
};

impl ConversationResources {
    /// Only at shared completion. An external operand is never a file source.
    pub(crate) async fn publish_result_image(
        &self,
        call: &str,
        mut snapshot: ToolSnapshot,
    ) -> Result<Publication> {
        snapshot.call = Some(call.to_owned());
        snapshot.raw_call = None;
        self.publish(call, move |owner| {
            let lease = &owner._lease;
            let load = |result| snapshot.load_field(&lease.store().root, lease.id().as_str(), result);
            let (TimelineFact::ToolCall(tool), _) = load(false)? else {
                bail!("missing image call")
            };
            let (result, payload) = load(true)?;
            ensure!(
                matches!(&result, TimelineFact::ToolResult { activity_id, state: ActivityState::Success, .. } if activity_id == &tool.id)
                    && inspection::public_image(&tool, &result),
                "unavailable image result"
            );
            let payload = payload.context("missing image result")?;
            let mut images = payload["content"]
                .as_array()
                .context("missing content")?
                .iter()
                .filter(|part| part["type"] == "image");
            let part = images.next().context("no image")?;
            ensure!(images.next().is_none(), "ambiguous image result");
            let format = part["mimeType"]
                .as_str()
                .and_then(ImageFormat::from_mime_type)
                .context("invalid image type")?;
            let data = part["data"].as_str().context("missing image data")?;
            ensure!(data.len() <= (MAX_RESOURCE_BYTES as usize).div_ceil(3) * 4, "oversized image");
            image_bodies(&STANDARD.decode(data)?, format)
        })
        .await
    }
}
