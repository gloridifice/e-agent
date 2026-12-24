use std::{
    path::Path,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
};

use e_runtime::{
    ExecutionBoundary, LaunchRequest, PermissionLevel, RuntimeError, RuntimeErrorKind,
};
use serde_json::{json, Value};

/// Binding-local input for dispatch. The service owns updates and revokes
/// obsolete decision witnesses before publishing a changed effective level.
#[derive(Clone)]
pub struct CodexPermissions(Arc<AtomicU8>);

impl CodexPermissions {
    pub fn new(level: PermissionLevel) -> Self {
        Self(Arc::new(AtomicU8::new(Self::encode(level))))
    }

    pub fn set(&self, level: PermissionLevel) {
        self.0.store(Self::encode(level), Ordering::Release);
    }

    pub fn level(&self) -> PermissionLevel {
        match self.0.load(Ordering::Acquire) {
            2 => PermissionLevel::Full,
            1 => PermissionLevel::Automatic,
            _ => PermissionLevel::Manual,
        }
    }

    fn encode(level: PermissionLevel) -> u8 {
        match level {
            PermissionLevel::Full => 2,
            PermissionLevel::Automatic => 1,
            PermissionLevel::Manual => 0,
        }
    }
}

pub(crate) fn validate(launch: &LaunchRequest) -> Result<(), RuntimeError> {
    if launch.execution == ExecutionBoundary::Native {
        return Ok(());
    }
    if launch.continuation.is_some()
        || !launch.host_tools.is_empty()
        || launch.host_mcp.is_some()
        || !launch.system_guidance.is_empty()
    {
        return Err(RuntimeError::new(
            RuntimeErrorKind::Rejected,
            "Bounded Codex execution requires a fresh thread without host resources",
        ));
    }
    Ok(())
}

/// Resolve the native configuration before asking for a wider launch. Explicit
/// sandbox and review settings win over E's unattended default.
pub(super) struct ManagedPolicy {
    pub full: bool,
    pub restriction: Option<&'static str>,
    sandbox: &'static str,
    approval: &'static str,
}

impl ManagedPolicy {
    pub fn from_config(
        reply: &Value,
        requirements: &Value,
        request_full: bool,
    ) -> Result<Self, RuntimeError> {
        let invalid = || {
            RuntimeError::new(
                RuntimeErrorKind::Rejected,
                "Cannot verify Codex permission settings; no thread was started",
            )
        };
        let config = reply
            .get("config")
            .filter(|c| c.is_object())
            .ok_or_else(invalid)?;
        let origins = reply["origins"].as_object().ok_or_else(invalid)?;
        let managed = match requirements.get("requirements") {
            Some(Value::Null) => false,
            Some(Value::Object(settings)) => {
                if [
                    "defaultPermissions",
                    "allowedPermissionProfiles",
                    "autoReview",
                ]
                .iter()
                .any(|key| settings.get(*key).is_some_and(|v| !v.is_null()))
                {
                    return Err(invalid());
                }
                settings.values().any(|v| !v.is_null())
            }
            _ => return Err(invalid()),
        };
        let nested_origin = |key: &str| {
            origins
                .keys()
                .any(|k| k.split_once('.').is_some_and(|(root, _)| root == key))
        };
        let configured =
            |key: &str| !config[key].is_null() || origins.contains_key(key) || nested_origin(key);
        if ["permissions", "default_permissions", "profile"]
            .into_iter()
            .any(configured)
        {
            return Err(invalid());
        }
        // Selecting our own reviewer in the base user layer is not a sandbox limit.
        let reviewer_limit = match &config["approvals_reviewer"] {
            Value::Null => configured("approvals_reviewer"),
            v if v == "user" => {
                nested_origin("approvals_reviewer")
                    || !origins
                        .get("approvals_reviewer")
                        .is_some_and(base_user_layer)
            }
            _ => return Err(invalid()),
        };
        let explicit_limit = |key: &str, unrestricted: &str| {
            if config[key].is_null() {
                configured(key)
            } else {
                config[key] != unrestricted || nested_origin(key)
            }
        };
        let restriction = if managed {
            Some("native-requirements")
        } else if reviewer_limit || configured("sandbox_workspace_write") {
            Some("native-profile")
        } else if explicit_limit("sandbox_mode", "danger-full-access") {
            Some("native-sandbox")
        } else if explicit_limit("approval_policy", "never") {
            Some("native-approval")
        } else {
            None
        };
        let full = request_full && restriction.is_none();
        if full {
            return Ok(Self {
                full,
                restriction,
                sandbox: "danger-full-access",
                approval: "never",
            });
        }
        let sandbox = match &config["sandbox_mode"] {
            Value::Null => "read-only",
            v if v == "workspace-write" => "workspace-write",
            v if v == "read-only" || v == "danger-full-access" => "read-only",
            _ => return Err(invalid()),
        };
        let approval = match &config["approval_policy"] {
            Value::Null => "on-request",
            v if v == "untrusted" => "untrusted",
            v if v == "on-request" => "on-request",
            v if v == "never" => "never",
            _ => return Err(invalid()),
        };
        Ok(Self {
            full,
            restriction,
            sandbox,
            approval,
        })
    }

