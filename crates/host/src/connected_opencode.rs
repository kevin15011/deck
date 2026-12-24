//! OpenCode 2.x ACP wire boundary for connected sessions. This does not
//! authorize a launch: the host must attest native configuration, persist the
//! invocation, and retain the process/MCP reservation through settlement before
//! using it. No credential discovery, native installation, or provider fallback
//! lives here.
use deck2_shared::MemberAssignment;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
pub(crate) const MAX_FRAME: usize = 1024 * 1024;
pub(crate) const MAX_PROMPT_FRAME: usize = 28 * 1024 * 1024;
pub(crate) const MAX_PERMISSION_IDS: usize = 4096;

pub const SUPPORTED_MAJOR: u64 = 2;
pub const VERSION_FAMILY: &str = "2.x";
pub const PROTOCOL: &str = "acp";
pub const QUALIFICATION: &str = "deck2-opencode-2.x-acp-v1";
pub const INTEGRATION_LEAD: &str = "acp/session-mcp-v1";
pub const INTEGRATION_MEMBER: &str = "acp/session-mcp-member-v1";
pub const ACP_PERMISSION_METHOD: &str = "session/request_permission";
pub const UPGRADE_HINT: &str = "OpenCode 2.x is required; OpenCode 1.x is no longer supported. Upgrade OpenCode to 2.x using your installer (for example `npm install -g @opencode/cli` or `opencode upgrade`), verify with `opencode --version`, and refresh readiness in Deck. Existing conversations are preserved.";

pub fn parse_version(raw: &str) -> Result<semver::Version, String> {
    let trimmed = raw.trim();
    let candidate = trimmed
        .strip_prefix("opencode ")
        .or_else(|| trimmed.strip_prefix("OpenCode "))
        .unwrap_or(trimmed);
    let candidate = candidate.strip_prefix('v').unwrap_or(candidate);
    if candidate.is_empty() || candidate.len() > 64 || candidate.chars().any(char::is_control) {
        return Err(format!("Invalid OpenCode version output. {UPGRADE_HINT}"));
    }
    semver::Version::parse(candidate)
        .map_err(|_| format!("Invalid OpenCode version output. {UPGRADE_HINT}"))
}

pub fn require_v2_version(raw: &str) -> Result<semver::Version, String> {
    let version = parse_version(raw)?;
    if version.major == 1 {
        return Err(format!(
            "Detected OpenCode {version} (1.x). {UPGRADE_HINT}"
        ));
    }
    if version.major != SUPPORTED_MAJOR {
        return Err(format!(
            "Detected unsupported OpenCode {version}. {UPGRADE_HINT}"
        ));
    }
    Ok(version)
}

pub fn supported_version_label(raw: &str) -> bool {
    raw == VERSION_FAMILY || require_v2_version(raw).is_ok()
}

pub(crate) fn token(s: &str, max: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.len() <= max && !s.chars().any(char::is_control)
}

pub(crate) fn valid_opencode_id(s: &str, max: usize) -> bool {
    token(s, max)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

pub(crate) fn valid_wire_id(id: &Value) -> Option<String> {
    match id {
        Value::String(s)
            if token(s, 128)
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.:/".contains(&b)) =>
        {
            Some(s.clone())
        }
        Value::Number(n) if n.as_i64().is_some() || n.as_u64().is_some() => Some(n.to_string()),
        _ => None,
    }
}

fn model_token(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && !s.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '{' | '}' | '[' | ']' | '"' | '\'' | '\\')
        })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub provider: String,
    pub model: String,
    pub variants: Vec<String>,
}
impl Model {
    pub fn id(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }
}

