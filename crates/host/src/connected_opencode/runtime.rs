//! Bounded OpenCode 2.x ACP stdio process owner. The caller retains the MCP
//! bridge and storage reservation until this process group is drained;
//! transport failures never retry an input.
use super::*;
use std::{
    collections::BTreeSet,
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

pub const HELPER_LIMITS: &str = "Deck-managed CBM freshness and RTK automatic rewriting are not qualified on this OpenCode route. Use exact native source tools and ordinary commands. Personal native integrations remain under their native policy; do not claim managed helper availability.";
pub(super) const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
pub(super) const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const CANCEL_GRACE: Duration = Duration::from_millis(500);

pub(super) struct McpServers {
    /// Required attempt-scoped Deck HTTP bridge passed in ACP `session/new` / `session/resume`.
    pub servers: Vec<Value>,
    /// Optional stdio servers injected via `OPENCODE_CONFIG_CONTENT` `mcp.servers`.
    pub config_servers: serde_json::Map<String, Value>,
    pub external_permissions: BTreeSet<String>,
    pub restricted_prefixes: Vec<String>,
}

impl McpServers {
    pub(super) fn new(
        bridge: &Value,
        external: &Value,
        tool_runtime: Option<&Path>,
    ) -> Result<Self, String> {
        let auth = bridge["http_headers"]["Authorization"]
            .as_str()
            .filter(|v| v.starts_with("Bearer "))
            .ok_or("OpenCode MCP credential missing")?;
        let url = bridge["url"]
            .as_str()
            .filter(|v| v.starts_with("http://127.0.0.1:"))
            .ok_or("OpenCode MCP endpoint invalid")?;
        let servers = vec![json!({
            "type": "http",
            "name": "deck",
            "url": url,
            "headers": [{"name": "Authorization", "value": auth}],
        })];
        let mut config_servers = serde_json::Map::new();
        let mut external_permissions = BTreeSet::new();
        let mut restricted_prefixes = Vec::new();
        for (label, spec) in external.as_object().into_iter().flatten() {
            if spec["enabled"] != true {
                continue;
            }
            if label == "deck" {
                return Err("OpenCode MCP server name collision".into());
            }
            if let Some(tool_runtime) = tool_runtime {
                let exe = spec["command"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("OpenCode optional MCP command missing")?;
                let mut command = vec![json!(exe)];
                for arg in spec["args"].as_array().into_iter().flatten() {
                    if !arg.is_string() {
                        return Err("OpenCode optional MCP argument invalid".into());
                    }
                    command.push(arg.clone());
                }
                let mut environment = spec["env"].as_object().cloned().unwrap_or_default();
                if label == "deck-codebase-memory" {
                    environment.insert("CBM_RUNTIME_DIR".into(), json!(tool_runtime));
                }
                config_servers.insert(
                    label.clone(),
                    json!({
                        "type": "local",
                        "command": command,
                        "environment": environment,
                        "enabled": true,
                    }),
                );
            }
            if let Some(tools) = spec["enabled_tools"].as_array() {
                restricted_prefixes.push(format!("{label}_"));
                external_permissions.extend(
                    tools
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|tool| format!("{label}_{tool}")),
                );
            }
        }
        Ok(Self {
            servers,
            config_servers,
            external_permissions,
            restricted_prefixes,
        })
    }

    pub(super) fn blocks_external(&self, tool_name: &str) -> bool {
        self.restricted_prefixes
            .iter()
            .any(|prefix| tool_name.starts_with(prefix))
            && !self.external_permissions.contains(tool_name)
    }
}

/// Insert optional local stdio MCP servers into `config["mcp"]["servers"]`,
/// refusing collisions with existing user or legacy entries.
pub(super) fn insert_config_mcp_servers(
    config: &mut Value,
    servers: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    if servers.is_empty() {
        return Ok(());
    }
    let mcp = config
        .as_object_mut()
        .ok_or("Invalid OpenCode configuration")?
        .entry("mcp")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("Invalid OpenCode MCP configuration")?;
    for name in servers.keys() {
        if name == "deck" || mcp.contains_key(name) {
            return Err(format!(
                "OpenCode MCP server '{name}' collides with existing configuration"
            ));
        }
    }
    let target = mcp
        .entry("servers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("Invalid OpenCode MCP servers configuration")?;
    for (name, spec) in servers {
        if target.contains_key(name) {
            return Err(format!(
                "OpenCode MCP server '{name}' collides with existing configuration"
            ));
        }
        target.insert(name.clone(), spec.clone());
    }
    Ok(())
}

pub struct Process {
    child: Child,
    pid: u32,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    partial: Vec<u8>,
    next_id: u64,
    drained: bool,
    pub permissions: Vec<Value>,
    pub version: semver::Version,
    pub capabilities: Value,
    reservation: Option<std::fs::File>,
    tool_runtime: Option<tempfile::TempDir>,
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.drained {
            // If settlement is uncertain, keep the rendezvous with the storage
            // reservation instead of deleting files a descendant may still use.
            if let Some(dir) = self.tool_runtime.take() {
                let _ = dir.keep();
            }
            unsafe {
                libc::kill(-(self.pid as i32), libc::SIGKILL);
            }
        }
    }
}

fn fail(error: Failure) -> String {
    match error {
        Failure::Authentication => {
            "OpenCode authentication is required on the Deck host; refresh readiness after signing in."
        }
        Failure::MissingSession => "native-session-not-found",
        Failure::Timeout => "OpenCode ACP request timed out; effect may be uncertain",
        Failure::Protocol | Failure::InvalidBody | Failure::BodyLimit => {
            "OpenCode returned an incompatible ACP message"
        }
        Failure::Rejected => "OpenCode rejected the ACP request",
        _ => "OpenCode ACP transport failed; dispatch acknowledgment/effect may be uncertain",
    }
    .into()
}

fn session_id_from_open_result(resume: Option<&str>, result: &Value) -> Result<String, Failure> {
    let id = match (resume, result.get("sessionId")) {
        (Some(saved), None) => {
            if !result["configOptions"].is_array() {
                return Err(Failure::Protocol);
            }
            saved
        }
        (Some(saved), Some(raw)) => raw
            .as_str()
            .filter(|id| valid_opencode_id(id, 256) && *id == saved)
            .ok_or(Failure::Protocol)?,
        (None, Some(raw)) => raw
            .as_str()
            .filter(|id| valid_opencode_id(id, 256))
            .ok_or(Failure::Protocol)?,
        (None, None) => return Err(Failure::Protocol),
    };
    Ok(id.to_owned())
}

fn unique_config_option<'a>(options: &'a [Value], id: &str) -> Result<&'a Value, String> {
    let mut matches = options.iter().filter(|opt| opt["id"] == id);
    match (matches.next(), matches.next()) {
        (Some(opt), None) => Ok(opt),
        (None, _) => Err(format!("OpenCode did not return configOption '{id}'")),
        (Some(_), Some(_)) => Err(format!("OpenCode returned duplicate configOption '{id}'")),
    }
}