    pub fn reviews_allowed(&self) -> bool {
        // A live binding may enter Full after a read-only startup. Only a
        // pinned non-interactive native profile rules out future callbacks.
        self.restriction.is_none() || self.approval != "never"
    }

    pub fn trace_start(
        &self,
        binding: e_runtime::Binding,
        level: PermissionLevel,
        confirmed: bool,
    ) {
        if trace_enabled() {
            eprintln!("codex policy binding={}:{} level={} limit={} thread_request={}/{}/user confirmed={confirmed}", binding.instance, binding.epoch, level.name(), self.restriction.unwrap_or("none"), self.sandbox, self.approval);
        }
    }

    pub fn configure(&self, params: &mut Value) {
        params["sandbox"] = json!(self.sandbox);
        params["approvalPolicy"] = json!(self.approval);
        params["approvalsReviewer"] = json!("user");
    }

    pub fn confirm(&self, reply: &Value) -> Result<(), RuntimeError> {
        let expected = match self.sandbox {
            "read-only" => "readOnly",
            "workspace-write" => "workspaceWrite",
            _ => "dangerFullAccess",
        };
        if reply["sandbox"]["type"] != expected
            || reply["approvalPolicy"] != self.approval
            || reply["approvalsReviewer"] != "user"
        {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Rejected,
                "Codex did not confirm the requested sandbox and approval policy; nothing was sent",
            ));
        }
        Ok(())
    }
}

fn base_user_layer(origin: &Value) -> bool {
    let name = &origin["name"];
    name["type"] == "user"
        && name.get("profile") == Some(&Value::Null)
        && name["file"]
            .as_str()
            .is_some_and(|file| Path::new(file).is_absolute())
        && origin["version"].as_str().is_some_and(|v| !v.is_empty())
}

pub(super) fn trace_enabled() -> bool {
    cfg!(debug_assertions)
        && std::env::var_os("EAGENT_CODEX_POLICY_TRACE").is_some_and(|v| v == "1")
}

#[cfg(test)]
#[test]
fn permissions_require_native_evidence_and_respect_restrictions() {
    let defaults = json!({"config": {}, "origins": {}});
    let none = json!({"requirements": null});
    let policy = ManagedPolicy::from_config(&defaults, &none, true).unwrap();
    assert!(policy.full);
    for reply in [
        json!({"sandbox":{"type":"readOnly"},"approvalPolicy":"never","approvalsReviewer":"user"}),
        json!({"sandbox":{"type":"dangerFullAccess"},"approvalPolicy":"on-request","approvalsReviewer":"user"}),
        json!({"sandbox":{"type":"dangerFullAccess"},"approvalPolicy":"never"}),
    ] {
        assert!(policy.confirm(&reply).is_err());
    }
    let restricted =
        json!({"config":{"approval_policy":"never","sandbox_mode":"read-only"},"origins":{}});
    let limited = ManagedPolicy::from_config(&restricted, &none, true).unwrap();
    assert!(!limited.full && !limited.reviews_allowed());
    let org = json!({"requirements":{"allowedSandboxModes":["read-only"]}});
    assert!(
        !ManagedPolicy::from_config(&defaults, &org, true)
            .unwrap()
            .full
    );
    assert!(ManagedPolicy::from_config(&defaults, &json!({}), true).is_err());
    assert!(ManagedPolicy::from_config(&json!({"config":{}}), &none, true).is_err());
}

#[cfg(test)]
#[test]
fn permissions_distinguish_user_reviewer_from_execution_limits() {
    let origin = json!({
        "name":{"type":"user", "file":std::env::temp_dir().join("config.toml"), "profile":null},
        "version":"v1"
    });
    let reviewer =
        json!({"config":{"approvals_reviewer":"user"},"origins":{"approvals_reviewer":origin}});
    let none = json!({"requirements":null});
    let full = |reply: &Value| ManagedPolicy::from_config(reply, &none, true).unwrap().full;
    assert!(full(&reviewer));
    for (key, value) in [
        ("approvals_reviewer", Value::Null),
        ("sandbox_mode", json!("read-only")),
        ("approval_policy", json!("on-request")),
    ] {
        let mut pinned = reviewer.clone();
        pinned["config"][key] = value;
        assert!(!full(&pinned), "{key}");
    }
    for (key, value) in [
        ("approvals_reviewer", "User"),
        ("approvals_reviewer", "auto_review"),
        ("profile", "work"),
    ] {
        let mut unsupported = reviewer.clone();
        unsupported["config"][key] = json!(value);
        assert!(ManagedPolicy::from_config(&unsupported, &none, true).is_err());
    }
    for origins in [
        json!({}),
        json!({"approvals_reviewer":null}),
        json!({"approvals_reviewer":origin, "approvals_reviewer.other":origin}),
        json!({"approvals_reviewer":origin, "approval_policy.granular":origin}),
    ] {
        assert!(!full(
            &json!({"config":reviewer["config"], "origins":origins})
        ));
    }
    for (key, value) in [("type", "system"), ("profile", "work")] {
        let mut sourced = reviewer.clone();
        sourced["origins"]["approvals_reviewer"]["name"][key] = json!(value);
        assert!(!full(&sourced));
    }
}

