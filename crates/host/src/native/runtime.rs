use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::{io::BufReader, process::Command};
use super::DISABLED;
use super::{ContextModeLaunch, Native, ProcessOwner, handoff, process, transport};

tokio::task_local! {
    pub(super) static PREPARATION_STOP: std::sync::Arc<std::sync::atomic::AtomicBool>;
}

pub(super) fn request_rejection(method: &str, resume_id: Option<&str>, message: Option<&str>) -> String {
    if let (Some(id), Some(reason)) = (resume_id, message) {
        if reason == format!("thread {id} already has an active writer") {
            return handoff::BUSY.into();
        }
        if reason == format!("thread not found: {id}")
            || reason == format!("no rollout found for thread id {id}")
            || reason == format!("no rollout found for thread id: {id}")
        {
            return "native-session-not-found".into();
        }
    }
    format!("Native {method} rejected. Check native compatibility/authentication; inspect using its own CLI.")
}

impl Native {
    pub async fn start(binary: &Path) -> Result<Self, String> {
        Self::start_scoped(binary, None).await
    }
    pub(crate) async fn start_scoped(binary: &Path, tools: Option<Value>) -> Result<Self, String> {
        Self::start_policy(binary, tools, false, false, false, None, None).await
    }
    pub(super) async fn start_policy(
        binary: &Path,
        tools: Option<Value>,
        connected: bool,
        session_member: bool,
        read_only_role: bool,
        hook_state: Option<Value>,
        session_authorization: Option<String>,
    ) -> Result<Self, String> {
        Self::start_policy_at(
            binary,
            tools,
            connected,
            session_member,
            read_only_role,
            hook_state,
            session_authorization,
            None,
            None,
        )
        .await
    }
    pub(crate) async fn start_account(binary: &Path, cwd: &Path) -> Result<Self, String> {
        Self::start_policy_at(binary, None, false, false, false, None, None, Some(cwd), None).await
    }
        #[allow(clippy::too_many_arguments)] // Keeps the existing execution policy unchanged; account reads supply only an isolated cwd.
    pub(super) async fn start_policy_at(
        binary: &Path,
        tools: Option<Value>,
        connected: bool,
        session_member: bool,
        read_only_role: bool,
        hook_state: Option<Value>,
        session_authorization: Option<String>,
        cwd: Option<&Path>,
        context_mode: Option<ContextModeLaunch>,
    ) -> Result<Self, String> {
        let spawn_started = Instant::now();
        let mut cmd = Command::new(binary);
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        cmd.arg("app-server").arg("--stdio").args([
            "--enable",
            "code_mode_host",
            "--enable",
            "default_mode_request_user_input",
        ]);
        if connected {
            if context_mode.as_ref().is_some_and(|mode| !mode.allowed) {
                cmd.args(["-c", r#"plugins={"context-mode@context-mode"={enabled=false}}"#]);
            }
            let marketplace = match &context_mode {
                Some(mode) if mode.plugin_configured => {
                    serde_json::to_string(&mode.home.join(".tmp/marketplaces/context-mode")).ok()
                }
                None if !read_only_role => {
                    crate::external_tools::context_mode::passive_marketplace_source().await
                }
                _ => None,
            };
            if let Some(source) = marketplace {
                cmd.args(["-c", "marketplaces.context-mode.source_type=\"local\""]);
                cmd.args(["-c", &format!("marketplaces.context-mode.source={source}")]);
            }
        }
        // Model-declared multi-agent v2 ignores the legacy feature flags.
        // The typed agent switch also suppresses that native tool namespace.
        cmd.args(["-c", "agents.enabled=false"]);
        if let Some(limit) = crate::runner_compaction::codex_override(crate::runner_compaction::codex_enabled()) {
            cmd.args(["-c", &limit]);
        }
        if tools.is_some() {
            cmd.args([
                "--disable",
                "shell_tool",
                "--disable",
                "unified_exec",
                "--disable",
                "view_image",
            ]);
        } else {
            cmd.args(["--enable", "shell_tool", "--enable", "unified_exec"]);
        }
        for feature in DISABLED {
            if *feature == "hooks" && hook_state.is_some() {
                continue;
            }
            if connected
                && !read_only_role
                && ![
                    "hooks",
                    "codex_hooks",
                    "multi_agent",
                    "multi_agent_v2",
                    "runtime_agent_instances",
                ]
                .contains(feature)
            {
                continue;
            }
            cmd.args(["--disable", feature]);
        }
        for value in [
            "notify=[]",
            "approval_policy=\"never\"",
            "sandbox_mode=\"read-only\"",
            "web_search=\"disabled\"",
            "allow_login_shell=false",
            "shell_environment_policy.inherit=\"none\"",
            "shell_environment_policy.set={PATH=\"/usr/bin:/bin\"}",
            "skills.include_instructions=false",
            "skills.bundled.enabled=false",
            "cloud.skills.enabled=false",
            "project_doc_max_bytes=0",
            "plugins._default.enabled=false",
        ] {
            if !connected {
                cmd.args(["-c", value]);
            }
        }
        if let Some(state) = &hook_state {
            cmd.args(["--enable", "hooks"]);
            // Codex splits CLI override paths on literal dots and does not
            // parse quoted segments. Put opaque native hook keys on the TOML
            // value side, as Deck1 does, instead of constructing dotted paths.
            let mut entries = Vec::new();
            for (key, spec) in state.as_object().ok_or("Invalid hook state")? {
                let key = serde_json::to_string(key).map_err(|_| "Invalid hook key")?;
                let enabled = spec["enabled"].as_bool().ok_or("Invalid hook enablement")?;
                let mut fields = format!("enabled={enabled}");
                if let Some(hash) = spec["trusted_hash"].as_str() {
                    fields.push_str(&format!(
                        ",trusted_hash={}",
                        serde_json::to_string(hash).map_err(|_| "Invalid hook hash")?
                    ));
                }
                entries.push(format!("{key}={{{fields}}}"));
            }
            cmd.args(["-c", &format!("hooks.state={{{}}}", entries.join(","))]);
        }
        // Native owns authentication. Never copy or read auth files; do not inherit
        // control-plane endpoints, runner hooks or API credentials from this host.
        if !connected {
            cmd.env_clear();
        } else {
            for (key, _) in std::env::vars_os() {
                if key.to_string_lossy().starts_with("DECK_SESSION_START_") {
                    cmd.env_remove(key);
                }
            }
        }
        for key in [
            "HOME",
            "PATH",
            "CODEX_HOME",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
        ] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd.env_remove("DECK2_SESSION_AUTHORIZATION");
        if let Some(mode) = &context_mode {
            cmd.env("CODEX_HOME", &mode.home);
        }
        if let Some(value) = &session_authorization {
            cmd.env("DECK2_SESSION_AUTHORIZATION", value);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        crate::platform::child::own(cmd.as_std_mut(), libc::SIGKILL)
            .map_err(|_| "Cannot establish native process ownership")?;
        let mut child = crate::platform::child::spawn_async(&mut cmd)
            .map_err(|_| "Native spawn failed. Check --codex path and executable permissions.")?;
        let input = child.stdin.take().ok_or("Native stdin unavailable")?;
        let lines = BufReader::new(child.stdout.take().ok_or("Native stdout unavailable")?);
        Ok(Self {
            retained_lease: None,
            runtime_session: None,
            mcp_catalog: Vec::new(),
            retired_paths: Vec::new(),
            management_identity: None,
            settlement_owner: None,
            binary: binary.to_path_buf(),
            initialized: false,
            timing: deck2_shared::StartupTiming {
                process_spawn_ms: spawn_started.elapsed().as_millis() as u64,
                ..Default::default()
            },
            group: child.id(),
            child: Some(child),
            image_files: None,
            input: Some(input),
            shared: None,
            route: uuid::Uuid::new_v4().to_string(),
            events: None,
            lines: Some(lines),
            transport: None,
            partial: Vec::new(),
            next: 0,
            team: false,
            scoped_tools: tools,
            instructions: None,
            developer: false,
            model: None,
            effort: None,
            reasoning: None,
            queued: Default::default(),
            member_steering_rpcs: Default::default(),
            connected,
            session_member,
            read_only_role,
            yolo: false,
            role: None,
            hook_state,
            context_mode,
            excluded_context_servers: Default::default(),
            context_catalog_eligible: false,
            context_observation: None,
            loaded_resume: None,
            admitted_mcp: Default::default(),
            session_authorization,
            process_owner: None,
            codebase: None,
            codebase_slot: None,
            codebase_artifacts: None,
            capability_note: String::new(), external_tools: None,
            session_mcp: None,
        })
    }
    pub(crate) async fn write(&mut self, v: Value) -> Result<(), String> {
        if let Some(p) = &self.shared { return p.write_for(v, Some(&self.route)).await; }
        let mut bytes = serde_json::to_vec(&v).map_err(|_| "Protocol encoding failed")?;
        bytes.push(b'\n');
        self.input.as_mut().ok_or("Native stdin unavailable")?
            .write_all(&bytes)
            .await
            .map_err(|_| "Native pipe write failed; delivery may be uncertain".into())
    }
    pub(super) async fn interrupt_faulted_turn(
        &mut self, thread: &str, turn: &str, cause: &str,
    ) -> Result<(), String> {
        if self.route != thread || self.events.is_none() {
            return Err("Faulted native turn does not own the requested thread lease".into());
        }
        self.shared.as_ref().ok_or("Shared native process unavailable")?
            .interrupt_faulted_turn(thread, turn, cause).await
    }
    pub(super) async fn deny_faulted_request(&mut self, id: &serde_json::Value) -> Result<(), String> {
        if self.events.is_none() {
            return Err("Faulted native thread lease unavailable".into());
        }
        self.shared.as_ref().ok_or("Shared native process unavailable")?
            .deny_faulted_requests(&self.route, Some(id)).await
    }
    pub(crate) async fn steer_member(
        &mut self,
        rpc: &str,
        command: &deck2_shared::SteeringCommand,
    ) -> Result<(), String> {
        self.member_steering_rpcs.insert(rpc.to_owned());
        self.write(crate::member_guidance::wire(rpc, command)).await
    }

    pub(super) async fn read_wire(&mut self) -> Result<Value, String> {
        if let Some(events) = &mut self.events {
            return events.recv().await;
        }
        transport::read_value(self.lines.as_mut().ok_or("Native reader unavailable")?, &mut self.partial).await
    }
    pub(super) fn retain_reader(&mut self) -> Result<(), String> {
        if self.shared.is_none() {
            self.shared = Some(process::Process::start(
                self.child.take().ok_or("Native child already owned")?,
                self.input.take().ok_or("Native stdin already owned")?,
                self.lines.take().ok_or("Native reader already owned")?,
                std::mem::take(&mut self.partial), self.settlement_owner.take(),
            ));
        }
        if self.events.is_none() {
            self.events = Some(self.shared.as_ref().unwrap().attach(&self.route,
                self.transport.as_ref().ok_or("Native transport unavailable")?)?);
        }
        Ok(())
    }
    pub(super) fn alive(&mut self) -> bool {
        self.shared.as_ref().map(|p| p.loaded(&self.route)).unwrap_or_else(||
            self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))))
    }
    pub(super) fn sibling_process(shared: std::sync::Arc<process::Process>, binary: PathBuf, management_identity: Option<String>, initialized: bool, hook_state: Option<Value>) -> Result<Self, String> {
        let route = uuid::Uuid::new_v4().to_string();
        shared.reserve(&route)?;
        Ok(Self {
            retained_lease: None,
            runtime_session: None, mcp_catalog: vec![], retired_paths: vec![],
            management_identity, binary,
            initialized, timing: deck2_shared::StartupTiming {process_reused: true, ..Default::default()},
            settlement_owner: None, child: None, group: Some(shared.pid), image_files: None,
            input: None, lines: None, shared: Some(shared),
            route, events: None, transport: None,
            partial: vec![], next: 0, team: false, scoped_tools: None, instructions: None,
            developer: false, model: None, effort: None, reasoning: None, queued: Default::default(),
            member_steering_rpcs: Default::default(),
            yolo: false, connected: true, session_mcp: None, session_member: false,
            read_only_role: false, role: None, hook_state, loaded_resume: None, admitted_mcp: Default::default(),
            context_mode: None, excluded_context_servers: Default::default(),
            context_catalog_eligible: false,
            context_observation: None,
            session_authorization: None, process_owner: None, codebase: None, codebase_slot: None,
            codebase_artifacts: None, capability_note: String::new(), external_tools: None,
        })
    }
    pub(crate) async fn read(&mut self) -> Result<Value, String> {
        if let Some(v) = self.queued.pop_front() {
            return Ok(v);
        }
        self.read_wire().await
    }
    pub(crate) async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        // Preparation cancellation drains the current RPC, then stops before
        // issuing another one. Never drop an in-flight write or thread reply.
        if PREPARATION_STOP.try_with(|stop| stop.load(std::sync::atomic::Ordering::SeqCst)).unwrap_or(false) {
            return Err("Native preparation cancelled at settled RPC boundary".into());
        }
        let resume_id = params["threadId"].as_str().filter(|_| method == "thread/resume").map(str::to_owned);
        if let Some(p) = self.shared.clone() {
            let value = p.request(method, params, Some(&self.route)).await?;
            if let Some(error) = value.get("error") {
                return Err(request_rejection(method, resume_id.as_deref(), error["message"].as_str()));
            }
            let result = value.get("result").cloned().ok_or("Native response missing result")?;
            if matches!(method, "thread/start" | "thread/resume")
                && let Some(thread) = result["thread"]["id"].as_str()
            {
                self.route = thread.into();
            }
            return Ok(result);
        }
        self.next += 1;
        let id = self.next;
        self.write(json!({"id":id,"method":method,"params":params}))
            .await?;
        let deadline = rpc_timeout(method);
        tokio::time::timeout(deadline, async {
            let mut queued_bytes = 0;
            loop {
                let value = self.read_wire().await.map_err(|error| {
                    if matches!(method, "thread/start" | "thread/resume") {
                        format!("Native {method} reply failed before acknowledgement: {error}")
                    } else {
                        error
                    }
                })?;
                if value.get("id") == Some(&json!(id)) && value.get("method").is_none() {
                    if let Some(error) = value.get("error") {
                        return Err(request_rejection(method, resume_id.as_deref(), error["message"].as_str()));
                    }
                    return value.get("result").cloned().ok_or("Native response missing result".into());
                }
                // An exact issued steering reply can arrive during a member's
                // independent MCP status request, even after the steering deadline.
                let steering_reply = value.get("method").is_none()
                    && value["id"].as_str().is_some_and(|rpc| self.member_steering_rpcs.contains(rpc));
                if value.get("id").is_some() && !steering_reply {
                    return Err("Unexpected native request during preparation; dispatch blocked".into());
                }
                queued_bytes += value.to_string().len();
                if queued_bytes > 4 * 1024 * 1024 || self.queued.len() >= 256 {
                    return Err("Native preparation event limit exceeded".into());
                }
                self.queued.push_back(value);
            }
        }).await.map_err(|_| {
            if matches!(method, "thread/start" | "thread/resume") {
                format!("Native {method} timed out after {} seconds awaiting acknowledgement; no input replayed", deadline.as_secs())
            } else {
                format!("Native {method} timed out; inspect native authentication and retry with a new command only after settlement")
            }
        })?
    }

    /// Bounded management handshake: no thread creation, resume or provider turn.
    pub(crate) async fn initialize(&mut self) -> Result<(), String> {
        if !self.initialized {
            let started = Instant::now();
            let init=self.request("initialize",json!({"clientInfo":{"name":"deck2","version":"0.1.0"},"capabilities":{"experimentalApi":true}})).await?;
            if !init["userAgent"]
                .as_str()
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.strip_prefix("deck2/"))
                .is_some_and(|v| semver::Version::parse(v).is_ok())
            {
                return Err("Codex app-server returned an unrecognized initialization identity".into());
            }
            self.write(json!({"method":"initialized"})).await?;
            self.timing.initialization_ms += started.elapsed().as_millis() as u64;
            self.initialized = true;
        }
        Ok(())
    }
    pub(crate) fn track_process(&mut self, owner: ProcessOwner) -> Result<(), String> {
        if let Some(pid) = self.group {
            owner(pid)?;
            self.process_owner = Some(owner);
            Ok(())
        } else {
            Err("Native process ownership missing".into())
        }
    }
}

/// Native answers `mcpServerStatus/list` only after every configured MCP server
/// settles (each bounded by its own startup timeout). A cold Lead with a slow
/// server (codebase-memory measured ~26 s) must not fail at a generic 30 s cap.
pub(super) const MCP_STATUS_TIMEOUT: Duration = Duration::from_secs(90);

pub(crate) fn rpc_timeout(method: &str) -> Duration {
    match method {
        // Thread loading can initialize the configured MCP clients before
        // acknowledging the request. Keep a bounded budget for that work.
        "thread/start" | "thread/resume" => Duration::from_secs(90),
        "mcpServerStatus/list" => MCP_STATUS_TIMEOUT,
        _ => Duration::from_secs(30),
    }
}