fn confirm_config_value(options: &[Value], id: &str, expected: &str) -> Result<(), String> {
    let opt = unique_config_option(options, id)?;
    if opt["currentValue"].as_str() != Some(expected) {
        return Err(format!(
            "OpenCode did not confirm the requested {id} via configOptions"
        ));
    }
    Ok(())
}

fn unique_effort_config_id(options: &[Value]) -> Result<String, String> {
    let mut matches = options.iter().filter_map(|opt| {
        opt["id"]
            .as_str()
            .filter(|id| matches!(*id, "effort" | "thought_level"))
    });
    match (matches.next(), matches.next()) {
        (Some(id), None) => Ok(id.to_owned()),
        (None, _) => Err("OpenCode does not advertise reasoning effort for this model".into()),
        (Some(_), Some(_)) => {
            Err("OpenCode returned duplicate reasoning effort configOptions".into())
        }
    }
}

impl Process {
    #[cfg(test)]
    pub async fn start(
        binary: &Path,
        project: &str,
        config: Value,
        trusted: bool,
        context: &source::context_mode::Launch,
        storage: &str,
        tool_runtime: tempfile::TempDir,
        track: impl FnOnce(u32) -> Result<(), String>,
    ) -> Result<Self, String> {
        let version = source::probe_v2_version(binary).await?;
        Self::start_with_version(
            binary,
            version,
            project,
            config,
            trusted,
            context,
            storage,
            tool_runtime,
            track,
        )
        .await
    }

