//! Ordinary native process owner. The caller retains the bridge and reservation
//! until this process group is drained; HTTP failures never retry an input.
use super::*;
use std::path::Path;
use std::process::Stdio;
use tokio::process::Child;
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, BufReader}, process::Command};

pub const HELPER_LIMITS: &str = "Deck-managed CBM freshness and RTK automatic rewriting are not qualified on this OpenCode route. Use exact native source tools and ordinary commands. Personal native integrations remain under their native policy; do not claim managed helper availability.";

pub struct Process {
    child: Child,
    pid: u32,
    pub client: Client,
    pub events: tokio::sync::mpsc::Receiver<Result<Value, String>>,
    reader: tokio::task::JoinHandle<()>,
    output: tokio::task::JoinHandle<()>,
    drained: bool,
    pub permissions: Vec<Value>,
    reservation: Option<std::fs::File>,
    tool_runtime: Option<tempfile::TempDir>,
}
impl Drop for Process {
    fn drop(&mut self) {
        if !self.drained {
            // If settlement is uncertain, keep the rendezvous with the storage
            // reservation instead of deleting files a descendant may still use.
            if let Some(dir)=self.tool_runtime.take(){let _=dir.keep();}
            unsafe {
                libc::kill(-(self.pid as i32), libc::SIGKILL);
            }
        }
        self.reader.abort();
        self.output.abort();
    }
}
fn fail(_: Failure) -> String {
    "OpenCode native transport failed; dispatch acknowledgment/effect may be uncertain".into()
}
impl Process {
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
        let version = crate::native::command_probe(binary, &["--version"]).await?;
        if String::from_utf8_lossy(&version).trim() != "1.19.1" {
            return Err("Unsupported ordinary OpenCode version; requires 1.19.1".into());
        }
        let scope = std::env::temp_dir().join(format!("deck2-opencode-scopes-{}", unsafe {
            libc::geteuid()
        }));
        let reservation = crate::managed_tools::Directory::open_root(&scope)?
            .lock_mode(storage, false)
            .map_err(|_| "Another Deck attempt owns this OpenCode storage")?;
        let password = crate::server::secret();
        let mut cmd = Command::new(binary);
        cmd.args(["serve", "--hostname", "127.0.0.1", "--port", "0"])
            .current_dir(project)
            .env("OPENCODE_CONFIG_CONTENT", config.to_string())
            .env("OPENCODE_SERVER_PASSWORD", &password)
            .env("OPENCODE_SERVER_USERNAME", "opencode")
            .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if !trusted {
            cmd.env("OPENCODE_DISABLE_PROJECT_CONFIG", "true")
                .env("OPENCODE_DISABLE_EXTERNAL_SKILLS", "true");
        }
        source::isolate_legacy_profile(&mut cmd, tool_runtime.path(), Path::new(project), trusted, context.omit)?;
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("DECK_SESSION_START_") {
                cmd.env_remove(k);
            }
        }
        crate::platform::child::own(cmd.as_std_mut(), libc::SIGKILL)
            .map_err(|_| "Cannot establish native ownership")?;
        let mut child = crate::platform::child::spawn_async(&mut cmd)
            .map_err(|_| "Cannot start OpenCode")?;
        let pid = child.id().ok_or("Native process identity unavailable")?;
        // Own cleanup before any fallible handshake, including source tracking.
        let (tx, events) = tokio::sync::mpsc::channel(128);
        let mut lines = BufReader::new(
            child
                .stdout
                .take()
                .ok_or("Native stdout unavailable")?
                .take(65537),
        )
        .lines();
        let empty = Client::new(
            std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 1),
            password.clone(),
        )
        .map_err(fail)?;
        let mut process = Self {
            child,
            pid,
            client: empty,
            events,
            reader: tokio::spawn(async {}),
            output: tokio::spawn(async {}),
            drained: false,
            permissions: vec![],
            reservation: Some(reservation),
            tool_runtime: Some(tool_runtime),
        };
        let prepared: Result<(), String> = async {
            track(pid)?;
            let endpoint = tokio::time::timeout(Duration::from_secs(15), async {
                let mut bytes = 0;
                loop {
                    let line = lines
                        .next_line()
                        .await
                        .map_err(|_| "Native startup pipe failed")?
                        .ok_or("Native startup ended")?;
                    bytes += line.len();
                    if bytes > 65536 {
                        return Err("Native startup output limit".to_string());
                    }
                    if let Some(url) = line
                        .split_whitespace()
                        .find(|s| s.starts_with("http://127.0.0.1:"))
                    {
                        return url
                            .trim_end_matches('/')
                            .strip_prefix("http://")
                            .ok_or("Native endpoint invalid".to_string())?
                            .parse::<std::net::SocketAddrV4>()
                            .map_err(|_| "Native endpoint invalid".into());
                    }
                }
            })
            .await
            .map_err(|_| "Native startup timed out")??;
            process.client = Client::new(endpoint, password).map_err(fail)?;
            let health = process
                .client
                .request(reqwest::Method::GET, "/global/health", None)
                .await
                .map_err(fail)?;
            if health["healthy"] != true {
                return Err("OpenCode health attestation failed".into());
            }
            process.output = tokio::spawn(async move {
                let mut output = lines.into_inner().into_inner().into_inner();
                let _ = tokio::io::copy(&mut output, &mut tokio::io::sink()).await;
            });
            let subscription = process
                .client
                .client
                .get(format!("{}/event", process.client.base))
                .basic_auth("opencode", Some(&process.client.password))
                .send();
            let response = tokio::time::timeout(Duration::from_secs(600), subscription)
                .await
                .map_err(|_| "Native event subscription timed out")?
                .map_err(|_| "Native events unavailable")?;
            if !response.status().is_success() {
                return Err("Native event authentication failed".into());
            }
            process.reader = tokio::spawn(async move {
                use futures_util::StreamExt;
                let mut stream = response.bytes_stream();
                let mut buffer = Vec::new();
                let mut data = String::new();
                while let Some(chunk) = stream.next().await {
                    let chunk = match chunk {
                        Ok(c) => c,
                        Err(_) => {
                            let _ = tx.send(Err("Native event connection ended".into())).await;
                            return;
                        }
                    };
                    buffer.extend_from_slice(&chunk);
                    if buffer.len() > 2 * MAX_EVENT {
                        let _ = tx.send(Err("Native event buffer limit".into())).await;
                        return;
                    }
                    while let Some(at) = buffer.iter().position(|b| *b == b'\n') {
                        let line = buffer.drain(..=at).collect::<Vec<_>>();
                        let line = match std::str::from_utf8(&line) {
                            Ok(s) => s.trim_end_matches(['\r', '\n']),
                            Err(_) => {
                                let _ = tx.send(Err("Native event encoding invalid".into())).await;
                                return;
                            }
                        };
                        if line.is_empty() {
                            if !data.is_empty() {
                                let event = serde_json::from_str(&data)
                                    .map_err(|_| "Native event JSON invalid".into());
                                if tx.send(event).await.is_err() {
                                    return;
                                }
                                data.clear();
                            }
                        } else if let Some(value) = line.strip_prefix("data:") {
                            if !data.is_empty() {
                                data.push('\n');
                            }
                            data.push_str(value.strip_prefix(' ').unwrap_or(value));
                            if data.len() > MAX_EVENT {
                                let _ = tx.send(Err("Native event size limit".into())).await;
                                return;
                            }
                        }
                    }
                }
                let _ = tx.send(Err("Native event stream ended".into())).await;
            });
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
            tokio::time::timeout(Duration::from_secs(3), self.child.wait())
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
            if let Some(dir)=self.tool_runtime.take(){dir.close().map_err(|_|"Tool runtime cleanup failed")?;}
        }
        self.reader.abort();
        self.output.abort();
        result
    }
    pub async fn attest(
        &mut self,
        config: &Value,
        agent: &str,
        trusted: bool,
        yolo: bool,
        context: &source::context_mode::Launch,
    ) -> Result<(), String> {
        let actual = self
            .client
            .request(reqwest::Method::GET, "/config", None)
            .await
            .map_err(fail)?;
        if actual["mcp"]["deck"] != config["mcp"]["deck"]
            || actual["share"] != "disabled"
            || actual["autoupdate"] != false
        {
            return Err("OpenCode effective configuration mismatch".into());
        }
        for plugin in config["plugin"].as_array().into_iter().flatten() {
            if !actual["plugin"]
                .as_array()
                .is_some_and(|a| a.contains(plugin))
            {
                return Err("OpenCode native plugin attestation failed".into());
            }
        }
        for path in config["skills"]["paths"].as_array().into_iter().flatten() {
            if !actual["skills"]["paths"]
                .as_array()
                .is_some_and(|a| a.contains(path))
            {
                return Err("Native global skills unavailable".into());
            }
        }
        // The effective endpoint is part of launch policy. Server health and
        // experimental tool discovery are not required to send a prompt.
        let mut declarations = source::context_mode::ContextModeDeclarations::default();
        declarations.observe(&actual);
        if declarations.conflict()
            || (context.omit && (!declarations.plugins.is_empty() || !declarations.servers.is_empty()))
        {
            return Err("OpenCode could not isolate conflicting or excluded Context Mode registrations".into());
        }
        let agents = self
            .client
            .request(reqwest::Method::GET, "/agent", None)
            .await
            .map_err(fail)?;
        let selected = agents
            .as_array()
            .and_then(|a| a.iter().find(|v| v["name"] == agent))
            .ok_or("OpenCode selected agent missing")?;
        if selected["prompt"] != config["agent"][agent]["prompt"] {
            return Err("OpenCode selected agent policy mismatch".into());
        }
        let rules = selected["permission"]
            .as_array()
            .ok_or("Native agent permission inventory missing")?;
        if rules.len() > 4096
            || rules.iter().any(|r| {
                !r["permission"].is_string()
                    || !r["pattern"].is_string()
                    || !matches!(r["action"].as_str(), Some("allow" | "deny" | "ask"))
            })
        {
            return Err("Native permission inventory invalid".into());
        }
        self.permissions = session_permissions(rules, agent, trusted, yolo);
        Ok(())
    }
    pub async fn session(&self, resume: Option<&str>, project: &str) -> Result<String, String> {
        if let Some(id) = resume {
            let v = self.client.lookup(id).await.map_err(|e| {
                if e == Failure::MissingSession {
                    "native-session-not-found".into()
                } else {
                    fail(e)
                }
            })?;
            if v["directory"] != project {
                return Err("OpenCode native session belongs to another project".into());
            }
            self.client
                .request(
                    reqwest::Method::PATCH,
                    &format!("/session/{id}"),
                    Some(json!({"permission":self.permissions})),
                )
                .await
                .map_err(fail)?;
            return Ok(id.into());
        }
        let v = self
            .client
            .request(
                reqwest::Method::POST,
                "/session",
                Some(json!({"title":"Deck","permission":self.permissions})),
            )
            .await
            .map_err(fail)?;
        let id = v["id"].as_str().ok_or("Native session identity missing")?;
        Invocation {
            session: id.into(),
            message: "validation".into(),
            agent: "validation".into(),
        }
        .validate()?;
        if v["directory"] != project {
            return Err("OpenCode native session project mismatch".into());
        }
        Ok(id.into())
    }
    pub async fn abort(&self, session: &str) {
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            self.client.request(
                reqwest::Method::POST,
                &format!("/session/{session}/abort"),
                Some(json!({})),
            ),
        )
        .await;
    }
}

