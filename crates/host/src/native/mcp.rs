use super::Native;
use super::runtime::MCP_STATUS_TIMEOUT;
use deck2_shared::{Decision, DecisionResponse, DecisionState};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) const UNVERIFIED_CONTEXT: &str =
    "Context Mode MCP could not be verified before dispatch";

// Scoped to a single cold pre-dispatch retry. Never apply a fallback to
// another session or a member, or mutate a native profile to obtain it.
tokio::task_local! { pub(super) static ISOLATE_CONTEXT: (); }
pub(super) fn isolated() -> bool { ISOLATE_CONTEXT.try_with(|_| ()).is_ok() }

impl Native {
    pub(super) fn prepare_overrides(
        &mut self,
        project: &str,
        configured_servers: &Value,
    ) -> Result<(serde_json::Map<String, Value>, usize), String> {
        let servers = configured_servers
            .as_object()
            .ok_or("Native MCP inventory unavailable; dispatch blocked")?;
        // Use explicit per-server disables. An empty TOML/JSON map merges with inherited
        // maps and is deliberately NOT used as evidence that MCP has been disabled.
        let mut overrides = serde_json::Map::new();
        // Rebind the policy on cold starts, historical resumes and retained loads.
        overrides.insert("agents".into(), json!({"enabled":false}));
        let mut disabled = serde_json::Map::new();
        for key in servers
            .keys()
            .filter(|key| !self.connected || self.read_only_role || suppressed_session_server(key))
        {
            disabled.insert(key.clone(), json!({"enabled":false}));
        }
        if let Some(spec) = &self.session_mcp {
            if servers.contains_key("deck-session") {
                return Err("Managed session MCP name conflicts with native configuration".into());
            }
            let mut spec = spec.clone();
            // Exact host-owned operations only. Native/user MCP inventory and
            // the server default retain their policies. Host handlers enforce
            // authority and protected effect relays still require a decision.
            let mut policies = spec["tools"].as_object().cloned().unwrap_or_default();
            for tool in crate::session_mcp::tools(self.session_member)
                .as_array()
                .unwrap()
            {
                if crate::session_mcp::coordination_tool(
                    self.session_member,
                    tool["name"].as_str().unwrap(),
                ) || tool["annotations"]["readOnlyHint"] == true
                {
                    policies.insert(
                        tool["name"].as_str().unwrap().into(),
                        json!({"approval_mode":"approve"}),
                    );
                }
            }
            spec["tools"] = Value::Object(policies);
            disabled.insert("deck-session".into(), spec);
        }
        if self.connected && self.read_only_role {
            for key in servers.keys() {
                let allowed = if key == "codebase-memory" || key.ends_with("-codebase-memory") {
                    Some(vec![
                        "search_graph",
                        "trace_path",
                        "get_code_snippet",
                        "check_index_coverage",
                        "query_graph",
                        "get_architecture",
                        "search_code",
                        "index_status",
                        "list_projects",
                    ])
                } else if key == "context7" || key.ends_with("-context7") {
                    Some(vec!["resolve-library-id", "query-docs"])
                } else if key == "web-search" || key.ends_with("-web-search") {
                    Some(vec!["search", "extract"])
                } else {
                    None
                };
                if let Some(mut allowed) = allowed {
                    if let Some(selected) = servers[key]["enabled_tools"].as_array() {
                        allowed.retain(|tool| selected.iter().any(|v| v.as_str() == Some(tool)));
                    }
                    disabled.insert(key.clone(), json!({"enabled_tools":allowed}));
                }
            }
        }
        self.prepare_managed_codebase(project, configured_servers, servers, &mut disabled)?;
        self.prepare_external_tools(project, servers, &mut disabled)?;
        self.excluded_context_servers.clear();
        self.context_catalog_eligible = false;
        if let Some(mode) = &self.context_mode {
            let mut declared = servers.iter().filter(|(name, spec)| {
                crate::external_tools::context_mode::context_server(name, spec)
            });
            if !mode.allowed {
                self.excluded_context_servers.insert("context-mode".into());
                for (name, _) in declared {
                    disabled.insert(name.clone(), json!({"enabled":false}));
                    self.excluded_context_servers.insert(name.clone());
                }
            } else {
                self.context_catalog_eligible = match declared.next() {
                    // Native plugin registrations may be absent from config/read.
                    None => mode.plugin_configured,
                    Some((name, spec)) => {
                        name == "context-mode" && spec["enabled"] != false && declared.next().is_none()
                    }
                };
            }
        }
        if isolated() {
            if !self.connected || self.session_member || self.read_only_role
                || !servers.get("context-mode").is_some_and(|server| {
                    server.is_object() && server.get("required").is_none_or(|v| v.is_null() || v == false)
                })
            {
                return Err("Unable to prove Context Mode is an optional direct server".into());
            }
            disabled.insert("context-mode".into(), json!({"enabled":false}));
            self.capability_note.push_str(" Context Mode MCP is unavailable for this turn. Use the remaining verified tools.");
        }
        // config/read serializes absent optional durations as null. Native's
        // JSON-to-TOML override path cannot represent null; omission preserves
        // that effective absence without turning it into the string "null".
        for spec in disabled.values_mut() {
            if let Some(fields) = spec.as_object_mut() {
                fields.retain(|_, v| !v.is_null());
            }
        }
        overrides.insert("mcp_servers".into(), Value::Object(disabled));
        if let Some(effort) = &self.effort {
            overrides.insert("model_reasoning_effort".into(), json!(effort));
        }
        Ok((overrides, servers.len()))
    }

