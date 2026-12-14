use super::{DISABLED, EDIT_INSTRUCTIONS, INSTRUCTIONS, Native, scoped_instructions, team_tools};
use deck2_shared::Decision;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

impl Native {
    pub(crate) fn set_approval_mode(&mut self, mode: &str) {
        self.yolo = mode == "yolo";
    }
    pub(crate) fn allow_residual_yolo(
        &self,
        decision: &mut Decision,
        params: &Value,
        project: &Path,
    ) -> bool {
        let trust = self.lead_project_trust().or(self.member_project_trust());
        let (profile, _, _) = self.permission_policy(false);
        // File requests use the checked endpoints for this admission. Never
        // change the turn sandbox or command policy to accommodate a path.
        let files = matches!(
            decision.native.as_ref().map(|n| n.method.as_str()),
            Some("item/fileChange/requestApproval" | "item/permissions/requestApproval")
        );
        self.yolo
            && trust == Some(true)
            && (!files
                || decision
                    .native
                    .as_ref()
                    .and_then(|n| n.permission.as_ref())
                    .is_some_and(|scope| {
                        scope.actor["project"]["root"].as_str().map(Path::new) == Some(project)
                            && scope.actor["role"].as_str().is_some_and(|role| {
                                if self.session_member {
                                    crate::external_path::writable_member(role)
                                } else {
                                    role == "lead"
                                }
                            })
                    }))
            && profile != ":read-only"
            && crate::codex_protocol::allow_admitted_yolo(
                decision,
                params,
                project,
                profile == ":danger-full-access",
            )
    }
    pub(super) fn lead_project_trust(&self) -> Option<bool> {
        self.external_tools.as_ref().and_then(|(_, trusted, _)| {
            (self.connected && !self.session_member).then_some(*trusted)
        })
    }

    /// Trusted write-capable members share the Lead's relay baseline (user
    /// decision). Read-only roles are settled by `read_only_role` first.
    pub(crate) fn member_project_trust(&self) -> Option<bool> {
        self.external_tools
            .as_ref()
            .and_then(|(_, trusted, _)| (self.connected && self.session_member).then_some(*trusted))
    }

    pub(crate) fn permission_policy(
        &self,
        editing: bool,
    ) -> (&'static str, &'static str, &'static str) {
        let trust = self.lead_project_trust().or(self.member_project_trust());
        let yolo = self.connected && self.yolo && trust != Some(false);
        let role_sandbox = self.role.as_ref().and_then(|r| r.sandbox.as_deref());
        let read_only_role = self.read_only_role || role_sandbox == Some("read-only");
        let sandbox = if read_only_role {
            "read-only"
        } else if yolo {
            role_sandbox.unwrap_or("danger-full-access")
        } else if trust == Some(true) {
            "workspace-write"
        } else {
            "read-only"
        };
        let (profile, kind) = match sandbox {
            "workspace-write" => (":workspace", "workspaceWrite"),
            "danger-full-access" => (":danger-full-access", "dangerFullAccess"),
            _ => (":read-only", "readOnly"),
        };
        (
            profile,
            if !read_only_role && !yolo && (editing || self.connected) {
                "on-request"
            } else {
                "never"
            },
            kind,
        )
    }
    pub(crate) async fn management(&mut self, project: &str) -> Result<(bool, Value), String> {
        self.initialize().await?;
        let config_started = Instant::now();
        let auth = self
            .request("account/read", json!({"refreshToken":false}))
            .await?;
        let identity = crate::tasks::digest(auth.to_string().as_bytes());
        if auth.get("account").is_some_and(|v| !v.is_null())
            && self
                .management_identity
                .as_ref()
                .is_some_and(|prior| prior != &identity)
        {
            return Err("Native account changed; process retired before dispatch".into());
        }
        self.management_identity = Some(identity);
        let local = self
            .request("environment/status", json!({"environmentId":"local"}))
            .await?;
        if local["status"] != "ready" {
            return Err(
                "Native local environment unavailable; remote execution is not admitted".into(),
            );
        }
        let c = self
            .request("config/read", json!({"cwd":project,"includeLayers":false}))
            .await?;
        let config = c
            .get("config")
            .ok_or("Effective native configuration unavailable")?;
        for f in DISABLED {
            if self.connected
                && !self.read_only_role
                && ![
                    "hooks",
                    "codex_hooks",
                    "multi_agent",
                    "multi_agent_v2",
                    "runtime_agent_instances",
                ]
                .contains(f)
            {
                continue;
            }
            if config["features"][*f] != (*f == "hooks" && self.hook_state.is_some()) {
                return Err(format!(
                    "Native restriction {f} was not effective; dispatch blocked"
                ));
            }
        }
        if config["agents"]["enabled"] != false {
            return Err("Native agent scheduling was not disabled; dispatch blocked".into());
        }
        if !self.connected && config["notify"] != json!([]) {
            return Err("Native notification commands were not disabled".into());
        }
        for f in ["code_mode_host", "shell_tool", "unified_exec"] {
            let expected = self.scoped_tools.is_none() || f == "code_mode_host";
            if config["features"][f] != expected {
                return Err(format!("Native local execution capability {f} unavailable"));
            }
        }
        if self.scoped_tools.is_some() && config["features"]["view_image"] != false {
            return Err("Scoped image restriction was not effective".into());
        }
        self.timing.configuration_model_ms += config_started.elapsed().as_millis() as u64;
        Ok((
            auth.get("account").is_some_and(|v| !v.is_null()),
            config.clone(),
        ))
    }
    pub async fn prepare(&mut self, project: &str) -> Result<(String, String, String), String> {
        self.prepare_mode(project, false, None, false).await
    }
    pub(super) async fn prepare_mode(
        &mut self,
        project: &str,
        editing: bool,
        resume: Option<&str>,
        persistent: bool,
    ) -> Result<(String, String, String), String> {
        let (authenticated, mut config) = self.management(project).await?;
        self.prepare_hooks(project, &mut config).await?;
        if !authenticated {
            return Err(
                "Codex is not authenticated. Open Configuration → Runners to sign in.".into(),
            );
        }
        self.resolve_prepared_model(&config).await?;
        let tool_started = Instant::now();
        let (overrides, inherited_servers) =
            self.prepare_overrides(project, &config["mcp_servers"])?;
        let permission_policy = self.permission_policy(editing);
        let (method, params) = self.prepare_thread_params(
            project,
            editing,
            resume,
            persistent,
            permission_policy,
            overrides,
        )?;
        self.timing.tool_preparation_ms += tool_started.elapsed().as_millis() as u64;
        let r = self
            .request_prepared_thread(project, method, params)
            .await?;
        let thread = self.attest_prepared_thread(project, resume, method, permission_policy, &r)?;
        self.verify_prepared_thread(&thread).await?;
        let (_, policy, _) = permission_policy;
        Ok((
            thread,
            format!(
                "Delivered developer policy deck2-readonly-v1 via {method}; acknowledged read-only/{policy}/user. {} inherited MCP servers explicitly disabled and thread MCP inventory verified; plugins/hooks/apps disabled. Loading/model compliance is not observable.",
                inherited_servers
            ),
            r["model"]
                .as_str()
                .filter(|m| !m.is_empty())
                .ok_or("Native model acknowledgement missing; dispatch blocked")?
                .to_string(),
        ))
    }