pub(super) struct Sandbox {
    pub execution: ExecutionBoundary,
    cwd: String,
}

impl Sandbox {
    pub fn configure_thread(
        mut execution: ExecutionBoundary,
        cwd: &str,
        config: &Value,
        params: &mut Value,
    ) -> Result<Self, RuntimeError> {
        let settings = config
            .get("config")
            .filter(|v| v.is_object())
            .ok_or_else(unconfirmed)?;
        if !settings["default_permissions"].is_null()
            || !settings["permissions"].is_null()
            || !settings["profile"].is_null()
        {
            return Err(unconfirmed());
        }
        match &settings["sandbox_mode"] {
            v if v == "read-only" => execution = ExecutionBoundary::ReadOnly,
            v if v.is_null() || v == "workspace-write" || v == "danger-full-access" => {}
            _ => return Err(unconfirmed()),
        }
        params["sandbox"] = json!(if execution == ExecutionBoundary::WorkspaceWrite {
            "workspace-write"
        } else {
            "read-only"
        });
        params["approvalPolicy"] = json!("never");
        params["approvalsReviewer"] = json!("user");
        params["ephemeral"] = json!(true);
        params["config"] = json!({
            "web_search": "disabled", "mcp_servers": {}, "plugins": {},
            "agents.enabled": false, "features.multi_agent": false, "features.multi_agent_v2": false,
            "features.apps": false, "features.plugins": false, "features.hooks": false,
            "features.js_repl": false, "features.image_generation": false,
            "sandbox_workspace_write": {
                "writable_roots":[],"network_access":false,"exclude_tmpdir_env_var":true,"exclude_slash_tmp":true
            }
        });
        // Native tables merge across layers; an empty table alone need not clear entries.
        for key in ["mcp_servers", "plugins"] {
            if let Some(entries) = settings[key].as_object() {
                for name in entries.keys() {
                    params["config"][key][name] = json!({"enabled":false});
                }
            }
        }
        Ok(Self {
            execution,
            cwd: cwd.into(),
        })
    }

    pub async fn confirm_thread(&mut self, reply: &Value) -> Result<(), RuntimeError> {
        let sandbox = &reply["sandbox"];
        for roots in [
            reply.get("runtimeWorkspaceRoots"),
            reply["thread"]["environments"][0].get("runtimeWorkspaceRoots"),
            sandbox.get("writableRoots"),
        ]
        .into_iter()
        .flatten()
        {
            for root in roots.as_array().ok_or_else(unconfirmed)? {
                let path = root.as_str().ok_or_else(unconfirmed)?;
                if !super::same_workspace(Path::new(&self.cwd), Path::new(path)).await {
                    return Err(unconfirmed());
                }
            }
        }
        if reply["approvalPolicy"] != "never"
            || reply.get("approvalsReviewer").is_some_and(|v| v != "user")
            || reply["thread"].get("ephemeral").is_some_and(|v| v != true)
            || sandbox.get("networkAccess").is_some_and(|v| v != false)
        {
            return Err(unconfirmed());
        }
        if sandbox["type"] == "readOnly"
            && sandbox
                .get("writableRoots")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
        {
            self.execution = ExecutionBoundary::ReadOnly;
        } else if self.execution != ExecutionBoundary::WorkspaceWrite
            || sandbox["type"] != "workspaceWrite"
            || sandbox["excludeSlashTmp"] != true
            || sandbox["excludeTmpdirEnvVar"] != true
        {
            return Err(unconfirmed());
        }
        Ok(())
    }

    pub(crate) fn configure_turn(&self, params: &mut Value) {
        params["cwd"] = json!(self.cwd);
        params["approvalPolicy"] = json!("never");
        params["approvalsReviewer"] = json!("user");
        params["sandboxPolicy"] = if self.execution == ExecutionBoundary::WorkspaceWrite {
            json!({"type":"workspaceWrite","writableRoots":[self.cwd],"networkAccess":false,"excludeSlashTmp":true,"excludeTmpdirEnvVar":true})
        } else {
            json!({"type":"readOnly","networkAccess":false})
        };
    }
}

fn unconfirmed() -> RuntimeError {
    RuntimeError::new(
        RuntimeErrorKind::Rejected,
        "Codex did not confirm the constrained sandbox and approval policy",
    )
}