    fn prepare_managed_codebase(
        &mut self,
        project: &str,
        configured_servers: &Value,
        servers: &serde_json::Map<String, Value>,
        disabled: &mut serde_json::Map<String, Value>,
    ) -> Result<(), String> {
        if self.connected && self.external_tools.is_none() {
            if let Some(backend) = &self.codebase {
                backend.verify()?;
            }
            if self.codebase.is_none() {
                let artifacts = self
                    .codebase_artifacts
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(crate::managed_tools::default_root)?;
                if let Some(selection) = crate::session_codebase::Selection::scoped(
                    Path::new(project),
                    configured_servers,
                    &crate::session_codebase::Selection::helper_path_at(&artifacts)?,
                )? {
                    if selection.spec["enabled"] == false {
                        self.capability_note = "Managed codebase-memory is disabled; use exact source read/search fallback.".into();
                        disabled.insert("codebase-memory".into(), json!({"enabled":false}));
                    } else {
                        match crate::session_codebase::Backend::prepare(selection) {
                            Ok(mut backend) => {
                                if let (Some(slot), Some(config)) =
                                    (&self.codebase_slot, &self.session_mcp)
                                {
                                    if let Err(error) = backend.bind(
                                        Path::new(project),
                                        config,
                                        slot,
                                        self.read_only_role,
                                    ) {
                                        *slot.lock().unwrap() = None;
                                        disabled.insert(
                                            "codebase-memory".into(),
                                            json!({"enabled":false}),
                                        );
                                        self.capability_note = format!(
                                            "Managed graph freshness unavailable: {error}. Use exact source fallback."
                                        );
                                        // No unguarded managed path may escape to the native loader.
                                        backend.spec["enabled"] = json!(false);
                                    }
                                } else {
                                    backend.spec["enabled"] = json!(false);
                                }
                                let guarded = backend.spec["enabled"] == true;
                                self.codebase = Some(backend);
                                if guarded {
                                    self.capability_note = "Managed codebase-memory uses an authenticated freshness guard. The host refreshes an identity-verified existing index off turn admission. Unknown/stale/updating/failed graphs return explicit source fallback. Missing indexes require separate authorized preparation; watcher labels do not certify freshness.".into();
                                }
                            }
                            Err(error)
                                if error.contains("integrity")
                                    || error.contains("changed")
                                    || error.contains("conflict") =>
                            {
                                return Err(error);
                            }
                            Err(error) => {
                                if servers.contains_key("codebase-memory") {
                                    disabled
                                        .insert("codebase-memory".into(), json!({"enabled":false}));
                                }
                                self.capability_note = format!(
                                    "Selected Deck-owned codebase-memory unavailable: {error}. Prepare the helper in Settings; use exact source read/search fallback meanwhile."
                                );
                            }
                        }
                    }
                }
            }
            if self.codebase.is_none() {
                let artifacts = self
                    .codebase_artifacts
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(crate::managed_tools::default_root)?;
                let helper = crate::session_codebase::Selection::helper_path_at(&artifacts)?;
                if servers
                    .get("codebase-memory")
                    .is_none_or(|s| s["command"].as_str() == helper.to_str() && s["url"].is_null())
                {
                    // Explicitly disable a prior managed per-thread server too.
                    // Disabled entries still require a valid native transport.
                    let mut inactive = servers.get("codebase-memory").cloned().unwrap_or(json!({
                        "command": std::env::current_exe().map_err(|_| "Host executable unavailable")?,
                        "args": ["codebase-bridge"]
                    }));
                    inactive["enabled"] = json!(false);
                    disabled.insert("codebase-memory".into(), inactive);
                    if self.capability_note.is_empty() {
                        self.capability_note = "Managed codebase-memory disabled by project capability choice; use exact source fallback.".into();
                    }
                } else {
                    self.capability_note = "Personal native codebase-memory configuration preserved. Deck-managed graph freshness is not selected for this attempt; native restrictions remain effective.".into();
                }
            }
            if let Some(backend) = &self.codebase {
                let mut spec = backend.spec.clone();
                if self.read_only_role {
                    let mut allowed = vec![
                        "search_graph",
                        "trace_path",
                        "get_code_snippet",
                        "check_index_coverage",
                        "query_graph",
                        "get_architecture",
                        "search_code",
                        "index_status",
                        "list_projects",
                    ];
                    if let Some(selected) = spec["enabled_tools"].as_array() {
                        allowed.retain(|tool| selected.iter().any(|v| v.as_str() == Some(tool)));
                    }
                    spec["enabled_tools"] = json!(allowed);
                }
                disabled.insert("codebase-memory".into(), spec);
            }
        }
        Ok(())
    }