    async fn resolve_prepared_model(&mut self, config: &Value) -> Result<(), String> {
        if self.connected {
            let model_started = Instant::now();
            let models = crate::runner_management::native_models(self).await?;
            let catalog = Value::Array(
                models
                    .iter()
                    .map(|m| json!({"modelId":m["model"],"thinkingLevels":m["thinkingLevels"]}))
                    .collect(),
            );
            let assignment = deck2_shared::MemberAssignment {
                runner_id: "codex".into(),
                model_id: self
                    .model
                    .clone()
                    .ok_or("Connected model assignment missing")?,
                thinking: self.effort.clone(),
            };
            let (model, mut effort) =
                crate::session_contract::resolve_model(&catalog, &assignment, None)?;
            // Preserve explicit session/role precedence, then current cwd config,
            // then the selected model's advertised default. Bind the resolved
            // value through native configuration and turn/start, and record only
            // the subsequent native acknowledgement as effective.
            if effort.is_none() {
                let configured = config
                    .get("model_reasoning_effort")
                    .filter(|v| !v.is_null());
                let advertised = models
                    .iter()
                    .find(|m| m["model"] == model)
                    .and_then(|m| m.get("defaultThinkingLevel"))
                    .filter(|v| !v.is_null());
                if let Some(value) = configured.or(advertised) {
                    let selected = value
                        .as_str()
                        .ok_or("Native default reasoning level invalid")?;
                    let resolved = deck2_shared::MemberAssignment {
                        model_id: model.clone(),
                        thinking: Some(selected.into()),
                        ..assignment
                    };
                    effort = crate::session_contract::resolve_model(&catalog, &resolved, None)?.1;
                }
            }
            self.timing.configuration_model_ms += model_started.elapsed().as_millis() as u64;
            self.model = Some(model);
            self.effort = effort;
        }
        Ok(())
    }
    fn prepare_thread_params(
        &self,
        project: &str,
        editing: bool,
        resume: Option<&str>,
        persistent: bool,
        (permissions, policy, _): (&str, &str, &str),
        mut overrides: serde_json::Map<String, Value>,
    ) -> Result<(&'static str, Value), String> {
        let instructions = if let Some(body) = self.instructions.as_deref() {
            body
        } else if self.team {
            crate::tasks::LEAD
        } else if editing {
            EDIT_INSTRUCTIONS
        } else {
            INSTRUCTIONS
        };
        let hook_note = if !self.connected {
            ""
        } else if self
            .role
            .as_ref()
            .is_some_and(|role| role.hooks.iter().any(|(event, _)| event == "preToolUse"))
        {
            "Verified native PreToolUse hook configured. RTK may rewrite supported Bash commands; unavailable or unsupported rewrites keep the original native command and its permission policy."
        } else {
            "RTK automatic rewriting is not verified for this attempt. Use ordinary native commands; do not claim automatic optimization."
        };
        if self.shared.is_some() {
            overrides.insert("thread_unload_delay_secs".into(), json!(0));
        }
        let mut params = json!({"cwd":project,"permissions":permissions,"approvalPolicy":policy,"approvalsReviewer":"user","environments":[{"environmentId":"local","cwd":project}],"config":overrides,"developerInstructions":format!("{instructions}\n\n{}\n{hook_note}",self.capability_note)});
        if self.team || self.developer {
            if resume.is_some() {
                return Err(
                    "Team continuation unavailable; choose explicit fresh execution".into(),
                );
            }
            params["model"] = json!("gpt-6.1-sol");
            params["dynamicTools"] = if self.developer {
                crate::lifecycle::tools()
            } else {
                team_tools()
            };
        }
        if let Some(model) = &self.model {
            params["model"] = json!(model);
        }
        if self.instructions.is_some() && !self.connected {
            params["model"] = json!("gpt-6.1-sol");
        }
        if let Some(tools) = &self.scoped_tools {
            params["dynamicTools"] = tools.clone();
            params["model"] = json!("gpt-6.1-sol");
            params["developerInstructions"] = json!(scoped_instructions());
        }
        let method = if let Some(id) = resume {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            params["ephemeral"] = json!(!persistent);
            "thread/start"
        };
        Ok((method, params))
    }
    async fn request_prepared_thread(
        &mut self,
        project: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let thread_started = Instant::now();
        self.timing.thread_method = method.into();
        // Native rebuilds every MCP client on thread/resume, even for a thread
        // already loaded on this connection. A retained thread whose exact
        // resume parameters and instruction files are unchanged keeps its
        // acknowledged load instead of restarting all MCP servers per turn.
        let resume_digest = if method == "thread/resume" && self.shared.is_some() {
            instruction_files(project)
                .ok()
                .map(|files| crate::tasks::digest(format!("{params}|{files}").as_bytes()))
        } else {
            None
        };
        let retained = resume_digest
            .as_ref()
            .zip(self.loaded_resume.as_ref())
            .and_then(|(digest, (last, ack))| {
                (self.timing.thread_reused
                    && digest == last
                    && ack["thread"]["id"] == params["threadId"])
                    .then(|| ack.clone())
            });
        let result = match retained {
            Some(ack) => {
                self.timing.thread_method = "retained".into();
                Ok(ack)
            }
            None => self.request(method, params).await,
        };
        self.loaded_resume = match (&result, resume_digest) {
            (Ok(ack), Some(digest)) => Some((digest, ack.clone())),
            _ => None,
        };
        self.timing.thread_ms += thread_started.elapsed().as_millis() as u64;
        result
    }
    fn attest_prepared_thread(
        &mut self,
        project: &str,
        resume: Option<&str>,
        method: &str,
        (permissions, policy, sandbox): (&str, &str, &str),
        r: &Value,
    ) -> Result<String, String> {
        self.reasoning = acknowledged_reasoning(r, method)?;
        if r["activePermissionProfile"]["id"] != permissions
            || r["sandbox"]["type"] != sandbox
            || r["approvalPolicy"] != policy
            || r["approvalsReviewer"] != "user"
            || r["cwd"] != project
        {
            return Err("Native did not acknowledge the requested project permission policy; dispatch blocked".into());
        }
        if sandbox == "readOnly" && r["sandbox"]["networkAccess"].as_bool() == Some(true) {
            return Err(
                "Native read-only shell unexpectedly allows network; dispatch blocked".into(),
            );
        }
        if (self.team
            || self.developer
            || (self.instructions.is_some() && !self.connected)
            || self.scoped_tools.is_some())
            && r["model"] != "gpt-6.1-sol"
        {
            return Err(
                "Native Lead model differs from explicit assignment; dispatch blocked".into(),
            );
        }
        if self
            .model
            .as_ref()
            .is_some_and(|model| r["model"] != *model)
        {
            return Err("Native model differs from admitted policy; dispatch blocked".into());
        }
        let thread = r["thread"]["id"]
            .as_str()
            .ok_or("Native thread identity missing")?
            .to_string();
        if resume.is_some_and(|id| id != thread) {
            return Err("Native resumed a different context; dispatch blocked".into());
        }
        Ok(thread)
    }
    async fn verify_prepared_thread(&mut self, thread: &str) -> Result<(), String> {
        let mcp_started = Instant::now();
        if !self.connected {
            let mut cursor = Value::Null;
            for page in 0..16 {
                let inventory = self
                    .request(
                        "mcpServerStatus/list",
                        json!({"threadId":thread,"cursor":cursor,"limit":100}),
                    )
                    .await?;
                let entries = inventory["data"]
                    .as_array()
                    .ok_or("Native thread MCP inventory missing; dispatch blocked")?;
                for entry in entries {
                    let no_tools = entry
                        .get("tools")
                        .and_then(Value::as_object)
                        .is_some_and(|v| v.is_empty());
                    if !self.connected && (entry["runtimeStatus"] != "disabled" || !no_tools) {
                        return Err(
                            "Native thread exposes an inherited MCP capability; dispatch blocked"
                                .into(),
                        );
                    }
                }
                cursor = inventory.get("nextCursor").cloned().unwrap_or(Value::Null);
                if cursor.is_null() {
                    break;
                }
                if page == 15 {
                    return Err(
                        "Native MCP inventory pagination limit exceeded; dispatch blocked".into(),
                    );
                }
            }
        }
        if self.connected {
            // Full discovery makes native start a temporary copy of every MCP
            // server (~10 s). A retained, unchanged thread keeps its verified
            // inventory and only re-checks the Deck-owned session server.
            let scoped = self.timing.thread_method == "retained"
                && self.verify_retained_session_mcp(thread).await?;
            if !scoped {
                self.verify_session_mcp(thread).await?;
            }
            if self
                .codebase
                .as_ref()
                .is_some_and(|b| b.spec["enabled"] == true)
            {
                self.capability_note = if self.admitted_mcp.contains_key("codebase-memory") {
                    "Managed codebase-memory native transport ready; index freshness remains independently required."
                } else {
                    "Managed codebase-memory unavailable; use exact source read/search fallback. Unrelated conversation can continue."
                }.into();
            }
        }
        let role_started = Instant::now();
        self.verify_role()?;
        self.timing.mcp_local_verify_ms += role_started.elapsed().as_millis() as u64;
        self.timing.mcp_readiness_ms += mcp_started.elapsed().as_millis() as u64;
        Ok(())
    }
}

