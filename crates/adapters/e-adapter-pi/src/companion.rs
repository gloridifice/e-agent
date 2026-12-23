use std::path::Path;

pub(super) struct Assets(tempfile::TempDir, pub(super) String);

impl Assets {
    pub(super) fn materialize() -> anyhow::Result<Self> {
        let directory = tempfile::tempdir()?;
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce)
            .map_err(|e| anyhow::anyhow!("Pi hook initialization failed: {e}"))?;
        let tag = format!("pie-permission-{:02x?}", nonce);
        let hook = include_str!("permission.mjs").replace("__PIE_PERMISSION_TAG__", &tag);
        let subagents = include_str!("subagents.mjs").replace("__PIE_DISPATCH_TAG__", &tag);
        for (name, source) in [
            ("pie-permission.mjs", hook.as_str()),
            ("pie-companion.mjs", include_str!("companion.mjs")),
            ("pie-mcp-companion.mjs", include_str!("mcp_companion.mjs")),
            ("pie-subagents.mjs", subagents.as_str()),
            (
                "pie-steering-companion.mjs",
                include_str!("steering_companion.mjs"),
            ),
            ("pie-btw-companion.mjs", include_str!("btw_companion.mjs")),
            ("pie-side-companion.mjs", include_str!("side_companion.mjs")),
            ("pie-side-helper.mjs", include_str!("side_helper.mjs")),
        ] {
            let path = directory.path().join(name);
            std::fs::write(&path, source)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            }
        }
        Ok(Self(directory, tag))
    }

    pub(super) fn directory(&self) -> &Path {
        self.0.path()
    }
}