    fn prepare_external_tools(
        &mut self,
        project: &str,
        servers: &serde_json::Map<String, Value>,
        disabled: &mut serde_json::Map<String, Value>,
    ) -> Result<(), String> {
        if self.connected
            && let Some((settings, trusted, home)) = &self.external_tools
        {
            let entries = crate::external_tools::servers(
                settings,
                home,
                Path::new(project),
                *trusted,
                self.read_only_role,
            );
            for (name, mut spec) in entries.as_object().unwrap().clone() {
                if servers.contains_key(&name) {
                    return Err("Deck tool name conflicts with native configuration".into());
                }
                spec["cwd"] = json!(project);
                if name == "deck-codebase-memory" && spec["enabled"] == true {
                    let runtime = if let Some(path) = self.retired_paths.iter().find(|p| {
                        p.file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with("d2tool-"))
                            && p.is_dir()
                    }) {
                        path.clone()
                    } else {
                        let path = tempfile::Builder::new()
                            .prefix("d2tool-")
                            .tempdir_in("/tmp")
                            .map_err(|_| "Tool runtime unavailable")?
                            .keep();
                        self.retired_paths.push(path.clone());
                        path
                    };
                    spec["env"]["CBM_RUNTIME_DIR"] = json!(runtime);
                }
                disabled.insert(name, spec);
            }
            self.capability_note = if settings.rtk
                && *trusted
                && crate::external_tools::Tool::Rtk.executable(home).is_file()
            {
                format!(
                    "RTK is enabled. Use the executable {:?} explicitly for supported shell commands to compress their output. Do not install hooks or alter runner configuration. Codebase Memory uses its native index and watcher; check index_status and coverage before relying on graph results. Use exact source fallback when unavailable.",
                    crate::external_tools::Tool::Rtk.executable(home)
                )
            } else {
                "Selected external tools are injected under deck-codebase-memory and deck-context7. Use exact source fallback when the code index is unavailable; check coverage before completeness claims.".into()
            };
        }
        Ok(())
    }
}