/// Parse OpenCode 2.x plain `provider/model` lines all-or-nothing.
/// Rejects legacy 1.x verbose JSON payloads, blank internal lines, duplicates,
/// whitespace inside identifiers, and trailing log lines.
pub fn parse_models(source: &str) -> Result<Vec<Model>, String> {
    if source.len() > MAX_BODY {
        return Err("opencode-model-output-limit".into());
    }
    if source.trim().is_empty() {
        return Ok(vec![]);
    }
    let mut models = BTreeMap::new();
    for line in source.lines() {
        let id = line.trim_end_matches('\r');
        let (provider, model) = id.split_once('/').ok_or("opencode-model-output-invalid")?;
        if !model_token(id, 512)
            || !model_token(provider, 512)
            || !model_token(model, 512)
            || models.contains_key(id)
            || models.len() >= 10000
        {
            return Err("opencode-model-output-invalid".into());
        }
        models.insert(
            id.to_owned(),
            Model {
                provider: provider.into(),
                model: model.into(),
                variants: Vec::new(),
            },
        );
    }
    Ok(models.into_values().collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub provider: String,
    pub model: String,
    pub variant: Option<String>,
}
pub fn resolve(models: &[Model], assignment: &MemberAssignment) -> Result<Selection, String> {
    if assignment.runner_id != "opencode" {
        return Err("opencode-runner-mismatch".into());
    }
    let legacy = assignment.model_id.strip_prefix("opencode/");
    let matches = models
        .iter()
        .filter(|m| m.id() == assignment.model_id || legacy.is_some_and(|id| m.id() == id))
        .collect::<Vec<_>>();
    let [model] = matches.as_slice() else {
        return Err("opencode-model-unavailable-or-ambiguous".into());
    };
    let variant = assignment.thinking.as_deref().filter(|v| *v != "off");
    if variant.is_some_and(|v| !model.variants.iter().any(|a| a == v)) {
        return Err("opencode-variant-unavailable".into());
    }
    Ok(Selection {
        provider: model.provider.clone(),
        model: model.model.clone(),
        variant: variant.map(str::to_owned),
    })
}

/// Caller-created turn identity persisted before ACP `session/prompt` dispatch.
/// `session` is the native ACP session ID; `message` is Deck's turn ID, kept
/// distinct from the numeric JSON-RPC `session/prompt` request ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invocation {
    pub session: String,
    pub message: String,
    pub agent: String,
}
impl Invocation {
    pub fn validate(&self) -> Result<(), String> {
        if [&self.session, &self.message, &self.agent]
            .iter()
            .any(|s| !valid_opencode_id(s, 256))
        {
            return Err("opencode-invocation-invalid".into());
        }
        Ok(())
    }
    pub fn prompt_blocks(
        &self,
        selection: &Selection,
        blocks: Vec<Value>,
    ) -> Result<Vec<Value>, String> {
        self.validate()?;
        if !token(&selection.provider, 512)
            || !token(&selection.model, 512)
            || blocks.is_empty()
        {
            return Err("opencode-input-invalid".into());
        }
        if let Some(v) = &selection.variant
            && (!token(v, 128) || v == "off")
        {
            return Err("opencode-variant-invalid".into());
        }
        let mut total_image_bytes = 0usize;
        for block in &blocks {
            match block["type"].as_str() {
                Some("text") if block["text"].is_string() => {}
                Some("image") => {
                    use base64::Engine;
                    let mime = block["mimeType"]
                        .as_str()
                        .ok_or("opencode-image-invalid")?;
                    let data = block["data"].as_str().ok_or("opencode-image-invalid")?;
                    if block.as_object().is_none_or(|o| o.len() != 3) {
                        return Err("opencode-image-invalid".into());
                    }
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .map_err(|_| "opencode-image-invalid")?;
                    total_image_bytes = total_image_bytes
                        .checked_add(bytes.len())
                        .ok_or("opencode-input-limit")?;
                    if total_image_bytes > MAX_IMAGE_BYTES {
                        return Err("opencode-input-limit".into());
                    }
                    if crate::images::validate(&bytes)?.mime != mime {
                        return Err("opencode-image-type-mismatch".into());
                    }
                }
                _ => return Err("opencode-input-invalid".into()),
            }
        }
        let encoded = serde_json::to_vec(&json!({
            "sessionId": self.session,
            "prompt": blocks,
        }))
        .map_err(|_| "opencode-input-invalid")?;
        if encoded.len() >= MAX_PROMPT_FRAME {
            return Err("opencode-input-limit".into());
        }
        Ok(blocks)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    MissingSession,
    Authentication,
    Rejected,
    Transport,
    Protocol,
    Timeout,
    InvalidBody,
    BodyLimit,
    Uncorrelated,
    Native,
    AlreadyDispatched,
    Persistence,
}

/// Classify a JSON-RPC 2.0 response for a specific request ID.
pub fn acp_response(message: &Value, expected_id: u64) -> Result<Value, Failure> {
    if message["id"] != expected_id || message.get("method").is_some() {
        return Err(Failure::Uncorrelated);
    }
    if let Some(error) = message.get("error") {
        let code = error["code"].as_i64();
        let has_result = message.get("result").is_some();
        let text = error["message"].as_str().unwrap_or("").to_ascii_lowercase();
        return Err(
            if code == Some(-32000)
                || text.contains("authenticat")
                || text.contains("sign in")
                || text.contains("log in")
            {
                Failure::Authentication
            } else if !has_result && code == Some(-32602) && text.contains("session not found") {
                Failure::MissingSession
            } else {
                Failure::Rejected
            },
        );
    }
    message.get("result").cloned().ok_or(Failure::Protocol)
}

/// OpenCode 2.x advertises live steering via top-level `initialize`
/// `result._meta.steering.supported == true`.
pub(crate) fn steering_supported(initialize_result: &Value) -> bool {
    initialize_result["_meta"]["steering"]["supported"].as_bool() == Some(true)
}

/// Format a queued Lead text input for `_session/steering`. Prefixing with the
/// host reference keeps user text starting with `/` from triggering slash commands.
pub(crate) fn steering_prompt_text(
    input: &deck2_shared::SteeringReceipt,
    owner_attempt: &str,
) -> String {
    let source_id = input
        .queued_source
        .as_ref()
        .map(|s| s.id.as_str())
        .unwrap_or(input.command.id.as_str());
    let source_attempt = input
        .queued_source
        .as_ref()
        .map(|s| s.attempt.as_str())
        .unwrap_or(owner_attempt);
    format!(
        "Current host input reference: promptId={} steeringId={} task attempt={}. This is genuine user input. Only genuine admitted user input is decision evidence.\nCurrent input: {}",
        source_id, input.command.id, source_attempt, input.command.text,
    )
}

/// Classify a correlated JSON-RPC 2.0 response for `_session/steering`.
/// Only exact `result.outcome == "injected"` confirms OpenCode inbox acceptance.
/// Definite non-delivery (`promptRequired`, `noRunningTurn`, `-32601`, `-32602`)
/// returns `Rejected`; anything lost, malformed, or ambiguous returns `Uncertain`.
pub(crate) fn steering_reply_state(
    message: &Value,
    expected_id: u64,
    expected_session: &str,
) -> deck2_shared::SteeringState {
    use deck2_shared::SteeringState;
    if message["jsonrpc"] != "2.0"
        || message["id"] != expected_id
        || message.get("method").is_some()
    {
        return SteeringState::Uncertain;
    }
    match (message.get("result"), message.get("error")) {
        (Some(result), None) => {
            if let Some(sid) = result.get("sessionId")
                && sid.as_str() != Some(expected_session)
            {
                return SteeringState::Uncertain;
            }
            match result["outcome"].as_str() {
                Some("injected") => SteeringState::Accepted,
                Some("promptRequired" | "noRunningTurn") => SteeringState::Rejected,
                _ => SteeringState::Uncertain,
            }
        }
        (None, Some(error)) if error["message"].is_string()
            && matches!(error["code"].as_i64(), Some(-32601 | -32602)) => {
            SteeringState::Rejected
        }
        _ => SteeringState::Uncertain,
    }
}

/// One owned ACP `session/prompt`. Dispatch becomes irreversible before writing
/// to stdio; cancellation, a lost response, or an uncertain acknowledgment can
/// never retry it.
pub struct Turn {
    invocation: Invocation,
    dispatched: bool,
    closed: bool,
    prompt_request_id: Option<u64>,
    seen_requests: BTreeSet<String>,
    seen_tool_calls: BTreeSet<String>,
}
pub struct PromptDispatch {
    pub session: String,
    pub blocks: Vec<Value>,
}
impl Turn {
    pub fn new(invocation: Invocation) -> Result<Self, String> {
        invocation.validate()?;
        Ok(Self {
            invocation,
            dispatched: false,
            closed: false,
            prompt_request_id: None,
            seen_requests: BTreeSet::new(),
            seen_tool_calls: BTreeSet::new(),
        })
    }
    pub fn close(&mut self) {
        self.closed = true;
    }
    pub fn claim(
        &mut self,
        selection: &Selection,
        blocks: Vec<Value>,
        persist: impl FnOnce(&Invocation) -> Result<(), String>,
    ) -> Result<PromptDispatch, Failure> {
        if self.closed || self.dispatched {
            return Err(Failure::AlreadyDispatched);
        }
        let blocks = self
            .invocation
            .prompt_blocks(selection, blocks)
            .map_err(|_| Failure::InvalidBody)?;
        persist(&self.invocation).map_err(|_| Failure::Persistence)?;
        self.dispatched = true;
        Ok(PromptDispatch {
            session: self.invocation.session.clone(),
            blocks,
        })
    }
    pub fn record_request_id(&mut self, request_id: u64) -> Result<(), Failure> {
        if !self.dispatched || self.prompt_request_id.is_some() {
            return Err(Failure::AlreadyDispatched);
        }
        self.prompt_request_id = Some(request_id);
        Ok(())
    }
    pub fn prompt_request_id(&self) -> Option<u64> {
        self.prompt_request_id
    }
    /// One `session/prompt` has one terminal response. Even an invalid or
    /// foreign response ends this turn's authority so old permission requests
    /// can never survive past it.
    pub fn finish_response(&mut self, message: &Value) -> Result<String, Failure> {
        if self.closed || !self.dispatched {
            return Err(Failure::Uncorrelated);
        }
        let Some(expected) = self.prompt_request_id else {
            self.close();
            return Err(Failure::Uncorrelated);
        };
        self.close();
        let result = acp_response(message, expected)?;
        let reason = result["stopReason"]
            .as_str()
            .filter(|s| token(s, 64))
            .ok_or(Failure::Protocol)?;
        Ok(reason.to_owned())
    }
    pub fn accept_update(&self, message: &Value) -> bool {
        !self.closed
            && self.dispatched
            && message.get("id").is_none()
            && message["method"] == "session/update"
            && message["params"]["sessionId"] == self.invocation.session
    }
    /// Fail closed at the bound: evicting old IDs would let replayed requests
    /// acquire fresh authority.
    pub fn admit_wire_id(&mut self, key: &str) -> bool {
        self.seen_requests.len() < MAX_PERMISSION_IDS && self.seen_requests.insert(key.to_owned())
    }
    pub fn admit_tool_call_id(&mut self, id: &str) -> bool {
        self.seen_tool_calls.len() < MAX_PERMISSION_IDS
            && self.seen_tool_calls.insert(id.to_owned())
    }
}

/// Return the unique valid `allow_once` optionId in an ACP permission request.
/// Rejects missing, invalid, duplicate `optionId`, or multiple `allow_once` options.
pub(crate) fn unique_allow_once_id(options: &Value) -> Option<&str> {
    let options = options.as_array()?;
    let mut matches = options.iter().filter(|option| option["kind"] == "allow_once");
    let option = match (matches.next(), matches.next()) {
        (Some(option), None) => option,
        _ => return None,
    };
    let id = option["optionId"].as_str().filter(|id| {
        token(id, 128)
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.:/".contains(&b))
    })?;
    (options.iter().filter(|opt| opt["optionId"] == id).count() == 1).then_some(id)
}

/// Select an ACP permission option only when its `optionId` is unique in this
/// request. Never promote session consent to `allow_always`.
pub fn acp_permission_outcome(options: &Value, allow: bool) -> Value {
    let selected = if allow {
        unique_allow_once_id(options)
    } else {
        let options = options.as_array().map(Vec::as_slice).unwrap_or_default();
        options
            .iter()
            .find(|option| option["kind"] == "reject_once")
            .and_then(|option| {
                option["optionId"].as_str().filter(|id| {
                    token(id, 128)
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-.:/".contains(&b))
                })
            })
            .filter(|id| {
                options
                    .iter()
                    .filter(|option| option["optionId"] == *id)
                    .count()
                    == 1
            })
    };
    match selected {
        Some(id) => json!({"outcome":{"outcome":"selected","optionId":id}}),
        None => json!({"outcome":{"outcome":"cancelled"}}),
    }
}

#[cfg(test)]
mod tests;

pub(crate) mod execution;
pub(crate) mod reuse;
pub(crate) mod runtime;
pub(crate) mod source;

/// Only OpenCode 2.x ACP connected admissions are valid for new execution.
pub(crate) fn admitted(s: &deck2_shared::AdmissionSnapshot) -> bool {
    s.session_contract.is_some()
        && s.native.as_ref().is_some_and(|n| {
            n.runner == deck2_shared::NativeRunner::Opencode
                && n.protocol == PROTOCOL
                && supported_version_label(&n.version)
                && n.executable.qualification == QUALIFICATION
                && n.executable.ownership == "external_unknown"
                && n.executable.catalog.is_none()
                && n.executable.model.is_none()
                && s.runner.as_ref() == Some(&n.executable)
                && crate::native_identity::validate_binding(n).is_ok()
        })
}

#[cfg(test)]
mod composed_tests;

/// Resolve the normalized public inventory using this integration's model IDs.
pub(crate) fn resolve_public_model(
    models: &Value,
    a: &MemberAssignment,
) -> Result<(String, Option<String>), String> {
    let inventory = models
        .as_array()
        .ok_or("Model inventory missing")?
        .iter()
        .map(|m| {
            let id = m["modelId"].as_str().ok_or("Invalid model ID")?;
            let (provider, model) = id.split_once('/').ok_or("Invalid provider/model ID")?;
            Ok(crate::connected_opencode::Model {
                provider: provider.into(),
                model: model.into(),
                variants: m["thinkingLevels"]
                    .as_array()
                    .ok_or("Variant inventory missing")?
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let selected = crate::connected_opencode::resolve(&inventory, a)?;
    Ok((format!("{}/{}", selected.provider, selected.model), selected.variant))
}