// Only the effective thread response establishes reasoning. Config and role
// values are requests; a missing/null acknowledgement is deliberately unknown.
pub(super) fn acknowledged_reasoning(
    r: &Value,
    method: &str,
) -> Result<Option<deck2_shared::EffectiveReasoning>, String> {
    let Some(value) = r.get("reasoningEffort").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let effort = value
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 64 && !v.chars().any(char::is_control))
        .ok_or("Invalid native reasoning acknowledgement")?;
    let model = r["model"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or("Reasoning acknowledgement lacks model")?;
    Ok(Some(deck2_shared::EffectiveReasoning {
        model: model.into(),
        effort: effort.into(),
        source: method.into(),
    }))
}
/// Identity of the instruction files native reads when loading a thread
/// (project AGENTS files up the tree and the native home's AGENTS.md). Any
/// change forces a real thread/resume on a retained thread.
fn instruction_files(project: &str) -> io::Result<String> {
    const HASH_BUDGET: u64 = 64 * 1024;
    let mut paths: Vec<PathBuf> = Path::new(project)
        .ancestors()
        .flat_map(|dir| ["AGENTS.md", "AGENTS.override.md"].map(|name| dir.join(name)))
        .collect();
    if let Some(home) = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")))
    {
        paths.push(home.join("AGENTS.md"));
        paths.push(home.join("AGENTS.override.md"));
    }
    let mut remaining = HASH_BUDGET;
    let over_budget = || io::Error::other("Instruction files exceed fingerprint budget");
    paths
        .iter()
        .map(|path| {
            // A special file or an I/O error leaves the instructions unknown.
            // Resume through native in that case without caching its reply.
            let mut file = match OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
            {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok(format!("{}:absent;", path.display()));
                }
                Err(error) => return Err(error),
            };
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::other("Instruction path is not a regular file"));
            }
            if metadata.len() > remaining {
                return Err(over_budget());
            }
            let mut digest = Sha256::new();
            remaining -= io::copy(&mut (&mut file).take(remaining), &mut digest)?;
            // The file can grow after metadata was read. At the boundary,
            // require EOF before accepting the digest.
            if remaining == 0 && file.read(&mut [0])? != 0 {
                return Err(over_budget());
            }
            Ok(format!("{}:{:x};", path.display(), digest.finalize()))
        })
        .collect()
}