impl Native {
    pub(super) async fn verify_session_mcp(&mut self, thread: &str) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + MCP_STATUS_TIMEOUT;
        let retained_lead = self.retained_full_lead();
        loop {
            self.timing.mcp_inventory_passes += 1;
            self.admitted_mcp.clear();
            self.mcp_catalog.clear();
            let mut session_starting = false;
            let mut cursor = Value::Null;
            let mut seen = false;
            let mut starting = false;
            let mut optional_starting = false;
            for page in 0..16 {
                let started = Instant::now();
                let inventory=self.request("mcpServerStatus/list",json!({"threadId":thread,"detail":"toolsAndAuthOnly","cursor":cursor,"limit":100})).await?;
                let rpc_ms = started.elapsed().as_millis() as u64;
                self.timing.mcp_inventory_ms += rpc_ms;
                if self.timing.mcp_inventory_passes > 1 {
                    self.timing.mcp_retry_rpc_ms += rpc_ms;
                } else if page == 0 {
                    self.timing.mcp_initial_page_ms += rpc_ms;
                } else {
                    self.timing.mcp_pagination_ms += rpc_ms;
                }
                self.timing.mcp_status_requests += 1;
                let validation = Instant::now();
                let entries = inventory["data"]
                    .as_array()
                    .ok_or("Native MCP inventory malformed")?;
                self.timing.mcp_inventory_entries += entries.len() as u64;
                for entry in entries {
                    let name = entry["name"].as_str().ok_or("Native MCP name missing")?;
                    // Persist presentation metadata only, never native transport,
                    // authentication material, descriptions or server error text.
                    let tools: Vec<_> = entry["tools"]
                        .as_object()
                        .into_iter()
                        .flat_map(|tools| tools.keys().cloned())
                        .collect();
                    self.mcp_catalog.push(json!({"name":name,
                        "status":entry["runtimeStatus"].as_str().unwrap_or("unknown"), "tools":tools}));
                    if self.excluded_context_servers.contains(name)
                        && (entry["runtimeStatus"] != "disabled"
                            || !entry["tools"].as_object().is_some_and(|tools| tools.is_empty()))
                    {
                        return Err("Codex still exposes Context Mode after it was disabled. Check its registration in Settings → External Tools.".into());
                    }
                    if isolated() && name == "context-mode"
                        && (entry["runtimeStatus"] != "disabled"
                            || !entry["tools"].as_object().is_some_and(|tools|tools.is_empty())) {
                        return Err("Context Mode isolation could not be confirmed before dispatch".into());
                    }
                    if entry["runtimeStatus"] == "disabled" {
                        continue;
                    }
                    if name == "deck-session" {
                        seen = true;
                        if entry["runtimeStatus"] == "starting"
                            || entry["runtimeStatus"] == "notStarted"
                        {
                            starting = true;
                            session_starting = true;
                            continue;
                        }
                        if entry["runtimeStatus"] != "connected" {
                            return Err("Session MCP runtime is not connected".into());
                        }
                        let tools = entry["tools"]
                            .as_object()
                            .filter(|_| entry["toolsError"].is_null())
                            .ok_or("Session MCP tool inventory missing")?;
                        let inventory = crate::session_mcp::tools(self.session_member);
                        let required = inventory
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|t| t["name"].as_str().unwrap())
                            .collect::<Vec<_>>();
                        if required.iter().any(|name| !tools.contains_key(*name))
                            || self.session_member
                                && tools.keys().any(|name| !required.contains(&name.as_str()))
                        {
                            return Err("Session MCP runtime tools differ from caller role".into());
                        }
                    } else if name == "codebase-memory"
                        && self.codebase.is_some()
                        && matches!(
                            entry["runtimeStatus"].as_str(),
                            Some("starting" | "notStarted")
                        )
                    {
                        starting = true;
                        continue;
                    } else if self.read_only_role {
                        let allowed = if name == "codebase-memory"
                            || name.ends_with("-codebase-memory")
                        {
                            vec![
                                "search_graph",
                                "trace_path",
                                "get_code_snippet",
                                "check_index_coverage",
                                "query_graph",
                                "get_architecture",
                                "search_code",
                                "index_status",
                                "list_projects",
                            ]
                        } else if name == "context7" || name.ends_with("-context7") {
                            vec!["resolve-library-id", "query-docs"]
                        } else if name == "web-search" || name.ends_with("-web-search") {
                            vec!["search", "extract"]
                        } else {
                            return Err("Read-only member exposes an unadmitted native MCP".into());
                        };
                        if entry["runtimeStatus"] == "connected"
                            && (!entry["toolsError"].is_null()
                                || entry["tools"].as_object().is_none_or(|tools| {
                                    tools.keys().any(|tool| !allowed.contains(&tool.as_str()))
                                }))
                        {
                            return Err("Read-only MCP tool isolation failed".into());
                        }
                    } else if suppressed_session_server(name) {
                        return Err("Suppressed session MCP remains active".into());
                    }
                    // Personal and plugin tools can run without an elicitation. Wait
                    // for a determinate runtime observation before admitting a turn.
                    if retained_lead && name != "deck-session" {
                        match entry["runtimeStatus"].as_str() {
                            Some("starting" | "notStarted") => optional_starting = true,
                            Some("connected")
                                if entry["tools"].is_object() && entry["toolsError"].is_null() => {}
                            Some("failed" | "cancelled" | "authenticationRequired") => {}
                            _ if name == "context-mode" && !isolated() => return Err(UNVERIFIED_CONTEXT.into()),
                            _ => {
                                return Err(
                                    "Optional MCP runtime could not be verified before dispatch"
                                        .into(),
                                );
                            }
                        }
                    }
                    if entry["runtimeStatus"] == "connected"
                        && entry["toolsError"].is_null()
                        && entry["tools"]
                            .as_object()
                            .is_some_and(|tools| !tools.is_empty())
                    {
                        self.admitted_mcp.insert(
                            name.into(),
                            entry["tools"]
                                .as_object()
                                .unwrap()
                                .keys()
                                .cloned()
                                .collect(),
                        );
                    }
                }
                self.timing.mcp_inventory_validation_ms += validation.elapsed().as_millis() as u64;
                cursor = inventory.get("nextCursor").cloned().unwrap_or(Value::Null);
                if cursor.is_null() {
                    break;
                }
                if page == 15 {
                    return Err("Native MCP inventory exceeded pagination bound".into());
                }
            }
            if !seen {
                return Err("Managed session MCP is absent from runtime".into());
            }
            if !starting && !optional_starting {
                self.record_context_mode_runtime();
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return if session_starting {
                    Err("Managed session MCP did not become ready".into())
                } else if optional_starting {
                    Err("Optional MCP runtime did not settle before dispatch".into())
                } else {
                    Ok(())
                };
            }
            let started = Instant::now();
            tokio::time::sleep(Duration::from_millis(50)).await;
            self.timing.mcp_retry_wait_ms += started.elapsed().as_millis() as u64;
        }
    }

    fn record_context_mode_runtime(&mut self) {
        use crate::external_tools::context_mode::lifecycle;
        if !self.context_catalog_eligible || isolated() || self.timing.process_reused {
            return;
        }
        let Some(mode) = &self.context_mode else { return };
        let Some(generation) = &mode.runtime_generation else { return };
        let mut observed = self.mcp_catalog.iter().filter(|entry| entry["name"] == "context-mode");
        let Some(entry) = observed.next() else { return };
        if observed.next().is_some()
            || generation != &lifecycle::fingerprint("codex", &mode.home)
            || !lifecycle::enabled("codex")
        {
            return;
        }
        let verified = entry["status"] == "connected"
            && self.admitted_mcp.get("context-mode").is_some_and(|tools| {
                ["ctx_execute", "ctx_search", "ctx_index"].iter().all(|tool| tools.contains(*tool))
            });
        // Codex reports tool status and names here. It exposes no MCP server version.
        self.context_observation = Some(mode.runtime.record("codex", &mode.project, generation, None, verified));
    }
}
impl Native {
    pub(crate) fn verify_role(&self) -> Result<(), String> {
        self.role.as_ref().map(|r| r.verify()).unwrap_or(Ok(()))?;
        self.codebase.as_ref().map(|b| b.verify()).unwrap_or(Ok(()))
    }
    pub(crate) fn coordination_mcp_permitted(
        &self,
        p: &Value,
        bridge: &crate::session_mcp::Bridge,
    ) -> bool {
        let Some(tool) = crate::codex_protocol::native_tool_name(p) else {
            return false;
        };
        self.connected
            && self.session_mcp.is_some()
            && p["serverName"] == "deck-session"
            && self
                .admitted_mcp
                .get("deck-session")
                .is_some_and(|tools| tools.contains(tool))
            && bridge.coordination_permitted(tool, &p["_meta"]["tool_params"])
    }
    pub(crate) fn readonly_mcp_permitted(&self, p: &Value) -> bool {
        let Some(name) = p["serverName"].as_str() else {
            return false;
        };
        let Some(tool) = crate::codex_protocol::native_tool_name(p) else {
            return false;
        };
        if !self.read_only_role
            || !self
                .admitted_mcp
                .get(name)
                .is_some_and(|tools| tools.contains(tool))
        {
            return false;
        }
        if name == "deck-session" {
            ["deck_session_history", "deck_approve", "deck_task_result"].contains(&tool)
        } else if name == "codebase-memory" || name.ends_with("-codebase-memory") {
            [
                "search_graph",
                "trace_path",
                "get_code_snippet",
                "check_index_coverage",
                "query_graph",
                "get_architecture",
                "search_code",
                "index_status",
                "list_projects",
            ]
            .contains(&tool)
        } else if name == "context7" || name.ends_with("-context7") {
            ["resolve-library-id", "query-docs"].contains(&tool)
        } else if name == "web-search" || name.ends_with("-web-search") {
            ["search", "extract"].contains(&tool)
        } else {
            false
        }
    }
}

