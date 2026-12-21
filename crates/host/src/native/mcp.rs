use super::Native;
use deck2_shared::{Decision, DecisionResponse, DecisionState};
use serde_json::{Value, json};
use std::path::Path;
// A launch restriction is an upper bound, never evidence that a tool is live.
// Both the user's config and Deck's overrides can narrow access.
fn permits(spec: &Value, tool: &str) -> bool {
    spec["enabled"] != false
        && (spec["enabled_tools"].is_null() || spec["enabled_tools"].as_array()
            .is_some_and(|names| names.iter().any(|name| name == tool)))
        && (spec["disabled_tools"].is_null() || spec["disabled_tools"].as_array()
            .is_some_and(|names| names.iter().all(|name| name != tool)))
}

#[test]
fn mcp_startup_required_registration_keeps_tool_limits_on_override_collision() {
    // Neither a required registration nor an override may undo a tool restriction.
    let required = json!({"command":"node","required":true,"disabled_tools":["write"]});
    let optional = json!({"command":"node","required":false,"enabled_tools":["read","write"]});
    for (base, overrides) in [(&required, &optional), (&optional, &required)] {
        let allowed = |name| permits(base, name) && permits(overrides, name);
        assert!(allowed("read"));
        assert!(!allowed("write"));
        assert!(!allowed("other"));
    }
}

impl Native {
    pub(super) fn prepare_overrides(
        &mut self,
        project: &str,
        config: &Value,
    ) -> Result<(serde_json::Map<String, Value>, usize), String> {
        let configured_servers = &config["mcp_servers"];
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
        if self.context_mode.as_ref().is_some_and(|mode| !mode.allowed) {
            for (name, spec) in servers {
                if crate::external_tools::context_mode::context_server(name, spec) {
                    disabled.insert(name.clone(), json!({"enabled":false}));
                }
            }
        }
        // Configure permissions locally. Querying the native status endpoint here
        // can launch every server and make ordinary messages wait for discovery.
        self.admitted_mcp.clear();
        self.denied_mcp.clear();
        for (name, spec) in servers.iter().chain(&disabled) {
            if spec["enabled"] == false {
                self.denied_mcp.insert(name.clone());
            }
        }
        if self.context_mode.as_ref().is_some_and(|mode| !mode.allowed) {
            self.denied_mcp.insert("context-mode".into());
        }
        if self.connected && self.session_mcp.is_some() {
            let tools = crate::session_mcp::tools(self.session_member);
            self.admitted_mcp.insert("deck-session".into(), tools.as_array().unwrap().iter()
                .map(|tool| tool["name"].as_str().unwrap().to_owned()).collect());
        }
        if self.connected && self.read_only_role {
            for (name, spec) in &disabled {
                if name == "deck-session" || self.denied_mcp.contains(name) { continue; }
                if let Some(tools) = spec["enabled_tools"].as_array() {
                    let allowed = tools.iter().filter_map(Value::as_str)
                        .filter(|tool| permits(&configured_servers[name], tool) && permits(spec, tool))
                        .map(str::to_owned).collect();
                    self.admitted_mcp.insert(name.clone(), allowed);
                }
            }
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
            ["deck_session_history", "deck_approve", "deck_task_result", "deck_project_inspect", "deck_git_inspect", "deck_skill_search", "deck_skill_load"].contains(&tool)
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
        if !self.connected || suppressed_session_server(server) || self.denied_mcp.contains(server) {
            return Ok(false);
        }
        // The authenticated session bridge owns this exact role-specific catalog.
        if server == "deck-session" {
            return Ok(self.session_mcp.is_some()
                && self.admitted_mcp.get(server).is_some_and(|tools| tools.contains(tool)));
        }
        if self.read_only_role && !self.readonly_mcp_permitted(params) {
            return Ok(false);
        }
        // Personal and plugin tools have no startup grant. Check the requesting
        // tool at the operation boundary, including when releasing a response.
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