// Exact operations served by the authenticated Deck bridge.
const MEMBER_READS: [&str; 6] = [
    "deck_deck_session_history",
    "deck_deck_task_result",
    "deck_deck_project_inspect",
    "deck_deck_git_inspect",
    "deck_deck_skill_search",
    "deck_deck_skill_load",
];

// Compose the policy only after OpenCode has loaded its files and plugins.
// The same policy is sent on both session creation and native resume.
fn session_permissions(rules: &[Value], agent: &str, trusted: bool, yolo: bool) -> Vec<Value> {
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
                    if tool == "bash" && selected["action"] == "allow" {
                        selected["action"] = json!("ask");
                    }
                    permissions.push(selected);
                }
            }
        }
    }
    if trusted && agent != "lead" {
        for key in MEMBER_READS {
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
    permissions.push(json!({"permission":"task","pattern":"*","action":"deny"}));
    permissions
}

fn role_permissions(config: &Value, member: &str, trusted: bool) -> Value {
    let readonly = matches!(member, "investigate" | "quality");
    let mut permissions = json!({"task":"deny"});
    if readonly {
        // The session allowlist above denies all other operations. Keep native
        // wildcards visible for attestation instead of replacing them here.
        permissions = if trusted {
            json!({"task":"deny","edit":"deny"})
        } else {
            json!({"*":"deny","read":"allow","glob":"allow","grep":"allow","list":"allow"})
        };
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
    bridge: &Value,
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
    let remote = json!({"type":"remote","url":bridge["url"],"headers":bridge["http_headers"],"oauth":false,"enabled":true});
    if let Some(policy) = config.get_mut("permission") {
        preserve_default(policy);
    }
    if let Some(policy) = config.get_mut("agent").and_then(|a| a.get_mut(member))
        .and_then(|a| a.get_mut("permission")) {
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
        "{}\n\n{}{personality}\n\n{HELPER_LIMITS}",
        role.instructions,
        crate::session_contract::POLICY
    );
    source::merge(
        &mut config,
        json!({"share":"disabled","autoupdate":false,"mcp":{"deck":remote},"agent":{member:{"mode":"primary","prompt":instructions,"permission":permissions}},"permission":{"task":"deny"}}),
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
    async fn opencode_failed_start_before_spawn_releases_tool_runtime(){
        let fixture=tempfile::tempdir().unwrap();
        let runtime=tempfile::Builder::new().prefix("d2oc-tool-").tempdir_in("/tmp").unwrap();
        let path=runtime.path().to_owned();
        let result=Process::start(&fixture.path().join("missing"),fixture.path().to_str().unwrap(),json!({}),false,&source::context_mode::Launch::default(),"unused",runtime,|_|Ok(())).await;
        assert!(result.is_err());
        assert!(!path.exists(),"pre-spawn refusal leaked {}",path.display());
    }
}

#[cfg(test)]
mod member_permissions {
    use super::*;

    #[test]
    fn yolo_member_shell_routes_through_host_without_overriding_denials() {
        let rules = [
            json!({"permission":"*","pattern":"*","action":"allow"}),
            json!({"permission":"bash","pattern":"protected*","action":"deny"}),
        ];
        for role in ["investigate", "quality", "apply-fast", "apply-deep", "architect"] {
            let policy = session_permissions(&rules, role, true, true);
            let action = |command| policy.iter().rev().find(|r| {
                super::super::execution::glob(r["permission"].as_str().unwrap(), "bash")
                    && super::super::execution::glob(r["pattern"].as_str().unwrap(), command)
            }).unwrap()["action"].as_str().unwrap();
            assert_eq!(action("protected-file"), "deny");
            assert_eq!(action("git clean -fd"), "ask", "{role}");
        }
    }

    // Evaluate the same last-match policy as a resumed or new session.
    #[test]
    fn effective_inspection_respects_native_file_policy() {
        let key = "deck_deck_project_inspect";
        for role in ["quality", "investigate", "apply-deep"] {
            let defaults = role_permissions(&json!({}), role, true);
            for (pattern, action) in [("deck_*", "deny"), (key, "ask"), ("*", "deny"), ("other", "deny")] {
                let mut rules = vec![json!({"permission":pattern,"pattern":"*","action":action})];
                for (name, action) in defaults.as_object().unwrap() {
                    rules.push(json!({"permission":name,"pattern":"*","action":action}));
                }
                let session = session_permissions(&rules, role, true, false);
                let effective = |name| session.iter().rev().find(|rule|
                    super::super::execution::glob(rule["permission"].as_str().unwrap(), name)
                ).unwrap()["action"].as_str().unwrap();
                assert_eq!(effective(key), if pattern == "other" { "allow" } else { action }, "{role} {pattern}");
                if role != "apply-deep" {
                    assert_eq!(effective("bash"), if pattern == "*" { "deny" } else { "ask" });
                    assert_eq!(effective("edit"), "deny");
                }
            }
        }
    }

    // Deck must not prompt for trusted inspection or relax a native restriction.
    #[test]
    fn trusted_inspection_survives_readonly_default_but_respects_native_limits() {
        let key = "deck_deck_project_inspect";
        for role in ["investigate", "quality", "apply-fast"] {
            let mut policy = json!("deny");
            preserve_default(&mut policy);
            source::merge(&mut policy, role_permissions(&json!({}), role, true));
            assert_eq!(policy["*"], "deny");
            for trusted in [true, false] {
                let policy = session_permissions(&[], role, trusted, false);
                let allowed = |tool: &str| policy.iter().any(|r| r["permission"] == tool && r["action"] == "allow");
                assert_eq!(allowed(key), trusted);
                assert_eq!(allowed("deck_deck_git_inspect"), trusted);
                assert!(!allowed("bash"));
                if role != "apply-fast" {
                    let bash = policy.iter().rev().find(|r| matches!(r["permission"].as_str(), Some("*" | "bash"))).unwrap();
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
        let bridge = json!({"url": "http://127.0.0.1:0/mcp", "http_headers": {}});
        let context = source::context_mode::Launch::default();
        let mut lead_prompts = std::collections::BTreeSet::new();
        let mut member_prompts = std::collections::BTreeSet::new();
        for mode in [Mode::Teacher, Mode::Pragmatic, Mode::ExtremeSaver] {
            apply_for_test(&store, mode);
            let lead_cfg = launch_config(&lead_role, "lead", &bridge, true, false, &context).unwrap();
            let member_cfg = launch_config(&member_role, "apply-deep", &bridge, true, false, &context).unwrap();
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
}
