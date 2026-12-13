use super::{ContextModeLaunch, Native};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

/// A retained Lead runtime whose launched hook policy no longer matches the
/// live native inventory. Recoverable: retire it and prepare one cold process.
pub(crate) const HOOKS_CHANGED: &str =
    "Native hooks changed since the retained Lead runtime started";

/// Launch-time `hooks.state` derived from the live native inventory: every hook
/// is disabled except the context-mode plugin's own (native enablement/trust
/// kept) and the role's exact command hooks, which are trusted by current hash.
fn hook_policy(
    inventory: &[Value],
    expected: &[(String, String)],
    context_mode: bool,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut states = serde_json::Map::new();
    for hook in inventory {
        if context_mode && crate::external_tools::context_mode::plugin_hook(hook) {
            continue;
        }
        let key = hook["key"].as_str().ok_or("Native hook identity missing")?;
        states.insert(key.into(), json!({"enabled":false}));
    }
    for (event, command) in expected {
        let hook = inventory
            .iter()
            .find(|h| {
                h["source"] == "user"
                    && h["handlerType"] == "command"
                    && h["async"] != true
                    && h["eventName"] == *event
                    && h["command"] == *command
            })
            .ok_or("Installed role hook is missing from native inventory")?;
        let hash = hook["currentHash"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
            .ok_or("Native hook hash invalid")?;
        states.insert(
            hook["key"]
                .as_str()
                .ok_or("Native hook key missing")?
                .into(),
            json!({"enabled":true,"trusted_hash":hash}),
        );
    }
    Ok(states)
}

impl Native {
    /// Resolve the Lead hook policy with a short-lived management process so the
    /// retained runtime is launched once with it (no in-place relaunch).
    pub(super) async fn resolve_hook_state(
        binary: &Path,
        project: &str,
        role: Option<&crate::session_roles::Role>,
        context_mode: Option<ContextModeLaunch>,
    ) -> Result<Value, String> {
        let mut probe = Self::start_policy_at(
            binary, None, true, false, false, Some(json!({})), None, None, context_mode,
        ).await?;
        let result = tokio::time::timeout(Duration::from_secs(30), async {
            probe.initialize().await?;
            let inventory = probe.hook_inventory(project).await?;
            let expected = role.map(|r| r.hooks.clone()).unwrap_or_default();
            let context_mode = probe.context_mode_hooks().await;
            hook_policy(&inventory, &expected, context_mode).map(Value::Object)
        })
        .await;
        probe.terminate().await?;
        result.map_err(|_| "Codex hook inspection timed out".to_owned())?
    }
}

impl Native {
    pub(crate) async fn inspect_context_mode_hooks(
        binary: &Path,
        cwd: &Path,
    ) -> Result<Vec<Value>, String> {
        let cwd = cwd
            .canonicalize()
            .map_err(|_| "Codex inspection directory is unavailable")?;
        let cwd_text = cwd
            .to_str()
            .ok_or("Codex inspection directory is not UTF-8")?;
        let mut native = Self::start_policy_at(
            binary,
            None,
            true,
            false,
            false,
            Some(json!({})),
            None,
            Some(&cwd),
            None,
        )
        .await?;
        let result = tokio::time::timeout(Duration::from_secs(8), async {
            native.initialize().await?;
            native.hook_inventory(cwd_text).await
        })
        .await;
        native.terminate().await?;
        result.map_err(|_| "Codex hook inspection timed out".to_owned())?
    }

    pub(crate) async fn check_legacy_context_mode(
        binary: &Path,
        cwd: &Path,
        config_file: &Path,
        expected: &Value,
        remove: bool,
    ) -> Result<(), String> {
        let cwd = cwd
            .canonicalize()
            .map_err(|_| "Codex inspection directory is unavailable")?;
        // The config-only process keeps plugins disabled during preflight and edit.
        let mut native = Self::start_account(binary, &cwd).await?;
        let result = tokio::time::timeout(Duration::from_secs(8), async {
            native.initialize().await?;
            let config = native.request("config/read", json!({"includeLayers":true})).await?;
            let layers = config["layers"].as_array().ok_or("Codex did not return configuration layers")?;
            let user = layers.iter().find(|layer| {
                layer["name"]["type"] == "user"
                    && layer["name"]["profile"].is_null()
                    && layer["name"]["file"].as_str().is_some_and(|file| {
                        Path::new(file).canonicalize().is_ok_and(|path| path == config_file)
                    })
            }).ok_or("Codex did not report the expected user configuration")?;
            if &user["config"]["mcp_servers"]["context-mode"] != expected
                || layers.iter().any(|layer| {
                    !std::ptr::eq(layer, user)
                        && layer["config"]["mcp_servers"].as_object().is_some_and(|servers| {
                            servers.iter().any(|(name, spec)| {
                                crate::external_tools::context_mode::context_server(name, spec)
                            })
                        })
                })
            {
                return Err("The legacy MCP entry changed or is also set in another Codex configuration layer.".into());
            }
            let version = user["version"].as_str().filter(|version| !version.is_empty())
                .ok_or("Codex did not report a configuration version")?;
            if remove {
                native.request("config/value/write", json!({
                    "keyPath":"mcp_servers.context-mode", "value":null,
                    "mergeStrategy":"replace", "expectedVersion":version,
                    "filePath":config_file.to_str().ok_or("Codex configuration path is not UTF-8")?
                })).await.map_err(|_| "Codex could not remove the legacy entry. Refresh Settings and retry the migration.")?;
            }
            Ok(())
        }).await;
        native.terminate().await?;
        result.map_err(|_| {
            "Codex did not finish checking its configuration. Refresh Settings before retrying."
                .to_owned()
        })?
    }

    async fn hook_inventory(&mut self, project: &str) -> Result<Vec<Value>, String> {
        let response = self
            .request("hooks/list", json!({"cwds":[project]}))
            .await?;
        let data = response["data"]
            .as_array()
            .filter(|v| v.len() == 1)
            .ok_or("Native hook inventory invalid")?;
        if data[0]["cwd"] != project || !data[0]["errors"].as_array().is_some_and(|v| v.is_empty())
        {
            return Err("Native hook inventory failed".into());
        }
        data[0]["hooks"]
            .as_array()
            .cloned()
            .ok_or("Native hooks missing".into())
    }
}
impl Native {
    async fn context_mode_hooks(&self) -> bool {
        if self.read_only_role {
            return false;
        }
        match &self.context_mode {
            Some(mode) => mode.allowed && mode.plugin_configured,
            None => crate::external_tools::context_mode::configured().await,
        }
    }

    pub(super) async fn prepare_hooks(
        &mut self,
        project: &str,
        config: &mut Value,
    ) -> Result<(), String> {
        if self.connected
            && let Some(launched) = self.hook_state.clone()
        {
            let expected = self
                .role
                .as_ref()
                .map(|r| r.hooks.clone())
                .unwrap_or_default();
            let before = self.hook_inventory(project).await?;
            let context_mode = self.context_mode_hooks().await;
            let states = hook_policy(&before, &expected, context_mode)?;
            if let Some(role) = &self.role {
                role.verify()?;
            }
            let current = Value::Object(states.clone());
            let retained =
                self.transport.is_some() || self.shared.is_some() || self.retained_lease.is_some();
            if launched == current {
                // Already launched with exactly the current policy (retained
                // runtime or pre-resolved cold Lead). Native re-reads hook
                // files on hooks/list, so this inventory is live evidence.
                for (event, command) in &expected {
                    if !before.iter().any(|h| {
                        h["eventName"] == *event
                            && h["command"] == *command
                            && h["enabled"] != false
                            && h["trustStatus"] == "trusted"
                    }) {
                        return Err("Native hook trust attestation failed".into());
                    }
                }
            } else if retained {
                // Hooks were added, removed, updated or re-trusted since this
                // runtime started. It cannot be relaunched in place: the caller
                // retires it and prepares one cold process. Nothing is blocked.
                return Err(HOOKS_CHANGED.into());
            } else {
                // Unretained process launched without a resolved policy (members):
                // relaunch once with the exact inventory-derived hook state.
                self.terminate().await?;
                let mut next = Self::start_policy_at(
                    &self.binary,
                    None,
                    true,
                    self.session_member,
                    self.read_only_role,
                    Some(Value::Object(states)),
                    self.session_authorization.clone(),
                    None,
                    self.context_mode.clone(),
                )
                .await?;
                next.model = self.model.clone();
                next.effort = self.effort.clone();
                next.instructions = self.instructions.clone();
                next.yolo = self.yolo;
                next.management_identity = self.management_identity.clone();
                next.session_mcp = self.session_mcp.clone();
                next.codebase_slot = self.codebase_slot.clone();
                next.codebase_artifacts = self.codebase_artifacts.clone();
                next.external_tools = self.external_tools.clone();
                next.role = self.role.clone();
                // Bind exclusion before any fallible ownership callback can drop the replacement.
                next.settlement_owner = self.settlement_owner.take();
                next.process_owner = self.process_owner.clone();
                if let (Some(owner), Some(pid)) = (&next.process_owner, next.group) {
                    owner(pid)?;
                }
                *self = next;
                let runtime = self.management(project).await?;
                if !runtime.0 {
                    return Err("Native authentication changed during role preparation".into());
                }
                *config = runtime.1;
                let active = self.hook_inventory(project).await?;
                for (event, command) in &expected {
                    if !active.iter().any(|h| {
                        h["eventName"] == *event
                            && h["command"] == *command
                            && h["enabled"] != false
                            && h["trustStatus"] == "trusted"
                            && before.iter().any(|b| {
                                b["key"] == h["key"] && b["currentHash"] == h["currentHash"]
                            })
                    }) {
                        return Err("Native hook trust attestation failed".into());
                    }
                }
            }
        }
        Ok(())
    }
}