fn suppressed_session_server(name: &str) -> bool {
    name == "deck" || name.ends_with("-deck")
}

impl Native {
    fn retained_full_lead(&self) -> bool {
        self.shared.is_some()
            && self.transport.is_some()
            && !self.session_member
            && !self.read_only_role
            && self.codebase.is_none()
    }

    /// Scoped readiness for a retained thread whose load parameters are
    /// unchanged: the previous full inventory stays admitted and only the
    /// Deck-owned session MCP is re-observed. `false` requires full discovery.
    pub(super) async fn verify_retained_session_mcp(
        &mut self,
        thread: &str,
    ) -> Result<bool, String> {
        if self.mcp_catalog.is_empty() || !self.admitted_mcp.contains_key("deck-session") {
            return Ok(false);
        }
        let started = Instant::now();
        let entry = self.named_mcp_status(thread, "deck-session").await?;
        self.timing.mcp_status_requests += 1;
        self.timing.mcp_session_status_ms += started.elapsed().as_millis() as u64;
        let Some(entry) = entry else { return Ok(false) };
        let Some(tools) = entry["tools"]
            .as_object()
            .filter(|_| entry["runtimeStatus"] == "connected" && entry["toolsError"].is_null())
        else {
            return Ok(false);
        };
        let inventory = crate::session_mcp::tools(self.session_member);
        let required: Vec<&str> = inventory
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        if required.iter().any(|name| !tools.contains_key(*name))
            || self.session_member && tools.keys().any(|name| !required.contains(&name.as_str()))
        {
            return Ok(false);
        }
        self.admitted_mcp
            .insert("deck-session".into(), tools.keys().cloned().collect());
        Ok(true)
    }