    pub(super) async fn start_with_version(
        binary: &Path,
        version: semver::Version,
        project: &str,
        config: Value,
        trusted: bool,
        context: &source::context_mode::Launch,
        storage: &str,
        tool_runtime: tempfile::TempDir,
        track: impl FnOnce(u32) -> Result<(), String>,
    ) -> Result<Self, String> {
        if version.major != SUPPORTED_MAJOR {
            return Err(format!("Detected unsupported OpenCode {version}. {UPGRADE_HINT}"));
        }
        let scope = std::env::temp_dir().join(format!("deck2-opencode-scopes-{}", unsafe {
            libc::geteuid()
        }));
        let reservation = crate::managed_tools::Directory::open_root(&scope)?
            .lock_mode(storage, false)
            .map_err(|_| "Another Deck attempt owns this OpenCode storage")?;
        let mut cmd = Command::new(binary);
        cmd.args(["acp"])
            .current_dir(project)
            .env("OPENCODE_CONFIG_CONTENT", config.to_string())
            .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if !trusted {
            cmd.env("OPENCODE_DISABLE_PROJECT_CONFIG", "true")
                .env("OPENCODE_DISABLE_EXTERNAL_SKILLS", "true");
        }
        source::isolate_legacy_profile(
            &mut cmd,
            tool_runtime.path(),
            Path::new(project),
            trusted,
            context.omit,
        )?;
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("DECK_SESSION_START_") {
                cmd.env_remove(k);
            }
        }
        crate::platform::child::own(cmd.as_std_mut(), libc::SIGKILL)
            .map_err(|_| "Cannot establish native ownership")?;
        let mut child =
            crate::platform::child::spawn_async(&mut cmd).map_err(|_| "Cannot start OpenCode")?;
        let pid = child.id().ok_or("Native process identity unavailable")?;
        let stdin = child.stdin.take().ok_or("Native stdin unavailable")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("Native stdout unavailable")?);
        let mut process = Self {
            child,
            pid,
            stdin,
            stdout,
            partial: Vec::new(),
            next_id: 0,
            drained: false,
            permissions: vec![],
            version,
            capabilities: Value::Null,
            reservation: Some(reservation),
            tool_runtime: Some(tool_runtime),
        };
        let prepared: Result<(), String> = async {
            track(pid)?;
            let capabilities = timeout(STARTUP_TIMEOUT, process.initialize())
                .await
                .map_err(|_| fail(Failure::Timeout))?
                .map_err(fail)?;
            if capabilities["agentCapabilities"]["mcpCapabilities"]["http"] != true {
                return Err("OpenCode ACP does not advertise HTTP MCP bridge support".into());
            }
            process.capabilities = capabilities;
            Ok(())
        }
        .await;
        if let Err(e) = prepared {
            process.stop().await?;
            return Err(e);
        }
        Ok(process)
    }

    pub async fn stop(&mut self) -> Result<(), String> {
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
        let result = async {
            timeout(Duration::from_secs(3), self.child.wait())
                .await
                .map_err(|_| "Native process drain timed out")?
                .map_err(|_| "Native wait failed")?;
            crate::native::reap_group(self.pid).await?;
            if unsafe { libc::kill(-(self.pid as i32), 0) } == 0 {
                return Err("Native descendants remain".into());
            }
            Ok(())
        }
        .await;
        if result.is_err() {
            // Retain the storage lock until host exit when cleanup is uncertain.
            if let Some(file) = self.reservation.take() {
                std::mem::forget(file);
            }
        } else {
            self.drained = true;
            self.reservation.take();
            if let Some(dir) = self.tool_runtime.take() {
                dir.close().map_err(|_| "Tool runtime cleanup failed")?;
            }
        }
        result
    }

    async fn send_json(&mut self, message: Value) -> Result<(), Failure> {
        let mut bytes = serde_json::to_vec(&message).map_err(|_| Failure::Protocol)?;
        let limit = if message["method"] == "session/prompt" {
            MAX_PROMPT_FRAME
        } else {
            MAX_FRAME
        };
        if bytes.len() >= limit {
            return Err(Failure::BodyLimit);
        }
        bytes.push(b'\n');
        let budget = Duration::from_secs(2 + (bytes.len() / MAX_FRAME) as u64);
        timeout(budget, self.stdin.write_all(&bytes))
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|_| Failure::Transport)
    }

    pub(super) async fn read_frame(&mut self) -> Result<Value, Failure> {
        // Retain partial frames when a select branch interrupts this future.
        loop {
            let bytes = self
                .stdout
                .fill_buf()
                .await
                .map_err(|_| Failure::Transport)?;
            if bytes.is_empty() {
                return Err(Failure::Transport);
            }
            let end = bytes.iter().position(|byte| *byte == b'\n');
            let count = end.map_or(bytes.len(), |end| end + 1);
            if self.partial.len() + count > MAX_FRAME {
                return Err(Failure::BodyLimit);
            }
            self.partial.extend_from_slice(&bytes[..count]);
            self.stdout.consume(count);
            if end.is_some() {
                let parsed: Value =
                    serde_json::from_slice(&self.partial).map_err(|_| Failure::Protocol)?;
                self.partial.clear();
                return if parsed["jsonrpc"] == "2.0" {
                    Ok(parsed)
                } else {
                    Err(Failure::Protocol)
                };
            }
        }
    }

    pub(super) async fn send_request(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<u64, Failure> {
        self.next_id += 1;
        let id = self.next_id;
        self.send_json(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }

    pub(super) async fn reply_raw(&mut self, id: Value, result: Value) -> Result<(), Failure> {
        self.send_json(json!({"jsonrpc":"2.0","id":id,"result":result}))
            .await
    }

    pub(super) async fn reject_raw(
        &mut self,
        id: Value,
        code: i64,
        message: &str,
    ) -> Result<(), Failure> {
        self.send_json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
            .await
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let id = self.send_request(method, params).await?;
        loop {
            let message = self.read_frame().await?;
            if let Some(method) = message["method"].as_str() {
                if let Some(req_id) = message.get("id") {
                    if method == ACP_PERMISSION_METHOD {
                        self.reply_raw(req_id.clone(), json!({"outcome":{"outcome":"cancelled"}}))
                            .await?;
                    } else {
                        self.reject_raw(req_id.clone(), -32601, "Method not supported")
                            .await?;
                    }
                }
            } else {
                return acp_response(&message, id);
            }
        }
    }

    async fn initialize(&mut self) -> Result<Value, Failure> {
        let result = self
            .call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": {"readTextFile": false, "writeTextFile": false},
                        "terminal": false
                    }
                }),
            )
            .await?;
        if result["protocolVersion"] != 1 {
            return Err(Failure::Protocol);
        }
        Ok(result)
    }

    pub(super) async fn open_session(
        &mut self,
        resume: Option<&str>,
        project: &str,
        mcp_servers: &[Value],
    ) -> Result<String, Failure> {
        let mut params = json!({"cwd": project, "mcpServers": mcp_servers});
        let result = if let Some(saved) = resume {
            if !valid_opencode_id(saved, 256) {
                return Err(Failure::Protocol);
            }
            params["sessionId"] = json!(saved);
            timeout(STARTUP_TIMEOUT, self.call("session/resume", params))
                .await
                .map_err(|_| Failure::Timeout)??
        } else {
            timeout(STARTUP_TIMEOUT, self.call("session/new", params))
                .await
                .map_err(|_| Failure::Timeout)??
        };
        session_id_from_open_result(resume, &result)
    }

    async fn set_config_option(
        &mut self,
        session_id: &str,
        config_id: &str,
        value: &str,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        let result = timeout(
            STARTUP_TIMEOUT,
            self.call(
                "session/set_config_option",
                json!({
                    "sessionId": session_id,
                    "configId": config_id,
                    "value": value,
                }),
            ),
        )
        .await
        .map_err(|_| fail(Failure::Timeout))?
        .map_err(|_| format!("OpenCode rejected the requested {label}"))?;
        if let Some(returned) = result.get("sessionId")
            && returned.as_str() != Some(session_id)
        {
            return Err(fail(Failure::Protocol));
        }
        result["configOptions"]
            .as_array()
            .cloned()
            .ok_or_else(|| {
                format!("OpenCode did not return configOptions for {label} confirmation")
            })
    }

    /// Select the exact agent mode and confirm mode, model (and effort when
    /// requested) via ACP `session/set_config_option` and `configOptions`
    /// before sending input. Fails closed on missing, mismatched, or duplicate
    /// options and never substitutes silently.
    pub(super) async fn configure_session(
        &mut self,
        session_id: &str,
        mode: &str,
        selection: &Selection,
    ) -> Result<(), String> {
        if !valid_opencode_id(mode, 256) {
            return Err("OpenCode agent mode is invalid".into());
        }
        let mode_options = self
            .set_config_option(session_id, "mode", mode, "agent mode")
            .await?;
        confirm_config_value(&mode_options, "mode", mode)?;

        let model_id = format!("{}/{}", selection.provider, selection.model);
        let mut final_options = self
            .set_config_option(session_id, "model", &model_id, "model selection")
            .await?;
        confirm_config_value(&final_options, "mode", mode)?;
        confirm_config_value(&final_options, "model", &model_id)?;

        if let Some(effort) = selection.variant.as_deref() {
            let config_id = unique_effort_config_id(&final_options)?;
            final_options = self
                .set_config_option(session_id, &config_id, effort, "reasoning effort")
                .await?;
            confirm_config_value(&final_options, "mode", mode)?;
            confirm_config_value(&final_options, "model", &model_id)?;
            if unique_effort_config_id(&final_options)? != config_id {
                return Err("OpenCode changed reasoning effort configOption unexpectedly".into());
            }
            confirm_config_value(&final_options, &config_id, effort)?;
        }
        Ok(())
    }

    pub(super) fn pid(&self) -> u32 {
        self.pid
    }

    pub(super) fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub(super) fn supports_session_close(&self) -> bool {
        matches!(
            self.capabilities
                .pointer("/agentCapabilities/sessionCapabilities/close"),
            Some(Value::Object(_)) | Some(Value::Bool(true))
        )
    }

    pub(super) async fn close_session(&mut self, session_id: &str) -> Result<(), Failure> {
        // Unlike setup, close must be quiescent. A late tool notification
        // or request means we cannot safely hand the process to another turn.
        timeout(CLOSE_TIMEOUT, async {
            let id = self.send_request("session/close", json!({"sessionId": session_id})).await?;
            let reply = acp_response(&self.read_frame().await?, id)?;
            if reply != json!({}) {
                return Err(Failure::Protocol);
            }
            Ok(())
        })
        .await
        .map_err(|_| Failure::Timeout)?
    }

    pub(super) fn supports_steering(&self) -> bool {
        steering_supported(&self.capabilities)
    }

    pub(super) async fn send_cancel(&mut self, session_id: &str) -> Result<(), Failure> {
        self.send_json(json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": {"sessionId": session_id}
        }))
        .await
    }

    pub(super) async fn cancel_and_drain(&mut self, session_id: &str, request_id: u64) {
        let _ = timeout(CANCEL_GRACE, async {
            self.send_cancel(session_id).await?;
            loop {
                let message = self.read_frame().await?;
                if let Some(method) = message["method"].as_str() {
                    if let Some(id) = message.get("id") {
                        if method == ACP_PERMISSION_METHOD {
                            self.reply_raw(id.clone(), json!({"outcome":{"outcome":"cancelled"}}))
                                .await?;
                        } else {
                            self.reject_raw(id.clone(), -32601, "Method not supported")
                                .await?;
                        }
                    }
                } else if message["id"] == request_id {
                    return Ok::<(), Failure>(());
                }
            }
        })
        .await;
    }
}