    async fn named_mcp_status(
        &mut self,
        thread: &str,
        name: &str,
    ) -> Result<Option<Value>, String> {
        let response = self
            .request(
                "mcpServerStatus/list",
                json!({
                    "threadId":thread,"serverName":name,"detail":"toolsAndAuthOnly","limit":1
                }),
            )
            .await?;
        let mut entries = response["data"]
            .as_array()
            .ok_or("Native MCP status malformed")?
            .iter();
        let entry = entries.next();
        if !response["nextCursor"].is_null()
            || entries.next().is_some()
            || entry.is_some_and(|entry| entry["name"] != name)
        {
            return Err("Native returned an unscoped MCP status".into());
        }
        Ok(entry.cloned())
    }

    pub(crate) async fn verify_mcp_approval_source(
        &mut self,
        thread: &str,
        params: &Value,
    ) -> Result<bool, String> {
        let (Some(server), Some(tool)) = (
            params["serverName"].as_str(),
            crate::codex_protocol::native_tool_name(params),
        ) else {
            return Ok(false);
        };
        if suppressed_session_server(server)
            || !self
                .admitted_mcp
                .get(server)
                .is_some_and(|tools| tools.contains(tool))
        {
            return Ok(false);
        }
        // Deck owns this immutable catalog and authenticates each invocation
        // against its live binding. Other catalogs belong to the native runtime.
        if server == "deck-session" {
            return Ok(true);
        }
        let entry = self.named_mcp_status(thread, server).await?;
        if !entry
            .as_ref()
            .is_some_and(|entry| connected_mcp_tool(entry, tool))
        {
            return Ok(false);
        }
        // The thread-scoped named lookup can retain a tool after tools/list_changed.
        // Corroborate that connection with discovery under the effective thread config.
        let mut cursor = Value::Null;
        let mut found = false;
        for _ in 0..16 {
            let page = self
                .request(
                    "mcpServerStatus/list",
                    json!({
                        "threadId":thread,"detail":"toolsAndAuthOnly","cursor":cursor,"limit":100
                    }),
                )
                .await?;
            let entries = page["data"]
                .as_array()
                .ok_or("Native MCP approval inventory malformed")?;
            for entry in entries.iter().filter(|entry| entry["name"] == server) {
                if found || !connected_mcp_tool(entry, tool) {
                    return Ok(false);
                }
                found = true;
            }
            cursor = page["nextCursor"].clone();
            if cursor.is_null() {
                return Ok(found);
            }
        }
        Err("Native MCP approval inventory exceeded pagination bound".into())
    }