// OpenCode 2.4.4 names the inner MCP permission <server>_<tool>.
const LEAD_TOOLS: &[&str] = &[
    "deck_deck_delegate",
    "deck_deck_session_history",
    "deck_deck_task_list",
    "deck_deck_task_result",
    "deck_deck_task_integrate",
    "deck_deck_task_guide",
    "deck_deck_task_cancel",
    "deck_deck_task_wait",
    "deck_deck_share_image",
    "deck_deck_approve",
    "deck_deck_skill_search",
    "deck_deck_skill_load",
];

const MEMBER_READS: [&str; 10] = [
    "read",
    "glob",
    "grep",
    "list",
    "deck_deck_session_history",
    "deck_deck_task_result",
    "deck_deck_project_inspect",
    "deck_deck_git_inspect",
    "deck_deck_skill_search",
    "deck_deck_skill_load",
];

// Extract native permission rules from launch config for host-side enforcement.
pub(super) fn permission_rules_from_config(config: &Value, agent: &str) -> Vec<Value> {
    let mut rules = Vec::new();
    for map in [
        config["permission"].as_object(),
        config["agent"][agent]["permission"].as_object(),
    ]
    .into_iter()
    .flatten()
    {
        for (permission, entry) in map {
            match entry {
                Value::String(action) if matches!(action.as_str(), "allow" | "deny" | "ask") => {
                    rules.push(json!({"permission": permission, "pattern": "*", "action": action}));
                }
                Value::Object(patterns) => {
                    for (pattern, action) in patterns {
                        if let Some(action) = action
                            .as_str()
                            .filter(|a| matches!(*a, "allow" | "deny" | "ask"))
                        {
                            rules.push(json!({"permission": permission, "pattern": pattern, "action": action}));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    rules
}

// Compose the policy only after OpenCode configuration has been loaded.
// The same policy is applied on both session creation and native resume.
pub(super) fn session_permissions(
    rules: &[Value],
    agent: &str,
    trusted: bool,
    yolo: bool,
) -> Vec<Value> {
    let readonly = matches!(agent, "investigate" | "quality");
    let mut permissions =
        vec![json!({"permission":"*","pattern":"*","action":if yolo{"allow"}else{"ask"}})];
    permissions.extend(rules.iter().map(|r| {
        let mut r = r.clone();
        if !yolo && r["action"] == "allow" {
            r["action"] = json!("ask");
        }
        r
    }));
    if readonly || (trusted && yolo && agent != "lead") {
        // Preserve native rule order. Even wildcard Bash allows must reach
        // Deck so protected Git operations can get a fresh decision.
        let native = std::mem::take(&mut permissions);
        let tools: &[&str] = if readonly {
            permissions.push(json!({"permission":"*","pattern":"*","action":"deny"}));
            &["external_directory", "read", "glob", "grep", "list", "bash"]
        } else {
            permissions.extend_from_slice(&native);
            &["bash"]
        };
        for &tool in tools {
            if tool == "bash" && !trusted {
                continue;
            }
            for rule in &native {
                if super::execution::glob(rule["permission"].as_str().unwrap_or(""), tool) {
                    let mut selected = rule.clone();
                    selected["permission"] = json!(tool);
                    if matches!(tool, "bash" | "external_directory") && selected["action"] == "allow" {
                        selected["action"] = json!("ask");
                    }
                    permissions.push(selected);
                }
            }
        }
    }
    if trusted {
        let keys = if agent == "lead" { LEAD_TOOLS } else { &MEMBER_READS };
        for &key in keys {
            // Never append a general allow over a narrower native deny or ask.
            // Restrict the entire tool if the provider scopes a denial by input.
            let mut action = "allow";
            for rule in rules {
                if !super::execution::glob(rule["permission"].as_str().unwrap_or(""), key) {
                    continue;
                }
                if rule["action"] == "deny" {
                    action = "deny";
                    break;
                }
                if rule["action"] == "ask" {
                    action = "ask";
                }
            }
            permissions.push(json!({"permission":key,"pattern":"*","action":action}));
        }
    }
    // ACP drops the remote server's codemode setting. Even in yolo mode
    // only the host can distinguish a Deck call from arbitrary script.
    let deny_execute = readonly && !trusted || rules.iter().any(|rule| {
        rule["action"] == "deny"
            && super::execution::glob(rule["permission"].as_str().unwrap_or(""), "execute")
    });
    permissions.push(json!({"permission":"execute","pattern":"*","action":if deny_execute {"deny"} else {"ask"}}));
    permissions.push(json!({"permission":"task","pattern":"*","action":"deny"}));
    permissions
}

// OpenCode 2.x accepts an ordered permissions array. Never round-trip it
// through a JSON object: a later wildcard can override a specific action.
pub(super) fn native_permission_config(rules: &[Value]) -> Value {
    Value::Array(rules.iter().map(|rule| {
        let action = match rule["permission"].as_str().unwrap_or_default() {
            "bash" => "shell",
            "task" => "subagent",
            action => action,
        };
        json!({"action":action,"resource":rule["pattern"],"effect":rule["action"]})
    }).collect())
}

fn configuration_rules(sources: &Value, member: &str) -> Result<Vec<Value>, String> {
    const INVALID: &str = "Cannot verify OpenCode native permission sources";
    let mut global = Vec::new();
    let mut selected = Vec::new();
    for source in sources.as_array().ok_or(INVALID)? {
        let info = match source["type"].as_str() {
            Some("directory") if source.get("info").is_none() => continue,
            Some("directory" | "document") => source.get("info").filter(|v| v.is_object()).ok_or(INVALID)?,
            _ => return Err(INVALID.into()),
        };
        if info.get("agents").is_some_and(|v| !v.is_object())
            || info["agents"].get(member).is_some_and(|v| !v.is_object()) {
            return Err(INVALID.into());
        }
        for (section, limits) in [(info, &mut global), (&info["agents"][member], &mut selected)] {
            let Some(entries) = section.get("permissions") else { continue };
            for entry in entries.as_array().ok_or(INVALID)? {
                let permission = match entry["action"].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)? {
                    "shell" => "bash",
                    "subagent" => "task",
                    key => key,
                };
                let pattern = entry["resource"].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)?;
                match entry["effect"].as_str() {
                    Some("allow" | "deny" | "ask") => limits.push(json!({
                        "permission":permission,"pattern":pattern,"action":entry["effect"]
                    })),
                    _ => return Err(INVALID.into()),
                }
            }
        }
    }
    global.extend(selected);
    Ok(global)
}

fn configuration_mcp_names(sources: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for source in sources.as_array().into_iter().flatten() {
        let Some(mcp) = source.pointer("/info/mcp").and_then(Value::as_object) else {
            continue;
        };
        for (name, value) in mcp {
            if name == "servers"
                && let Some(servers) = value.as_object()
            {
                names.extend(servers.keys().cloned());
            } else {
                names.insert(name.clone());
            }
        }
    }
    names
}

/// Reject injected optional MCP names and the reserved `deck` bridge name when
/// already defined in normalized file-backed sources. Unrelated servers and
/// disabled optional tools do not block launch.
pub(super) fn check_config_mcp_collisions(
    existing: &BTreeSet<String>,
    servers: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    // The CLI replaces punctuation with '_' before joining server and tool.
    // A server called deck.deck exposing task_list would share our allow rule.
    for name in existing.iter().chain(servers.keys()) {
        let namespace = name.replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "_");
        let prefix = format!("{namespace}_");
        if LEAD_TOOLS.iter().chain(&MEMBER_READS).any(|key| key.starts_with(&prefix)) {
            return Err("OpenCode MCP server 'deck' collides with existing configuration".into());
        }
    }
    for name in servers.keys() {
        if existing.contains(name) {
            return Err(format!(
                "OpenCode MCP server '{name}' collides with existing configuration"
            ));
        }
    }
    Ok(())
}

static CONFIG_PROBES: std::sync::LazyLock<source::SharedProbes<Value>> =
    std::sync::LazyLock::new(source::SharedProbes::new);

// Ask the installed CLI for its normalized documents, including the native
// global, project, explicit and environment sources. Never log their contents.
// Coalesce identical concurrent inspections without caching across turns so
// permissions are never served stale; filter per member role and extract
// existing MCP server names per caller after return.
pub(super) async fn native_policy_with_key(
    binary: &Path,
    key: &source::ProbeKey,
    member: &str,
) -> Result<(Vec<Value>, BTreeSet<String>), String> {
    let coalesce_key = key.config_coalesce_key();
    let binary = binary.to_path_buf();
    let project = key.project.clone();
    let trusted = key.trusted;
    let omit = key.omit;
    let expected_exe = key.executable.clone();
    let sources = CONFIG_PROBES
        .run_or_join(coalesce_key, Duration::ZERO, false, move || async move {
            let temp = tempfile::Builder::new()
                .prefix("d2oc-policy-")
                .tempdir_in("/tmp")
                .map_err(|_| "OpenCode policy runtime unavailable")?;
            let mut cmd = Command::new(&binary);
            cmd.args(["debug", "config", "--standalone"])
                .current_dir(&project)
                .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
                .env_remove("CODEX_REMOTE");
            if !trusted {
                cmd.env("OPENCODE_DISABLE_PROJECT_CONFIG", "true")
                    .env("OPENCODE_DISABLE_EXTERNAL_SKILLS", "true");
            }
            source::isolate_legacy_profile(&mut cmd, temp.path(), Path::new(&project), trusted, omit)?;
            let bytes = crate::native::opencode_probe(
                cmd,
                true,
                false,
                source::DISCOVERY_TIMEOUT,
            )
            .await
            .map_err(|e| {
                if e == crate::native::PROBE_TIMED_OUT {
                    source::timeout_message("permission inspection (debug config --standalone)")
                } else {
                    "OpenCode native policy inspection failed".into()
                }
            })?;
            let after_exe = crate::native::executable_identity(&binary)
                .map_err(|_| "OpenCode executable unavailable or not executable")?;
            if after_exe != expected_exe {
                return Err("OpenCode executable changed during policy inspection".into());
            }
            serde_json::from_slice::<Value>(&bytes)
                .map_err(|_| "Invalid OpenCode native policy".into())
        })
        .await?;
    let rules = configuration_rules(&sources, member)?;
    let mcp_names = configuration_mcp_names(&sources);
    Ok((rules, mcp_names))
}

#[cfg(test)]
pub(super) async fn native_rules(
    binary: &Path,
    project: &str,
    member: &str,
    trusted: bool,
    omit: bool,
) -> Result<Vec<Value>, String> {
    let key = source::ProbeKey::capture(binary, project, trusted, omit)?;
    native_policy_with_key(binary, &key, member)
        .await
        .map(|(rules, _)| rules)
}

fn role_permissions(config: &Value, member: &str, trusted: bool) -> Value {
    let readonly = matches!(member, "investigate" | "quality");
    let mut permissions = json!({"task":"deny"});
    if readonly {
        // The session allowlist above denies all other operations. Keep native
        // wildcards visible for attestation instead of replacing them here.
        permissions = json!({"task":"deny","edit":"deny"});
        if !trusted {
            permissions["*"] = json!("deny");
            let native_rules = permission_rules_from_config(config, member);
            for tool in ["read", "glob", "grep", "list"] {
                if !native_rules.iter().any(|rule| {
                    super::execution::glob(rule["permission"].as_str().unwrap_or(""), tool)
                        && rule["action"] == "deny"
                }) {
                    permissions[tool] = json!("ask");
                }
            }
        }
    }
    // OpenCode asks for location independently of the tool. Never install
    // a wildcard allow or replace an explicit native directory policy.
    if trusted
        && readonly
        && config["permission"] != "deny"
        && config["permission"]["*"] != "deny"
        && config["agent"][member]["permission"] != "deny"
        && config["agent"][member]["permission"]["*"] != "deny"
        && config["permission"].get("external_directory").is_none()
        && config["agent"][member]["permission"]
            .get("external_directory")
            .is_none()
    {
        permissions["external_directory"] = json!("ask");
    }
    permissions
}

// The object merge for Deck's per-tool rules must not replace a scalar
// native policy such as "deny". Retain it as a wildcard for attestation.
fn preserve_default(policy: &mut Value) {
    if policy.is_string() {
        *policy = json!({"*":policy});
    }
}

pub fn launch_config(
    role: &crate::session_roles::Role,
    member: &str,
    trusted: bool,
    yolo: bool,
    context: &source::context_mode::Launch,
) -> Result<Value, String> {
    let mut config = match std::env::var("OPENCODE_CONFIG_CONTENT") {
        Ok(s) => source::jsonc(&s)?,
        Err(_) => json!({}),
    };
    if !config.is_object() {
        return Err("Invalid OpenCode environment configuration".into());
    }
    source::remove_legacy_registrations(&mut config);
    if let Some(policy) = config.get_mut("permission") {
        preserve_default(policy);
    }
    if let Some(policy) = config
        .get_mut("agent")
        .and_then(|a| a.get_mut(member))
        .and_then(|a| a.get_mut("permission"))
    {
        preserve_default(policy);
    }
    let permissions = role_permissions(&config, member, trusted);
    let _ = yolo;
    if !role.hooks.is_empty() {
        let mut plugins = config["plugin"].as_array().cloned().unwrap_or_default();
        for (_, path) in &role.hooks {
            let url = reqwest::Url::from_file_path(path)
                .map_err(|_| "Native plugin path invalid")?
                .to_string();
            if !plugins.contains(&json!(url)) {
                plugins.push(json!(url));
            }
        }
        config["plugin"] = json!(plugins);
    }
    if context.omit {
        source::context_mode::remove_context_mode(&mut config);
    }
    if let Some(plugin) = &context.managed_plugin {
        let mut plugins = config["plugin"].as_array().cloned().unwrap_or_default();
        plugins.push(json!(plugin));
        config["plugin"] = json!(plugins);
    }
    let personality = if member == "lead" {
        crate::lead_personality::instructions()
    } else {
        String::new()
    };
    let instructions = format!(
        "{}\n\n{}{personality}\n\n{HELPER_LIMITS}\nFor Deck MCP in Code Mode, use one call per execute: return await tools.deck.deck_task_result({{\"taskId\":\"...\",\"attempt\":1}}); Use the actual tool and strict JSON arguments. Omit other statements.",
        role.instructions,
        crate::session_contract::POLICY
    );
    source::merge(
        &mut config,
        json!({"share":"disabled","autoupdate":false,"agent":{member:{"mode":"primary","prompt":instructions,"permission":permissions}},"permission":{"task":"deny"}}),
    );
    if !trusted {
        let home = std::env::var_os("HOME").ok_or("Native home unavailable")?;
        let paths = [
            Path::new(&home).join(".agents/skills"),
            Path::new(&home).join(".claude/skills"),
        ]
        .into_iter()
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
        source::merge(&mut config, json!({"skills":{"paths":paths}}));
    }
    Ok(config)
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    // Protects pre-spawn cleanup, complementing the composed failed-handshake
    // test. Oracle: an executable refusal leaves no owned tool rendezvous.
    #[tokio::test]
    async fn opencode_failed_start_before_spawn_releases_tool_runtime() {
        let fixture = tempfile::tempdir().unwrap();
        let runtime = tempfile::Builder::new()
            .prefix("d2oc-tool-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = runtime.path().to_owned();
        let result = Process::start(
            &fixture.path().join("missing"),
            fixture.path().to_str().unwrap(),
            json!({}),
            false,
            &source::context_mode::Launch::default(),
            "unused",
            runtime,
            |_| Ok(()),
        )
        .await;
        assert!(result.is_err());
        assert!(!path.exists(), "pre-spawn refusal leaked {}", path.display());
    }

    // Protects: internal start_with_version still enforces OpenCode 2.x major
    // version and releases tool_runtime if given an unsupported version.
    #[tokio::test]
    async fn opencode_start_with_version_rejects_non_v2_and_releases_tool_runtime() {
        let fixture = tempfile::tempdir().unwrap();
        let runtime = tempfile::Builder::new()
            .prefix("d2oc-tool-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = runtime.path().to_owned();
        let result = Process::start_with_version(
            &fixture.path().join("missing"),
            semver::Version::new(1, 19, 1),
            fixture.path().to_str().unwrap(),
            json!({}),
            false,
            &source::context_mode::Launch::default(),
            "unused",
            runtime,
            |_| Ok(()),
        )
        .await;
        let err = result.err().expect("non-v2 version must be rejected");
        assert!(err.contains("2.x"), "{err}");
        assert!(!path.exists(), "version refusal leaked {}", path.display());
    }
}

#[cfg(test)]
mod member_permissions {
    use super::*;

    // Protects: ordered native exceptions survive on both new and resumed
    // launches, but they cannot grant a read-only member direct shell access.
    #[test]
    fn opencode_native_exceptions_respect_order_and_role() {
        for (first, second, expected) in [
            (("*", "deny"), ("shell", "ask"), "ask"),
            (("*", "deny"), ("shell", "allow"), "ask"),
            (("shell", "allow"), ("*", "deny"), "deny"),
        ] {
            let docs = json!([{"type":"document","info":{"permissions":[
                {"action":first.0,"resource":"*","effect":first.1},
                {"action":second.0,"resource":"*","effect":second.1}
            ]}}]);
            let limits = configuration_rules(&docs, "quality").unwrap();
            let rules = session_permissions(&limits, "quality", true, true);
            let wire = native_permission_config(&rules);
            let action = |key: &str| wire.as_array().unwrap().iter().rev()
                .find(|r| r["action"] == "*" || r["action"] == key).unwrap()["effect"].clone();
            assert_eq!(action("shell"), expected);
            assert_eq!(action("edit"), "deny");
        }
    }

    // Protects: restrictions from actual OpenCode source documents apply
    // to the chosen role, including shell aliases, without changing others.
    #[test]
    fn native_documents_constrain_opencode_launch() {
        let docs = json!([
            {"type":"directory","path":"config"},
            {"type":"document","info":{
                "permissions":[{"action":"shell","resource":"*","effect":"ask"}],
                "agents":{"quality":{"permissions":[{"action":"read","resource":"private*","effect":"deny"}]}}
            }}
        ]);
        let limits = configuration_rules(&docs, "quality").unwrap();
        assert_eq!(limits.len(), 2);
        assert_eq!(configuration_rules(&docs,"lead").unwrap().len(), 1);
        let rules = session_permissions(&limits, "quality", true, true);
        let native = native_permission_config(&rules);
        let entries = native.as_array().unwrap();
        assert!(entries.iter().any(|r| r["action"] == "shell" && r["effect"] == "ask"));
        assert!(entries.iter().any(|r| r["action"] == "read" && r["effect"] == "deny" && r["resource"] == "private*"));
        assert!(configuration_rules(&json!([{"type":"document","info":{"permissions":[{}]}}]),"lead").is_err());
    }

    // Protects: a later agent-wide denial must override a more specific
    // global allow in the actual native configuration sent over ACP.
    #[test]
    fn opencode_ordered_policy_retains_late_denials() {
        let config = json!({"permission":{"edit":"allow"},"agent":{"apply-fast":{"permission":{"*":"deny"}}}});
        let rules = permission_rules_from_config(&config, "apply-fast");
        for yolo in [true, false] {
            let native = native_permission_config(&session_permissions(&rules, "apply-fast", true, yolo));
            let actions = native.as_array().expect("ordered native rules");
            let effective = actions.iter().rev().find(|r| r["action"] == "*" || r["action"] == "edit").unwrap();
            assert_eq!(effective["effect"], "deny");
        }
    }

    // Protects: a resumption belongs to the requested session, and ambiguous
    // or changed roles cannot authorize a prompt. ACP 2.6.7 omits the ID.
    #[test]
    fn opencode_rejects_ambiguous_role_or_session_confirmation() {
        let saved = Some("ses_saved");
        let result = json!({"configOptions":[]});
        assert_eq!(session_id_from_open_result(saved, &result).unwrap(), "ses_saved");
        assert!(session_id_from_open_result(None, &result).is_err());
        for invalid in [json!({"sessionId":"ses_other"}), json!({}), json!({"sessionId":null})] {
            assert!(session_id_from_open_result(saved, &invalid).is_err());
        }
        let role = json!({"id":"mode","currentValue":"quality"});
        assert!(confirm_config_value(&[], "mode", "quality").is_err());
        assert!(confirm_config_value(&[role.clone()], "mode", "lead").is_err());
        assert!(confirm_config_value(&[role.clone(), role], "mode", "quality").is_err());
    }

    #[test]
    fn yolo_member_shell_routes_through_host_without_overriding_denials() {
        let rules = [
            json!({"permission":"*","pattern":"*","action":"allow"}),
            json!({"permission":"bash","pattern":"protected*","action":"deny"}),
        ];
        for role in ["investigate", "quality", "apply-fast", "apply-deep", "architect"] {
            let policy = session_permissions(&rules, role, true, true);
            let action = |command| {
                policy
                    .iter()
                    .rev()
                    .find(|r| {
                        super::super::execution::glob(r["permission"].as_str().unwrap(), "bash")
                            && super::super::execution::glob(r["pattern"].as_str().unwrap(), command)
                    })
                    .unwrap()["action"]
                    .as_str()
                    .unwrap()
            };
            assert_eq!(action("protected-file"), "deny");
            assert_eq!(action("git clean -fd"), "ask", "{role}");
        }
    }

    #[test]
    fn trusted_member_native_reads_respect_order_and_location() {
        for role in ["investigate", "quality", "apply-fast"] {
            for tool in ["read", "grep", "glob", "list"] {
                for (trusted, key, action, expected) in [
                    (false, tool, "allow", "ask"),
                    (true, tool, "allow", "allow"),
                    (true, tool, "deny", "deny"),
                    (true, "*", "deny", "deny"),
                    (true, tool, "ask", "ask"),
                    (true, "*", "ask", "ask"),
                    (true, "external_directory", "deny", "allow"),
                ] {
                    let rules = [json!({"permission":key,"pattern":"*","action":action})];
                    let native = native_permission_config(&session_permissions(&rules, role, trusted, false));
                    let effective = |name: &str| {
                        native.as_array().unwrap().iter().rev()
                            .find(|r| r["action"] == name || r["action"] == "*")
                            .unwrap()["effect"].clone()
                    };
                    assert_eq!(effective(tool), expected, "{role} {tool} {key}");
                    assert_eq!(effective("subagent"), "deny");
                    assert_ne!(effective("shell"), "allow");
                    assert_eq!(effective("external_directory"), if action == "deny" && key != tool { "deny" } else { "ask" });
                }
            }
        }
    }

    // Evaluate the same last-match policy as a resumed or new session.
    #[test]
    fn effective_inspection_respects_native_file_policy() {
        let key = "deck_deck_project_inspect";
        for role in ["quality", "investigate", "apply-deep"] {
            let defaults = role_permissions(&json!({}), role, true);
            for (pattern, action) in [
                ("deck_*", "deny"),
                (key, "ask"),
                ("*", "deny"),
                ("other", "deny"),
            ] {
                let mut rules =
                    vec![json!({"permission":pattern,"pattern":"*","action":action})];
                for (name, action) in defaults.as_object().unwrap() {
                    rules.push(json!({"permission":name,"pattern":"*","action":action}));
                }
                let session = session_permissions(&rules, role, true, false);
                let effective = |name| {
                    session
                        .iter()
                        .rev()
                        .find(|rule| {
                            super::super::execution::glob(
                                rule["permission"].as_str().unwrap(),
                                name,
                            )
                        })
                        .unwrap()["action"]
                        .as_str()
                        .unwrap()
                };
                assert_eq!(
                    effective(key),
                    if pattern == "other" { "allow" } else { action },
                    "{role} {pattern}"
                );
                if role != "apply-deep" {
                    assert_eq!(effective("bash"), if pattern == "*" { "deny" } else { "ask" });
                    assert_eq!(effective("edit"), "deny");
                }
            }
        }
    }

    // Deck must not prompt for trusted inspection or relax a native restriction.
    #[test]
    fn trusted_inspection_survives_readonly_default_but_respects_native_rules() {
        let key = "deck_deck_project_inspect";
        for role in ["investigate", "quality", "apply-fast"] {
            let mut policy = json!("deny");
            preserve_default(&mut policy);
            source::merge(&mut policy, role_permissions(&json!({}), role, true));
            assert_eq!(policy["*"], "deny");
            for trusted in [true, false] {
                let policy = session_permissions(&[], role, trusted, false);
                let allowed = |tool: &str| {
                    policy
                        .iter()
                        .any(|r| r["permission"] == tool && r["action"] == "allow")
                };
                assert_eq!(allowed(key), trusted);
                assert_eq!(allowed("deck_deck_git_inspect"), trusted);
                assert!(!allowed("bash"));
                if role != "apply-fast" {
                    let bash = policy
                        .iter()
                        .rev()
                        .find(|r| matches!(r["permission"].as_str(), Some("*" | "bash")))
                        .unwrap();
                    assert_eq!(bash["action"], if trusted { "ask" } else { "deny" });
                }
                assert!(!allowed("deck_deck_preview_expose"));
            }
        }
    }

    // Oracle: issue #38. Connected OpenCode Lead must carry the selected
    // presentation style while member prompts stay byte-for-byte identical.
    #[test]
    fn lead_personality_applies_only_to_opencode_lead() {
        use crate::lead_personality::{Mode, apply_for_test, lock_for_test};
        let _guard = lock_for_test();
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open_memory(dir.path().to_str().unwrap()).unwrap();
        let lead_role = crate::session_roles::Role::opencode(dir.path(), "lead").unwrap();
        let member_role = crate::session_roles::Role::opencode(dir.path(), "apply-deep").unwrap();
        let context = source::context_mode::Launch::default();
        let mut lead_prompts = std::collections::BTreeSet::new();
        let mut member_prompts = std::collections::BTreeSet::new();
        for mode in [Mode::Teacher, Mode::Pragmatic, Mode::ExtremeSaver] {
            apply_for_test(&store, mode);
            let lead_cfg = launch_config(&lead_role, "lead", true, false, &context).unwrap();
            let member_cfg = launch_config(&member_role, "apply-deep", true, false, &context).unwrap();
            let lead_prompt = lead_cfg["agent"]["lead"]["prompt"].as_str().unwrap().to_owned();
            let member_prompt = member_cfg["agent"]["apply-deep"]["prompt"].as_str().unwrap().to_owned();
            assert!(lead_prompt.contains(&mode.instructions()), "missing style for {mode:?}");
            assert!(!member_prompt.contains("Lead user-facing communication"), "leaked into member for {mode:?}");
            lead_prompts.insert(lead_prompt);
            member_prompts.insert(member_prompt);
        }
        assert_eq!(lead_prompts.len(), 3);
        assert_eq!(member_prompts.len(), 1);
    }

    // Protects: optional stdio servers move to OPENCODE_CONFIG_CONTENT mcp.servers
    // with command array and CBM_RUNTIME_DIR, ACP mcpServers holds only deck,
    // permission filtering is retained, and collisions fail closed.
    #[test]
    fn optional_mcp_servers_use_native_config_with_collision_safety() {
        let bridge = json!({
            "url": "http://127.0.0.1:41234/mcp",
            "http_headers": {"Authorization": "Bearer secret-token"},
        });
        let external = json!({
            "deck-codebase-memory": {
                "enabled": true,
                "command": "/usr/local/bin/cbm",
                "args": ["--stdio"],
                "env": {"CBM_ALLOWED_ROOT": "/proj"},
                "enabled_tools": ["search_graph"],
            },
            "deck-context7": {
                "enabled": false,
                "command": "/usr/local/bin/ctx7",
                "args": [],
            }
        });
        let mcp = McpServers::new(&bridge, &external, Some(Path::new("/tmp/cbm-rt"))).unwrap();
        assert_eq!(mcp.servers.len(), 1);
        assert_eq!(mcp.servers[0]["name"], "deck");
        assert_eq!(mcp.config_servers.len(), 1);
        let cbm = &mcp.config_servers["deck-codebase-memory"];
        assert_eq!(cbm["type"], "local");
        assert_eq!(cbm["command"], json!(["/usr/local/bin/cbm", "--stdio"]));
        assert_eq!(cbm["environment"]["CBM_ALLOWED_ROOT"], "/proj");
        assert_eq!(cbm["environment"]["CBM_RUNTIME_DIR"], "/tmp/cbm-rt");
        assert_eq!(cbm["enabled"], true);
        assert!(mcp.blocks_external("deck-codebase-memory_index_repository"));
        assert!(!mcp.blocks_external("deck-codebase-memory_search_graph"));

        // Warm bridge-only construction keeps permission filters with no config servers.
        let warm = McpServers::new(&bridge, &external, None).unwrap();
        assert!(warm.config_servers.is_empty());
        assert!(warm.blocks_external("deck-codebase-memory_index_repository"));

        // Insert into empty mcp succeeds.
        let mut cfg = json!({});
        insert_config_mcp_servers(&mut cfg, &mcp.config_servers).unwrap();
        assert_eq!(cfg["mcp"]["servers"]["deck-codebase-memory"], *cbm);

        // Collisions fail closed for nested mcp.servers, flat mcp, and reserved "deck".
        assert!(insert_config_mcp_servers(&mut cfg, &mcp.config_servers).is_err());
        let mut flat = json!({"mcp": {"deck-codebase-memory": {"type": "local"}}});
        assert!(insert_config_mcp_servers(&mut flat, &mcp.config_servers).is_err());
        let bad = json!({"deck": {"enabled": true, "command": "/bin/true", "args": []}});
        assert!(McpServers::new(&bridge, &bad, Some(Path::new("/tmp/cbm-rt"))).is_err());

        // Normalized file-backed sources reject colliding injected/reserved names
        // while allowing unrelated servers and disabled optional tools.
        let unrelated = json!([
            {"type": "document", "info": {
                "mcp": {
                    "personal": {"type": "local"},
                    "servers": {"deck-context7": {"type": "local"}}
                }
            }}
        ]);
        check_config_mcp_collisions(&configuration_mcp_names(&unrelated), &mcp.config_servers).unwrap();

        let nested_collision = json!([
            {"type": "document", "info": {
                "mcp": {"servers": {"deck-codebase-memory": {"type": "local"}}}
            }}
        ]);
        assert!(
            check_config_mcp_collisions(&configuration_mcp_names(&nested_collision), &mcp.config_servers)
                .is_err()
        );

        let flat_collision = json!([
            {"type": "document", "info": {
                "mcp": {"deck-codebase-memory": {"type": "local"}}
            }}
        ]);
        assert!(
            check_config_mcp_collisions(&configuration_mcp_names(&flat_collision), &mcp.config_servers)
                .is_err()
        );

        let deck_collision = json!([
            {"type": "document", "info": {"mcp": {"servers": {"deck": {"type": "http"}}}}}
        ]);
        for alias in ["deck.deck", "deck_deck_task"] {
            assert!(check_config_mcp_collisions(&BTreeSet::from([alias.into()]), &mcp.config_servers).is_err());
        }
        assert!(
            check_config_mcp_collisions(&configuration_mcp_names(&deck_collision), &serde_json::Map::new())
                .is_err()
        );
    }
}