    pub(crate) async fn check_mcp_response(
        &mut self,
        app: &crate::server::App,
        root: &str,
        decision: &Decision,
    ) -> Result<bool, String> {
        let Some(native) = decision
            .native
            .as_ref()
            .filter(|n| n.method == "mcpServer/elicitation/request")
        else {
            return Ok(true);
        };
        let refreshed;
        let decision = if decision.state == DecisionState::Pending {
            // Reconsider existing consent before looking up the live catalog.
            // A reply recorded during the check is handled by the next poll.
            app.store
                .lock()
                .map_err(|_| "State lock failed")?
                .reconsider_permission(root, &decision.id)?;
            refreshed = app.receipt(root)?;
            let Some(current) = refreshed.decisions.iter().find(|d| d.id == decision.id) else {
                return Ok(false);
            };
            current
        } else {
            decision
        };
        if decision.state != DecisionState::Responded {
            return Ok(false);
        }
        if decision
            .resolution
            .as_ref()
            .is_some_and(|r| r.response != DecisionResponse::Deny)
        {
            let params = serde_json::from_str(&native.parameters).map_err(|_| "Corrupt action")?;
            if !self
                .verify_mcp_approval_source(&decision.thread, &params)
                .await?
            {
                return Err("Native MCP approval source changed before response release".into());
            }
            self.verify_role()?;
        }
        Ok(true)
    }
}

fn connected_mcp_tool(entry: &Value, tool: &str) -> bool {
    entry["runtimeStatus"] == "connected"
        && entry["toolsError"].is_null()
        && entry["tools"]
            .as_object()
            .is_some_and(|tools| tools.contains_key(tool))
}
