use crate::server::App;
use deck2_shared::{Decision, DecisionResponse, DecisionState, FileEffect, Phase};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::sync::watch;
use super::Native;
use super::lifecycle::lifecycle_call;
use super::startup::NativeRunModes;

pub(super) struct NativeTurn<'a> {
    pub(super) app: &'a App,
    pub(super) id: &'a str,
    pub(super) receipt: &'a deck2_shared::Receipt,
    pub(super) modes: NativeRunModes,
    pub(super) generation: &'a str,
    pub(super) thread: &'a str,
    pub(super) turn_id: &'a str,
    pub(super) can_steer: bool,
}

type PendingSteering = (String, deck2_shared::SteeringCommand, tokio::time::Instant);

const QUEUE_HINT_RPC_PREFIX: &str = "deck-queue-hint-";
const QUEUE_HINT_TEXT: &str = "Host notice. Work is queued behind this turn. This is no new user request or permission. Preserve the current request and finish work that depends on this turn. If only waiting for delegated results, yield promptly so Deck can deliver them. Do not poll, abandon unfinished work or claim it is complete.";
const QUEUE_HINT_GRACE: Duration = Duration::from_secs(10);

fn queue_hint_wire(thread: &str, turn_id: &str) -> Value {
    json!({
        "id": format!("{QUEUE_HINT_RPC_PREFIX}{}", uuid::Uuid::new_v4()),
        "method": "turn/steer",
        "params": {
            "threadId": thread,
            "expectedTurnId": turn_id,
            "clientUserMessageId": uuid::Uuid::new_v4().to_string(),
            "input": [{"type": "text", "text": QUEUE_HINT_TEXT}],
        },
    })
}

struct TurnControls {
    cancelling: bool,
    steering: Option<PendingSteering>,
    next_hint_check: Option<tokio::time::Instant>,
    revoked_replies: std::collections::HashSet<String>,
}

impl Default for TurnControls {
    fn default() -> Self {
        Self {
            cancelling: false,
            steering: None,
            next_hint_check: Some(tokio::time::Instant::now() + QUEUE_HINT_GRACE),
            revoked_replies: Default::default(),
        }
    }
}

#[derive(Default)]
struct FileProposals {
    items: std::collections::HashMap<String, Value>,
    scoped: std::collections::HashSet<String>,
}

struct TurnOutput {
    deferred: Option<Result<Value, String>>,
    written: usize,
    first_delta: bool,
    new_message: bool,
    message_kind: deck2_shared::MessageKind,
    last_unphased: bool,
}

#[derive(Debug)]
enum ControlError {
    Delivery(String),
    Other(String),
}

impl From<String> for ControlError {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl From<&str> for ControlError {
    fn from(error: &str) -> Self {
        error.to_owned().into()
    }
}

async fn write_control(native: &mut Native, value: Value) -> Result<(), ControlError> {
    native.write(value).await.map_err(ControlError::Delivery)
}

fn record_decision_delivery(receipt: &mut deck2_shared::Receipt, id: &str) {
    if let Some(d) = receipt
        .decisions
        .iter_mut()
        .find(|d| d.id == id && d.state == DecisionState::Dispatching)
    {
        d.state = DecisionState::Delivered;
        d.delivered_ms = Some(crate::now());
        d.detail = "Response sent once; effect outcome not yet observed".into();
    }
}

impl NativeTurn<'_> {
    pub(super) async fn receive(
        &self,
        native: &mut Native,
        bridge: Option<&crate::session_mcp::Bridge>,
        attempt: &str,
        written: usize,
        retain: bool,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<bool, String> {
        let Self {
            app,
            id,
            thread,
            turn_id,
            ..
        } = *self;
        let cancellation_timeout = tokio::time::sleep(Duration::from_secs(10));
        tokio::pin!(cancellation_timeout);
        let mut controls = tokio::time::interval(Duration::from_millis(100));
        controls.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut control = TurnControls::default();
        let mut proposals = FileProposals::default();
        let current = app.receipt(id)?;
        let mut provider_retry = current.context.provider_retry;
        let mut failure_notice = None;
        let mut first_activity_ms = current.first_activity_ms;
        let mut output = TurnOutput {
            deferred: None,
            written,
            first_delta: true,
            new_message: true,
            message_kind: deck2_shared::MessageKind::Progress,
            last_unphased: false,
        };
        let mut interrupted = false;
        loop {
            // A retired mailbox may still contain accepted output. Drain it
            // without dispatching controls or releasing a permission.
            let fault = native.shared.as_ref().and_then(|p| p.route_failure(&native.route));
            let draining = fault.is_some();
            if let Some(cause) = fault
                && !interrupted && native.shared.as_ref().is_some_and(|p| p.alive())
            {
                interrupted = true;
                // Keep draining accepted frames even if the writer died.
                // Retirement rechecks the lease and confirms settlement.
                if native.interrupt_faulted_turn(thread, turn_id, &cause).await.is_err() {
                    eprintln!("Native route interrupt pending settlement");
                }
            }
            let mut value = tokio::select! {
                result = async {
                    match output.deferred.take() {
                        Some(event) => event,
                        None => native.read().await,
                    }
                } => result?,
                _ = controls.tick(), if !draining => {
                    if let Err(error) = self.poll_controls(native, cancel, &mut control, cancellation_timeout.as_mut()).await {
                        return Err(output.after_control_error(self, native, error).await);
                    }
                    continue;
                },
                Ok(()) = async { cancel.wait_for(|stop| *stop).await.map(drop) }, if !control.cancelling && !draining => {
                    if self.modes.connected && !app.receipt(id)?.cancel_requested
                        && (app.shutdown_requested.load(std::sync::atomic::Ordering::SeqCst) || !app.persistence_available())
                    {
                        return Err("Host interrupted native execution. Awaiting settlement".into());
                    }
                    app.store.lock().unwrap().cancel_tasks(id)?;
                    control.cancelling = true;
                    cancellation_timeout.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(10));
                    app.change(id, |r| {
                        r.cancel_requested = true;
                        crate::decisions::invalidate(r, "Attempt cancelled");
                        r.phase = Phase::Cancelling;
                        r.detail = "Cancellation requested; awaiting native settlement".into();
                    })?;
                    // Do not consume notifications in request(): cancellation can race completion.
                    native.next += 1;
                    let command = json!({
                        "id":native.next,"method":"turn/interrupt","params":{"threadId":thread,"turnId":turn_id}
                    });
                    if let Err(error) = write_control(native, command).await {
                        return Err(output.after_control_error(self, native, error).await);
                    }
                    continue;
                },
                _ = &mut cancellation_timeout, if control.cancelling && !draining => {
                    if native.shared.is_some() {
                        return Err("Native cancellation timed out. Awaiting thread retirement".into());
                    }
                    // Forced restart checks the recorded process group after
                    // the worker releases its active receipt.
                    native.terminate().await.map_err(|error| format!(
                        "Native cancellation timed out. Process settlement and outcome remain uncertain: {error}"
                    ))?;
                    return Err("Native cancellation timed out. Process group terminated; outcome remains uncertain. Inspect before recovery.".into());
                },
            };
            if value.get("method").is_none()
                && value["id"]
                    .as_str()
                    .is_some_and(|rpc| rpc.starts_with(QUEUE_HINT_RPC_PREFIX))
            {
                // Internal wake-up hints are best-effort; negative or late acks
                // never fail the active turn or interact with explicit steering.
                continue;
            }
            if value.get("method").is_none()
                && control
                    .steering
                    .as_ref()
                    .is_some_and(|(rpc, _, _)| value["id"].as_str() == Some(rpc.as_str()))
            {
                let (_, command, _) = control.steering.take().unwrap();
                crate::steering::resolve(app, id, &command, Some(&value))?;
                continue;
            }
            let method = value["method"].as_str().unwrap_or("");
            let p = &value["params"];
            let request = value.get("id").is_some() && value.get("method").is_some();
            if self.is_settled_event(method, p, request)? {
                // Codex releases settled-turn requests. Do not reply on an ID
                // that could now belong to the current turn.
                continue;
            }
            if request {
                if native.shared.as_ref().is_some_and(|p| p.route_failure(&native.route).is_some()) {
                    // Only the still-owned request may receive a denial.
                    // Never resolve a decision or reuse a settled RPC ID.
                    if p["threadId"] == thread && p["turnId"] == turn_id
                        && native.shared.as_ref().is_some_and(|p| p.alive())
                        && native.deny_faulted_request(&value["id"]).await.is_err()
                    {
                        eprintln!("Native request denial pending settlement");
                    }
                    continue;
                }
                if let Err(error) = self
                    .handle_request(native, value, bridge, &mut proposals, control.cancelling, cancel)
                    .await
                {
                    return Err(output.after_control_error(self, native, error).await);
                }
                continue;
            }
            if !self.notification_for_turn(native, method, p)? {
                continue;
            }
            // Informational notifications may omit IDs. Only an exact match can
            // supply evidence for this turn, and never settle it by itself.
            if method == "error" && p["threadId"] == thread && p["turnId"] == turn_id
                && p["willRetry"] == false
            {
                failure_notice = failure_cause(&p["error"]);
            }
            output.batch_delta(native, thread, turn_id, &mut value, false).await;
            app.observe_quota(&value)?;
            if !control.cancelling
                && let Some(next) = crate::codex_protocol::provider_retry_event(&value, thread, turn_id)
                && (provider_retry != next || next.is_none() && first_activity_ms.is_none())
            {
                if next.is_none() {
                    first_activity_ms.get_or_insert_with(crate::now);
                }
                app.change(id, |r| {
                    if r.phase == Phase::Running && !r.cancel_requested && r.attempt == attempt {
                        r.context.provider_retry.clone_from(&next);
                        r.first_activity_ms = first_activity_ms;
                    }
                })?;
                provider_retry = next;
            }
            if crate::observations::handles(&value) {
                if !control.cancelling {
                    app.change(id, |r| {
                        crate::observations::observe(
                            &mut r.context,
                            &value,
                            thread,
                            turn_id,
                            &r.attempt,
                            r.model.as_deref(),
                        )
                    })?;
                }
                continue;
            }
            if value["method"] != "item/agentMessage/delta" && crate::observations::advances(&value)
            {
                app.change(id, |r| {
                    crate::observations::observe(
                        &mut r.context,
                        &value,
                        thread,
                        turn_id,
                        &r.attempt,
                        r.model.as_deref(),
                    )
                })?;
            }
            let method = value["method"].as_str().unwrap_or("");
            let p = &value["params"];
            if matches!(method, "item/started" | "item/completed") {
                app.record_activity(id, "", attempt, thread, turn_id, &value);
            }
            self.record_file_event(method, p, &mut proposals)?;
            if method == "item/started" && p["item"]["type"] == "agentMessage" {
                output.start_message(self, p)?;
            }
            self.record_tool_event(method, p)?;
            if method == "item/completed" && p["item"]["type"] == "agentMessage" {
                output.finish_message(self, p)?;
            }
            if method == "item/agentMessage/delta" {
                output.append_delta(self, &value, p)?;
            }
            if method == "turn/completed" {
                return self
                    .settle(native, p, &output, control.cancelling, retain, failure_notice)
                    .await;
            }
        }
    }

    fn is_settled_event(&self, method: &str, p: &Value, request: bool) -> Result<bool, String> {
        let turn_event = matches!(method, "turn/started" | "turn/completed");
        let item_event = method.starts_with("item/");
        let event_turn = if turn_event { &p["turn"]["id"] } else { &p["turnId"] };
        // Codex can finish a background command under its launching turn.
        // Only identities acknowledged and settled by Deck establish stale traffic.
        if (request || turn_event || item_event)
            && p["threadId"] == self.thread
            && let Some(other_turn) = event_turn.as_str().filter(|other| {
                *other != self.turn_id && !other.is_empty() && other.len() <= 256
            })
        {
            return self.app.store.lock().unwrap().settled_native_turn(
                &self.receipt.session, self.thread, other_turn,
            );
        }
        Ok(false)
    }

    fn notification_for_turn(&self, native: &Native, method: &str, p: &Value) -> Result<bool, String> {
        if p.get("threadId").is_some_and(|value| value != self.thread) {
            return Ok(false);
        }
        // Older private app-server clients omitted turnId on text deltas.
        let legacy_delta = !self.modes.connected
            && native.shared.is_none()
            && method == "item/agentMessage/delta"
            && p["threadId"] == self.thread
            && p.get("turnId").is_none();
        crate::codex_protocol::identity::notification(method, p, self.thread, self.turn_id, legacy_delta)
    }

    async fn poll_controls(
        &self,
        native: &mut Native,
        cancel: &watch::Receiver<bool>,
        control: &mut TurnControls,
        mut cancellation_timeout: std::pin::Pin<&mut tokio::time::Sleep>,
    ) -> Result<(), ControlError> {
        let Self {
            app,
            id,
            thread,
            turn_id,
            can_steer,
            ..
        } = *self;
        if let Some(role) = &native.role {
            role.verify()?;
        }
        let receipt = app.receipt(id)?;
        if (receipt.cancel_requested || *cancel.borrow()) && !control.cancelling {
            if self.modes.connected && !receipt.cancel_requested
                && (app.shutdown_requested.load(std::sync::atomic::Ordering::SeqCst) || !app.persistence_available())
            {
                return Err("Host interrupted native execution. Awaiting settlement".into());
            }
            app.store.lock().unwrap().cancel_tasks(id)?;
            control.cancelling = true;
            cancellation_timeout
                .as_mut()
                .reset(tokio::time::Instant::now() + Duration::from_secs(10));
            app.change(id, |r| {
                r.phase = Phase::Cancelling;
                crate::decisions::invalidate(r, "Attempt interrupted before response release");
            })?;
            native.next += 1;
            let command = json!({"id":native.next,"method":"turn/interrupt","params":{"threadId":thread,"turnId":turn_id}});
            write_control(native, command).await?;
        }
        if control
            .steering
            .as_ref()
            .is_some_and(|(_, _, deadline)| tokio::time::Instant::now() >= *deadline)
        {
            let (rpc, command, _) = control.steering.take().unwrap();
            if let Some(process) = &native.shared {
                process.forget_steering(&native.route, &rpc);
            }
            crate::steering::resolve(app, id, &command, None)?;
        }
        if !control.cancelling {
            if can_steer
                && control.steering.is_none()
                && receipt
                    .steering
                    .iter()
                    .any(|input| input.state == deck2_shared::SteeringState::Pending)
            {
                app.check_original_context(&receipt.session)?;
                if let Some(command) = crate::steering::claim(app, id, thread, turn_id)? {
                    let rpc = format!("deck-steer-{}", uuid::Uuid::new_v4());
                    if let Some(process) = &native.shared {
                        process
                            .register_steering(&native.route, &rpc)
                            .map_err(ControlError::Delivery)?;
                    }
                    write_control(native, crate::steering::wire(&rpc, &command)).await?;
                    control.steering = Some((
                        rpc,
                        command,
                        tokio::time::Instant::now() + Duration::from_secs(10),
                    ));
                }
            }
            self.deliver_decision_replies(native, &receipt, &mut control.revoked_replies)
                .await?;
            if self.should_send_queue_hint(&receipt, control) {
                control.next_hint_check = None;
                write_control(native, queue_hint_wire(thread, turn_id)).await?;
            }
        }
        Ok(())
    }

    fn queue_hint_eligible(&self, receipt: &deck2_shared::Receipt, control: &TurnControls) -> bool {
        self.modes.connected
            && self.can_steer
            && !control.cancelling
            && control.steering.is_none()
            && receipt.mode == deck2_shared::Mode::SessionV1
            && receipt.phase == Phase::Running
            && !receipt.cancel_requested
            && receipt.can_steer
            && receipt.generation == self.generation
            && receipt.attempt == self.receipt.attempt
            && receipt.thread.as_deref() == Some(self.thread)
            && receipt.turn.as_deref() == Some(self.turn_id)
            && !receipt.steering.iter().any(|input| {
                matches!(
                    input.state,
                    deck2_shared::SteeringState::Pending
                        | deck2_shared::SteeringState::Dispatching
                )
            })
            && !receipt.decisions.iter().any(|d| {
                matches!(
                    d.state,
                    DecisionState::Pending
                        | DecisionState::Responded
                        | DecisionState::Dispatching
                )
            })
            && self.app.persistence_available()
            && !self
                .app
                .shutdown_requested
                .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn should_send_queue_hint(
        &self,
        receipt: &deck2_shared::Receipt,
        control: &mut TurnControls,
    ) -> bool {
        let now = tokio::time::Instant::now();
        if control.next_hint_check.is_none_or(|due| now < due)
            || !self.queue_hint_eligible(receipt, control)
        {
            return false;
        }
        control.next_hint_check = Some(now + Duration::from_secs(1));
        // Idle turns need only an indexed queue probe. Release Store before
        // taking the history lock, then check the target again after validation.
        let queued = {
            let Ok(store) = self.app.store.lock() else {
                return false;
            };
            store.has_queued_session_work(receipt).unwrap_or(false)
        };
        if !queued || self.app.check_original_context(&receipt.session).is_err()
        {
            return false;
        }
        // Recheck the active receipt and queue under one Store lock so a
        // concurrent Send now promotion, approval, or cancellation wins cleanly.
        let Ok(store) = self.app.store.lock() else {
            return false;
        };
        let Ok(Some(current)) = store.get(self.id) else {
            return false;
        };
        if !self.queue_hint_eligible(&current, control) {
            return false;
        }
        store
            .has_queued_session_work(&current)
            .unwrap_or(false)
    }

    async fn deliver_decision_replies(
        &self,
        native: &mut Native,
        receipt: &deck2_shared::Receipt,
        revoked_replies: &mut std::collections::HashSet<String>,
    ) -> Result<(), ControlError> {
        let Self {
            app,
            id,
            generation,
            thread,
            turn_id,
            ..
        } = *self;
        for d in receipt.decisions.iter().filter(|d| {
            d.task.is_none()
                && d.attempt == receipt.attempt
                && d.generation == generation
                && d.thread == thread
                && d.turn == turn_id
        }) {
            if let Some(reply) = crate::codex_protocol::revoked_reply(d)?
                && revoked_replies.insert(d.id.clone())
            {
                let request_id: Value =
                    serde_json::from_str(&d.request).map_err(|_| "Corrupt revoked request")?;
                write_control(native, json!({"id":request_id,"result":reply}))
                    .await?;
            }
        }
        for d in receipt.decisions.iter().filter(|d| {
            d.task.is_none()
                && matches!(d.state, DecisionState::Pending | DecisionState::Responded)
                && d.native.as_ref().is_none_or(|n| n.method != "deck/approve")
        }) {
            if !native.check_mcp_response(app, id, d).await? {
                continue;
            }
            app.check_original_context(&receipt.session)?;
            let authorized = app
                .store
                .lock()
                .map_err(|_| "State lock failed")?
                .authorize_response(id, &d.id, generation)?;
            if let Some(action) = authorized {
                let result = if action.native.is_some() {
                    crate::codex_protocol::native_reply(&action)?
                } else {
                    match &action
                        .resolution
                        .as_ref()
                        .ok_or("Missing response")?
                        .response
                    {
                        DecisionResponse::AllowOnce => json!({"decision":"accept"}),
                        DecisionResponse::AllowSession | DecisionResponse::AllowAlways => {
                            return Err("Legacy persistent grant rejected".into());
                        }
                        DecisionResponse::Deny if action.file.is_some() => {
                            json!({"decision":"decline"})
                        }
                        DecisionResponse::Deny => json!({"answers":{}}),
                        DecisionResponse::Answers(answers) => {
                            json!({"answers":answers.iter().map(|(k,v)|(k.clone(),json!({"answers":v}))).collect::<serde_json::Map<String,Value>>()})
                        }
                    }
                };
                let request_id: Value =
                    serde_json::from_str(&action.request).map_err(|_| "Corrupt native request")?;
                write_control(native, json!({"id":request_id,"result":result}))
                    .await?;
                app.change(id, |r| {
                    record_decision_delivery(r, &action.id);
                })?;
            }
        }
        Ok(())
    }

    async fn handle_request(
        &self,
        native: &mut Native,
        value: Value,
        bridge: Option<&crate::session_mcp::Bridge>,
        proposals: &mut FileProposals,
        cancelling: bool,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), ControlError> {
        let Self {
            app,
            id,
            modes,
            thread,
            turn_id,
            ..
        } = *self;
        let NativeRunModes {
            connected,
            editing,
            developer,
            team,
            ..
        } = modes;
        if !(value["id"].as_u64().is_some()
            || value["id"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 256))
        {
            return Err("Malformed native request identity; no response released".into());
        }
        let method = value["method"].as_str().unwrap_or("");
        let p = &value["params"];
        if developer && method == "item/tool/call" {
            return self.handle_developer_call(native, &value, p, cancel).await;
        }
        if team && method == "item/tool/call" {
            return self
                .handle_team_call(native, &value, p, cancelling, cancel)
                .await;
        }
        if connected
            && !cancelling
            && !app.receipt(id)?.cancel_requested
            && crate::codex_protocol::native_method(method)
        {
            return self
                .record_connected_decision(native, value, bridge, proposals)
                .await;
        }
        if !(editing || connected) || cancelling || app.receipt(id)?.cancel_requested {
            write_control(native, json!({"id":value["id"],"error":{"code":-32000,"message":"No permission released by Deck"}})).await?;
            return Err("Native requested a capability outside the current mode; stopped without granting it".into());
        }
        if p["threadId"] != thread || p["turnId"] != turn_id {
            return Err("Native approval identity mismatch; release blocked".into());
        }
        match method {
            "item/fileChange/requestApproval" => {
                self.record_file_decision(native, &value, p, proposals).await
            }
            "item/tool/requestUserInput" => self
                .record_question_decision(&value, p)
                .map_err(ControlError::from),
            _ => {
                // Broad command escalation and persistent/native scope grants stay unavailable.
                write_control(native, json!({"id":value["id"],"error":{"code":-32000,"message":"Only reviewed existing-file edits are admitted; other native capabilities denied"}})).await?;
                Err("Unsupported native capability was denied; no broad grant was released".into())
            }
        }
    }

    async fn handle_developer_call(
        &self,
        native: &mut Native,
        value: &Value,
        p: &Value,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), ControlError> {
        let Self {
            app,
            id,
            generation,
            thread,
            turn_id,
            ..
        } = *self;
        if p["threadId"] != thread
            || p["turnId"] != turn_id
            || !p["namespace"].is_null()
            || p["tool"] != "deck_change"
        {
            return Err("Foreign developer tool identity".into());
        }
        let call = p["callId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() < 256)
            .ok_or("Invalid lifecycle call identity")?;
        let result =
            match serde_json::from_value::<crate::lifecycle::Operation>(p["arguments"].clone()) {
                Ok(op) => lifecycle_call(app, id, call, &op, generation, cancel).await,
                Err(_) => Err("Invalid lifecycle operation".into()),
            };
        if !app.persistence_available() {
            return Err("Lifecycle persistence failed; all native dispatch stopped".into());
        }
        let success = result.is_ok();
        let text = match result {
            Ok(v) => v.to_string(),
            Err(e) => e,
        };
        write_control(native, json!({"id":value["id"],"result":{"success":success,"contentItems":[{"type":"inputText","text":text}]}})).await?;
        Ok(())
    }

    async fn handle_team_call(
        &self,
        native: &mut Native,
        value: &Value,
        p: &Value,
        cancelling: bool,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), ControlError> {
        let Self {
            app,
            id,
            receipt,
            generation,
            thread,
            turn_id,
            ..
        } = *self;
        if p["threadId"] != thread || p["turnId"] != turn_id || !p["namespace"].is_null() {
            return Err("Foreign team tool connection identity".into());
        }
        let tool = p["tool"].as_str().ok_or("Tool name missing")?;
        let call = p["callId"].as_str().ok_or("Call identity missing")?;
        let operation = serde_json::from_value::<crate::tasks::Operation>(p["arguments"].clone());
        let authority = crate::tasks::Authority {
            root: id.into(),
            attempt: receipt.attempt.clone(),
            generation: generation.to_owned(),
            thread: thread.to_owned(),
            turn: turn_id.to_owned(),
        };
        let selected = receipt
            .configuration
            .as_ref()
            .and_then(|c| c.investigator.as_ref())
            .ok_or("Admitted investigator assignment unavailable")?;
        let assignment = deck2_shared::NativeProvenance {
            runner: selected.runner.clone(),
            integration: "http-sse/scoped-mcp-v1".into(),
            executable: selected.executable.clone(),
            content: selected.content.clone(),
            storage: "Prepared resource storage is recorded at dispatch".into(),
        };
        if tool == "deck_task_result"
            && let Ok(ref o) = operation
        {
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while std::time::Instant::now() < deadline
                && !*cancel.borrow()
                && !app.receipt(id)?.cancel_requested
            {
                let pending = app
                    .store
                    .lock()
                    .unwrap()
                    .task(&o.task)
                    .ok()
                    .and_then(|t| t.attempts.into_iter().find(|a| a.id == o.attempt))
                    .is_some_and(|a| a.phase.active());
                if !pending {
                    break;
                }
                tokio::select! {_=tokio::time::sleep(Duration::from_millis(100))=>{},_=cancel.changed()=>break}
            }
        }
        let result = if cancelling || app.receipt(id)?.cancel_requested {
            Err("Root cancellation prevents team operation".into())
        } else {
            match operation {
                Ok(o) => app.store.lock().unwrap().task_operation(
                    &authority,
                    call,
                    tool,
                    &o,
                    &assignment,
                    &selected.model,
                ),
                Err(_) => Err("Invalid team tool arguments".into()),
            }
        };
        if let Ok(ref v) = result
            && matches!(tool, "deck_delegate" | "deck_task_followup")
        {
            app.start_task(
                v["task"].as_str().ok_or("Missing task result")?,
                v["attempt"].as_str().ok_or("Missing attempt result")?,
            )?;
        }
        if result
            .as_ref()
            .is_err_and(|e| e.starts_with("task_storage:"))
        {
            app.storage_failed();
            return Err("Task persistence failed; all dispatch stopped".into());
        }
        let success = result.is_ok();
        let text = match result {
            Ok(v) => v.to_string(),
            Err(e) => e,
        };
        write_control(native, json!({"id":value["id"],"result":{"success":success,"contentItems":[{"type":"inputText","text":text}]}})).await?;
        Ok(())
    }

    async fn record_connected_decision(
        &self,
        native: &mut Native,
        mut value: Value,
        bridge: Option<&crate::session_mcp::Bridge>,
        proposals: &mut FileProposals,
    ) -> Result<(), ControlError> {
        let Self {
            app,
            id,
            generation,
            thread,
            turn_id,
            ..
        } = *self;
        let receipt = app.receipt(id)?;
        let draft = |request: &Value| {
            crate::codex_protocol::native_decision(&receipt, generation, thread, turn_id, request)
        };
        let mut decision = if value["method"] == "item/fileChange/requestApproval"
            && let Some(item) = value["params"]["itemId"]
                .as_str()
                .and_then(|id| proposals.items.get_mut(id))
        {
            // Move the buffered changes into the owned request for bounded
            // serialization. Restore them even if validation rejects it.
            let attached = &mut value["params"]["changes"];
            std::mem::swap(attached, &mut item["changes"]);
            let result = draft(&value);
            std::mem::swap(&mut value["params"]["changes"], &mut item["changes"]);
            result
        } else {
            draft(&value)
        }?;
        let method = value["method"].as_str().unwrap_or("");
        let p = &value["params"];
        if method == "mcpServer/elicitation/request"
            && !native.verify_mcp_approval_source(thread, p).await?
        {
            return Err("Unknown native MCP approval source".into());
        }
        if method == "item/fileChange/requestApproval"
            && p["itemId"]
                .as_str()
                .is_some_and(|id| proposals.scoped.contains(id))
        {
            crate::permission_bounds::correlate_files(&mut decision);
        }
        let intrinsic = method == "mcpServer/elicitation/request"
            && bridge.is_some_and(|b| native.coordination_mcp_permitted(p, b));
        let grant = {
            let store = app.store.lock().unwrap();
            store.bind_permission(&mut decision)?;
            if intrinsic
                || native.allow_residual_yolo(
                    &mut decision,
                    p,
                    Path::new(&app.project),
                )
            {
                false
            } else {
                store.reuse_permission(&mut decision)?
            }
        };
        if intrinsic || grant {
            if intrinsic {
                crate::permission_policy::intrinsic(&mut decision);
                decision.detail =
                    "Intrinsic configured-team coordination; host authorization remains enforced"
                        .into();
            }
            decision.resolution = Some(deck2_shared::Resolve {
                api: deck2_shared::API,
                command_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: decision.revision,
                response: DecisionResponse::AllowOnce,
            });
            decision.state = DecisionState::Responded;
        }
        if let Some(reason) = crate::codex_protocol::record_decision(app, decision)? {
            write_control(native, json!({"id":value["id"],"error":{"code":-32000,"message":reason}}))
                .await?;
        }
        Ok(())
    }

    async fn record_file_decision(
        &self,
        native: &mut Native,
        value: &Value,
        p: &Value,
        proposals: &mut FileProposals,
    ) -> Result<(), ControlError> {
        let Self {
            app,
            id,
            modes,
            generation,
            thread,
            turn_id,
            ..
        } = *self;
        let item_id = p["itemId"].as_str().ok_or("Approval lacks item identity")?;
        let item = proposals
            .items
            .remove(item_id)
            .ok_or("Complete proposal missing before approval; release blocked")?;
        let changes = item["changes"]
            .as_array()
            .ok_or("Proposal changes missing")?;
        if changes.len() != 1
            || changes[0]["kind"]["type"] != "update"
            || !changes[0]["kind"]["move_path"].is_null()
            || !p["grantRoot"].is_null()
        {
            write_control(native, json!({"id":value["id"],"result":{"decision":"decline"}}))
                .await?;
            return Ok(());
        }
        let path = changes[0]["path"].as_str().ok_or("Target missing")?;
        let diff = changes[0]["diff"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 131072)
            .ok_or("Diff unavailable or oversized")?;
        if modes.developer {
            let r = app.receipt(id)?;
            app.store.lock().unwrap().developer_edit_allowed(&r, path)?;
        }
        let identity = crate::decisions::file_identity(&app.project, path)?;
        let before = crate::decisions::text_file(&app.project, path)?;
        if identity != crate::decisions::file_identity(&app.project, path)? {
            return Err("Target changed while capturing proposal".into());
        }
        let r = app.receipt(id)?;
        if r.decisions.len() >= 16 {
            return Err("Decision limit exceeded".into());
        }
        let session = r.session.clone();
        let d = Decision {
            task: None,
            native: None,
            id: uuid::Uuid::new_v4().to_string(),
            session,
            command: id.into(),
            attempt: r.attempt,
            generation: generation.to_owned(),
            thread: thread.to_owned(),
            turn: turn_id.to_owned(),
            item: item_id.into(),
            request: value["id"].to_string(),
            revision: 1,
            state: DecisionState::Pending,
            file: Some(FileEffect {
                identity: Some(identity),
                path: path.into(),
                diff: diff.into(),
                before,
                after: None,
                native_status: None,
                snapshot_error: None,
            }),
            questions: Vec::new(),
            resolution: None,
            dispatch_ms: None,
            delivered_ms: None,
            grant_consumed: false,
            detail: "Review this proposed effect. Project trust grants no effect permission."
                .into(),
        };
        app.change(id, |r| {
            if !r.cancel_requested {
                r.decisions.push(d);
                r.detail = "Waiting for a reviewed file decision".into();
            }
        })?;
        Ok(())
    }

    fn record_question_decision(&self, value: &Value, p: &Value) -> Result<(), String> {
        let Self {
            app,
            id,
            generation,
            thread,
            turn_id,
            ..
        } = *self;
        let questions = p["questions"]
            .as_array()
            .filter(|q| !q.is_empty() && q.len() <= 3)
            .ok_or("Question request is malformed")?;
        let mut parsed = Vec::new();
        for q in questions {
            if q["isSecret"] == true || q.to_string().len() > 16384 {
                return Err("Secret or oversized question unavailable; use the native CLI".into());
            }
            let mut q = q.clone();
            if q["options"].is_null() {
                q["options"] = json!([]);
            }
            let q: deck2_shared::Question =
                serde_json::from_value(q).map_err(|_| "Malformed question")?;
            if q.id.is_empty() || parsed.iter().any(|v: &deck2_shared::Question| v.id == q.id) {
                return Err("Duplicate question identity".into());
            }
            parsed.push(q);
        }
        let r = app.receipt(id)?;
        if r.decisions.len() >= 16 {
            return Err("Decision limit exceeded".into());
        }
        let session = r.session.clone();
        let d = Decision {
            task: None,
            native: None,
            id: uuid::Uuid::new_v4().to_string(),
            session,
            command: id.into(),
            attempt: r.attempt,
            generation: generation.to_owned(),
            thread: thread.to_owned(),
            turn: turn_id.to_owned(),
            item: p["itemId"]
                .as_str()
                .ok_or("Question identity missing")?
                .into(),
            request: value["id"].to_string(),
            revision: 1,
            state: DecisionState::Pending,
            file: None,
            questions: parsed,
            resolution: None,
            dispatch_ms: None,
            delivered_ms: None,
            grant_consumed: false,
            detail: "Information request; answers grant no file or tool permission".into(),
        };
        app.change(id, |r| {
            if !r.cancel_requested {
                r.decisions.push(d);
            }
        })?;
        Ok(())
    }

    fn record_file_event(
        &self,
        method: &str,
        p: &Value,
        proposals: &mut FileProposals,
    ) -> Result<(), String> {
        let Self {
            app,
            id,
            modes,
            thread,
            turn_id,
            ..
        } = *self;
        let NativeRunModes {
            editing, connected, ..
        } = modes;
        if (editing || connected) && method == "item/started" && p["item"]["type"] == "fileChange" {
            if proposals.items.len() >= 16 {
                return Err("Proposal buffer exceeded".into());
            }
            let item_id = p["item"]["id"]
                .as_str()
                .ok_or("File proposal identity missing")?;
            let std::collections::hash_map::Entry::Vacant(entry) =
                proposals.items.entry(item_id.into())
            else {
                return Err("Native changed an unresolved proposal".into());
            };
            if p["threadId"] == thread && p["turnId"] == turn_id {
                proposals.scoped.insert(item_id.into());
            }
            entry.insert(p["item"].clone());
        }
        if connected
            && method == "item/completed"
            && p["item"]["type"] == "fileChange"
            && let Some(item) = p["item"]["id"].as_str()
        {
            proposals.items.remove(item);
            proposals.scoped.remove(item);
        }
        if editing && method == "item/completed" && p["item"]["type"] == "fileChange" {
            let r = app.receipt(id)?;
            if let Some(d) = r.decisions.iter().find(|d| p["item"]["id"] == d.item) {
                let status = p["item"]["status"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string();
                let snapshot = d
                    .file
                    .as_ref()
                    .map(|f| crate::decisions::text_file(&app.project, &f.path));
                app.change(id, |r| {
                    if let Some(d) = r.decisions.iter_mut().find(|v| v.id == d.id) {
                        d.state = DecisionState::Settled;
                        if let Some(f) = d.file.as_mut() {
                            f.native_status = Some(status);
                            match snapshot {
                                Some(Ok(after)) => {
                                    f.after = Some(after);
                                    f.snapshot_error = None;
                                    d.detail = "Native file result and current file snapshot observed; concurrent changes may be included".into();
                                }
                                Some(Err(reason)) => {
                                    f.after = None;
                                    f.snapshot_error = Some(reason);
                                    d.detail = "Native file result received; comparison unavailable. Inspect the target and its accessibility manually before requesting a fresh proposal. No change was reapplied or rolled back.".into();
                                }
                                None => {}
                            }
                        }
                    }
                })?;
            }
        }
        Ok(())
    }

    fn record_tool_event(&self, method: &str, p: &Value) -> Result<(), String> {
        let Self { app, id, modes, .. } = *self;
        let connected = modes.connected;
        if !connected && method == "item/started" && p["item"]["type"] == "mcpToolCall" {
            return Err(
                "Unexpected external MCP tool call observed; native process stopped".into(),
            );
        }
        if connected && method == "item/completed" && p["item"]["type"] == "mcpToolCall" {
            let server = p["item"]["server"].as_str().unwrap_or("unknown");
            let tool = p["item"]["tool"].as_str().unwrap_or("unknown");
            let observation = format!(
                " Observed native MCP: {}.{}.",
                server.chars().take(128).collect::<String>(),
                tool.chars().take(128).collect::<String>()
            );
            app.change(id, |r| {
                r.local_tool_calls += 1;
                if r.delivery.len() < 16384 {
                    r.delivery.push_str(&observation);
                }
            })?;
        }
        if method == "item/completed" && p["item"]["type"] == "commandExecution" {
            app.change(id, |r| {
                r.local_tool_calls += 1;
            })?;
        }
        if method == "item/started"
            && ["mcpToolCall", "commandExecution", "fileChange"]
                .iter()
                .any(|t| p["item"]["type"] == *t)
        {
            let s = app.store.lock().unwrap();
            let r = s.get(id)?.ok_or("Reply receipt missing")?;
            let mut barrier = p["item"].clone();
            barrier["id"] = json!(format!(
                "barrier:{}",
                p["item"]["id"].as_str().unwrap_or("unknown")
            ));
            barrier["phase"] = json!("commentary");
            s.notification_message(&r, &barrier)?;
        }
        Ok(())
    }

    async fn settle(
        &self,
        native: &mut Native,
        p: &Value,
        output: &TurnOutput,
        cancelling: bool,
        retain: bool,
        failure_notice: Option<String>,
    ) -> Result<bool, String> {
        let Self { app, id, .. } = *self;
        let phase = match p["turn"]["status"].as_str() {
            Some("completed") => Phase::Completed,
            Some("interrupted") if self.modes.connected && !cancelling && !app.receipt(id)?.cancel_requested => Phase::Failed,
            Some("interrupted") => Phase::Cancelled,
            Some("failed") => Phase::Failed,
            _ => return Err("Native returned an unknown terminal status".into()),
        };
        if phase == Phase::Completed && output.last_unphased && !output.new_message {
            app.change(id, |r| {
                promote_unphased_answer(&mut r.message_times);
            })?;
        }
        let reusable =
            phase == Phase::Completed && !cancelling && retain && native.retired_paths.len() < 32
            && !app.receipt(id)?.decisions.iter().any(|d| d.task.is_none() &&
                (d.state == DecisionState::Uncertain || (d.file.is_some() &&
                 matches!(d.state, DecisionState::Delivered | DecisionState::Dispatching))))
            && native.shared.as_ref().is_none_or(|p| p.route_failure(&native.route).is_none());
        // Close attempt authority before parking the loaded thread. The
        // stable transport is only a router; it never owns an effect grant.
        if let Some(t) = &native.transport {
            t.deactivate();
        }
        let detached = reusable && native.transport.is_some();
        if !detached {
            if native.shared.is_some() {
                native.retire_thread().await?;
            } else {
                native.terminate().await?;
            }
        }
        app.change(id, |r| {
            crate::decisions::invalidate_native_attempt(r, "Native turn settled before response release");
            for d in r.decisions.iter_mut().filter(|d| d.task.is_none()) {
                if d.file.is_none() && d.state == DecisionState::Delivered {
                    d.state = DecisionState::Settled;
                    d.detail = if d.native.is_some() {
                        "Native turn settled after permission reply; inspect recorded effects"
                    } else {
                        "Answer delivered as information; no effect grant created"
                    }.into();
                } else if d.file.is_some() && matches!(d.state, DecisionState::Delivered | DecisionState::Dispatching) {
                    d.state = DecisionState::Uncertain;
                    d.detail = "Native turn settled without an observed file result; inspect before new work".into();
                }
            }
            r.phase = if r.decisions.iter().any(|d| d.task.is_none() && d.state == DecisionState::Uncertain) {
                if self.modes.connected && !detached { Phase::Failed } else { Phase::Uncertain }
            } else {
                phase
            };
            r.detail = match r.phase {
                Phase::Completed => "Native turn completed. Output is recorded, not independently verified.",
                Phase::Cancelled => "Native acknowledged interruption. Partial output retained.",
                Phase::Failed if r.decisions.iter().any(|d| d.task.is_none() && d.state == DecisionState::Uncertain) =>
                    "Native turn retired with an uncertain effect. Review decisions before continuing.",
                Phase::Failed if p["turn"]["status"] == "interrupted" =>
                    "Native interrupted the turn without a cancellation request. Partial output retained.",
                Phase::Uncertain => "Native turn settled without a file result. Outcome is uncertain; inspect before recovery.",
                _ => {
                    let context = if r.continuation.is_some() {
                        "The Lead stopped while processing a member result."
                    } else {
                        "The Codex turn failed."
                    };
                    let cause = failure_cause(&p["turn"]["error"]).or(failure_notice);
                    let guidance = if self.modes.connected && !r.cancel_requested {
                        "You can continue in this session after reviewing partial output and any effects."
                    } else {
                        "Review partial output and any effects before continuing."
                    };
                    r.detail = format!("{context} {}. {guidance}", cause.as_deref().unwrap_or("Cause unknown"));
                    return;
                }
            }.into();
        })?;
        Ok(detached)
    }
}

// Project only known Codex tags and numeric statuses. Provider text and
// additionalDetails may contain credentials or request URLs.
fn failure_cause(error: &Value) -> Option<String> {
    let info = &error["codexErrorInfo"];
    if let Some(tag) = info.as_str() {
        return Some(match tag {
            "contextWindowExceeded" => "Codex context window exceeded",
            "usageLimitExceeded" => "Codex usage limit reached",
            "cyberPolicy" => "Codex stopped the turn because it flagged a possible cybersecurity risk",
            "unauthorized" => "Codex reported an unauthorized request",
            "badRequest" => "Codex reported an invalid request",
            "internalServerError" => "Codex reported an internal server error",
            _ => return None,
        }.into());
    }
    let tags = info.as_object()?;
    if tags.len() != 1 { return None; }
    let (tag, fields) = tags.iter().next()?;
    let cause = match tag.as_str() {
        "httpConnectionFailed" => "Codex HTTP connection failed",
        "responseStreamConnectionFailed" => "Codex could not open the response stream",
        "responseStreamDisconnected" => "Codex response stream disconnected",
        "responseTooManyFailedAttempts" => "Codex exhausted its response attempts",
        _ => return None,
    };
    let status = fields.as_object()?.get("httpStatusCode").and_then(Value::as_u64);
    Some(match status.filter(|s| (100..=599).contains(s)) {
        Some(code) => format!("{cause} (HTTP {code})"),
        None => cause.into(),
    })
}

fn pop_accepted(native: &mut Native) -> Option<Result<Value, String>> {
    if let Some(value) = native.queued.pop_front() {
        return Some(Ok(value));
    }
    native.events.as_mut()?.try_recv().ok()
}

impl TurnOutput {
    async fn after_control_error(
        &mut self,
        turn: &NativeTurn<'_>,
        native: &mut Native,
        error: ControlError,
    ) -> String {
        let cause = match error {
            ControlError::Other(cause) => return cause,
            ControlError::Delivery(cause) => cause,
        };
        // Close admission before draining so each route has a fixed amount of
        // work. Keep the mailbox's original terminal cause if already closed.
        if let Some(events) = &native.events {
            events.finish(&cause);
        } else if let Some(transport) = &native.transport {
            transport.deactivate();
        }
        match self.drain_accepted_text(turn, native).await {
            Ok(()) => cause,
            Err(error) => format!("{cause}. Could not retain accepted native output: {error}"),
        }
    }

    async fn drain_accepted_text(
        &mut self,
        turn: &NativeTurn<'_>,
        native: &mut Native,
    ) -> Result<(), String> {
        native.verify_role()?;
        let receipt = turn.app.receipt(turn.id)?;
        if receipt.generation != turn.generation
            || receipt.attempt != turn.receipt.attempt
            || receipt.thread.as_deref() != Some(turn.thread)
            || receipt.turn.as_deref() != Some(turn.turn_id)
        {
            return Err("Receipt no longer owns the native turn".into());
        }

        while let Some(Ok(mut value)) = self.deferred.take().or_else(|| pop_accepted(native)) {
            // Only transcript output is relevant after failed delivery.
            // In particular, an already buffered approval, steering reply
            // or turn completion cannot release authority or settle delivery.
            if value.get("id").is_some() {
                continue;
            }
            let method = value["method"].as_str().unwrap_or("");
            let p = &value["params"];
            let starts_message = method == "item/started" && p["item"]["type"] == "agentMessage";
            if (starts_message || method == "item/agentMessage/delta")
                && !turn.is_settled_event(method, p, false)?
                && turn.notification_for_turn(native, method, p)?
            {
                if starts_message {
                    self.start_message(turn, p)?;
                } else {
                    self.batch_delta(native, turn.thread, turn.turn_id, &mut value, true).await;
                    self.append_delta(turn, &value, &value["params"])?;
                }
            }
        }
        Ok(())
    }

    async fn batch_delta(
        &mut self,
        native: &mut Native,
        thread: &str,
        turn_id: &str,
        value: &mut Value,
        accepted_only: bool,
    ) {
        // Batch only consecutive deltas of this exact item. A protocol barrier
        // (including EOF or an approval) is handled immediately after the batch.
        if value.get("id").is_none()
            && value["method"] == "item/agentMessage/delta"
            && value["params"]["threadId"] == thread
            && value["params"]["turnId"] == turn_id
            && let Some(delta) = value["params"]["delta"].as_str()
        {
            if !self.first_delta {
                let deadline = tokio::time::Instant::now() + Duration::from_millis(50);
                let mut batch = delta.to_owned();
                while batch.len() < 16384 && tokio::time::Instant::now() < deadline {
                    let next = if accepted_only {
                        pop_accepted(native)
                    } else {
                        tokio::time::timeout_at(deadline, native.read()).await.ok()
                    };
                    let Some(next) = next else { break };
                    if let Ok(next_value) = &next
                        && next_value.get("id").is_none()
                        && next_value["method"] == value["method"]
                        && next_value["params"]["threadId"] == thread
                        && next_value["params"]["turnId"] == turn_id
                        && next_value["params"]["itemId"] == value["params"]["itemId"]
                        && next_value["params"]["phase"] == value["params"]["phase"]
                        && let Some(text) = next_value["params"]["delta"].as_str()
                        && self.written + batch.len() + text.len() <= 1024 * 1024
                    {
                        batch.push_str(text);
                    } else {
                        self.deferred = Some(next);
                        break;
                    }
                }
                value["params"]["delta"] = Value::String(batch);
            }
            self.first_delta = false;
        }
    }

    fn start_message(&mut self, turn: &NativeTurn<'_>, p: &Value) -> Result<(), String> {
        let NativeTurn { app, id, .. } = *turn;
        self.new_message = true;
        self.last_unphased = p["item"]["phase"].as_str().is_none();
        self.message_kind = codex_message_kind(p["item"]["phase"].as_str());
        app.change(id, |r| {
            if !r.text.is_empty() {
                r.text.push_str("\n\n");
                self.written = r.text.len();
            }
        })?;
        Ok(())
    }

    fn finish_message(&mut self, turn: &NativeTurn<'_>, p: &Value) -> Result<(), String> {
        let NativeTurn { app, id, .. } = *turn;
        if let Some(phase) = p["item"]["phase"].as_str()
            && !self.new_message
        {
            self.last_unphased = false;
            app.change(id, |r| {
                if let Some(m) = r.message_times.last_mut() {
                    m.kind = Some(codex_message_kind(Some(phase)));
                }
            })?;
        }
        let s = app.store.lock().unwrap();
        let r = s.get(id)?.ok_or("Reply receipt missing")?;
        s.notification_message(&r, &p["item"])?;
        Ok(())
    }

    fn append_delta(
        &mut self,
        turn: &NativeTurn<'_>,
        value: &Value,
        p: &Value,
    ) -> Result<(), String> {
        let NativeTurn {
            app,
            id,
            thread,
            turn_id,
            ..
        } = *turn;
        let delta = p["delta"].as_str().ok_or("Malformed native text delta")?;
        if self.written + delta.len() > 1024 * 1024 {
            return Err("Response exceeded the 1 MiB limit; native process stopped; partial output retained".into());
        }
        app.change(id, |r| {
            crate::observations::observe(
                &mut r.context,
                value,
                thread,
                turn_id,
                &r.attempt,
                r.model.as_deref(),
            );
            let at_ms = crate::now();
            if self.new_message && !delta.is_empty() {
                r.message_times.push(deck2_shared::MessageTime {
                    start: r.text.encode_utf16().count(),
                    at_ms,
                    kind: Some(self.message_kind),
                });
                self.new_message = false;
            }
            r.text.push_str(delta);
            if !delta.is_empty() {
                r.first_output_ms.get_or_insert(at_ms);
            }
            self.written = r.text.len();
        })?;
        if self.written >= 1024 * 1024 {
            return Err("Response reached the 1 MiB limit; native process stopped".into());
        }
        Ok(())
    }
}

pub(super) fn codex_message_kind(phase: Option<&str>) -> deck2_shared::MessageKind {
    match phase { Some("partial_answer" | "final_answer") => deck2_shared::MessageKind::Answer, _ => deck2_shared::MessageKind::Progress }
}

pub(super) fn promote_unphased_answer(times: &mut [deck2_shared::MessageTime]) {
    if !times.iter().any(|m| m.kind == Some(deck2_shared::MessageKind::Answer)) {
        if let Some(m) = times.last_mut() { m.kind = Some(deck2_shared::MessageKind::Answer); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck2_shared::{API, Mode, Receipt, Resolve, Submit};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn codex_failure_only_projects_valid_structured_statuses() {
        let cause = |status| failure_cause(&json!({
            "codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":status}},
            "message":"HTTP 401"
        })).unwrap();
        let without_status = cause(Value::Null);
        assert!(!without_status.contains("401"));
        for status in [json!(99), json!(600), json!(-1), json!(429.5), json!("429")] {
            assert_eq!(cause(status), without_status);
        }
        for status in [100, 599] {
            assert!(cause(json!(status)).contains(&status.to_string()));
        }
        assert!(failure_cause(&json!({"codexErrorInfo":"contextWindowExceeded"})).is_some());
        let policy = failure_cause(&json!({"codexErrorInfo":"cyberPolicy","message":"sensitive fixture"})).unwrap();
        assert!(!policy.contains("sensitive fixture"));
        assert_ne!(Some(policy), failure_cause(&json!({"codexErrorInfo":"unauthorized"})));
        assert!(failure_cause(&json!({"codexErrorInfo":"secret"})).is_none());
    }

    fn fixture(connected: bool, native_script: &str) -> (tempfile::TempDir, App, Receipt) {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_str().unwrap();
        let binary = dir.path().join("codex");
        std::fs::write(&binary, native_script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(dir.path().join("example.txt"), "before\n").unwrap();
        let mut store = crate::Store::open(&dir.path().join("state.db"), project).unwrap();
        store.set_trust(project, true).unwrap();
        let app = App::new(
            store,
            "127.0.0.1:32123".into(),
            binary,
            None,
            "admin".into(),
            "recover".into(),
        );
        let mut store = app.store.lock().unwrap();
        let mut receipt = if connected {
            let session = serde_json::from_value(json!({
                "api": API, "id":"approval-session", "title":"Approvals",
                "members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}
            }))
            .unwrap();
            store.create_session(&session).unwrap();
            let submit = serde_json::from_value(json!({
                "api":API, "id":"approval-root", "session":"approval-session",
                "prompt":"Review the change", "mode":"session_v1"
            }))
            .unwrap();
            store.admit(&submit).unwrap()
        } else {
            store
                .accept(&Submit {
                    api: API,
                    id: "approval-root".into(),
                    prompt: "Review the change".into(),
                    attachments: vec![],
                    mode: Mode::ReviewedEdit,
                })
                .unwrap()
        };
        receipt.phase = Phase::Running;
        receipt.generation = "generation".into();
        receipt.thread = Some("thread".into());
        receipt.turn = Some("turn".into());
        receipt.text = "Recorded partial output".into();
        store.save(&mut receipt).unwrap();
        drop(store);
        (dir, app, receipt)
    }

    #[tokio::test]
    async fn provider_retry_is_visible_until_codex_output_resumes() {
        let (_dir, app, receipt) = fixture(
            false,
            r#"#!/bin/sh
printf '%s\n' '{"method":"error","params":{"threadId":"thread","turnId":"turn","willRetry":true,"error":{"codexErrorInfo":{"responseTooManyFailedAttempts":{"httpStatusCode":429}}}}}'
while [ ! -f "$(dirname "$0")/resume" ]; do sleep 0.02; done
printf '%s\n' '{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":"message","delta":"Resumed"}}'
sleep 5
"#,
        );
        let turn = native_turn(&app, &receipt);
        let mut native = Native::start(&app.binary).await.unwrap();
        let (_tx, mut rx) = watch::channel(false);
        let receive = turn.receive(&mut native, None, &receipt.attempt, receipt.text.len(), false, &mut rx);
        tokio::pin!(receive);
        let observe = async {
            loop {
                let current = app.receipt(turn.id).unwrap();
                if serde_json::to_value(&current.context).unwrap()["provider_retry"]["http_status"] == 429 {
                    assert_eq!(current.phase, Phase::Running);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            std::fs::write(_dir.path().join("resume"), "").unwrap();
            loop {
                let current = app.receipt(turn.id).unwrap();
                if current.text.ends_with("Resumed") {
                    assert!(serde_json::to_value(&current.context).unwrap()["provider_retry"].is_null());
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            result = &mut receive => panic!("Runner exited before observation: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(3), observe) => result.unwrap(),
        }
    }

    #[tokio::test]
    async fn provider_retry_clears_on_reasoning_after_receive_restarts() {
        let (_dir, app, receipt) = fixture(
            false,
            r#"#!/bin/sh
printf '%s\n' '{"method":"item/reasoning/textDelta","params":{"threadId":"thread","turnId":"turn","itemId":"reasoning","delta":"Thinking"}}'
sleep 5
"#,
        );
        app.change(&receipt.id, |r| {
            r.context.provider_retry = Some(deck2_shared::ProviderRetry {
                runner: deck2_shared::NativeRunner::Codex,
                http_status: Some(429),
                retry_at_ms: None,
            });
        }).unwrap();
        let turn = native_turn(&app, &receipt);
        let mut native = Native::start(&app.binary).await.unwrap();
        let (_tx, mut rx) = watch::channel(false);
        let observe = async {
            loop {
                let current = app.receipt(turn.id).unwrap();
                if current.context.provider_retry.is_none() {
                    assert!(current.first_output_ms.is_none());
                    assert!(current.first_activity_ms.is_some());
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            result = turn.receive(&mut native, None, &receipt.attempt, receipt.text.len(), false, &mut rx) =>
                panic!("Runner exited before observation: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(2), observe) => result.unwrap(),
        }
    }

    fn native_turn<'a>(app: &'a App, receipt: &'a Receipt) -> NativeTurn<'a> {
        let connected = receipt.mode == Mode::SessionV1;
        NativeTurn {
            app,
            receipt,
            id: &receipt.id,
            generation: &receipt.generation,
            thread: receipt.thread.as_deref().unwrap(),
            turn_id: receipt.turn.as_deref().unwrap(),
            can_steer: false,
            modes: NativeRunModes {
                connected,
                editing: !connected,
                developer: false,
                ordinary: false,
                team: false,
            },
        }
    }

    fn proposal(id: usize, diff: &str) -> Value {
        json!({"threadId":"thread","turnId":"turn","item":{
            "type":"fileChange", "id":format!("file-{id}"),
            "changes":[{"path":"example.txt","kind":{"type":"update"},"diff":diff}]
        }})
    }

    fn file_request(id: usize, item: usize) -> Value {
        json!({"id":id,"method":"item/fileChange/requestApproval",
            "params":{"threadId":"thread","turnId":"turn","itemId":format!("file-{item}")}})
    }

    async fn record_reviewed_file(
        turn: &NativeTurn<'_>,
        native: &mut Native,
        proposals: &mut FileProposals,
        id: usize,
    ) -> Result<(), String> {
        let mut event = proposal(id, "@@ -1 +1 @@\n-before\n+after\n");
        event["item"]["changes"][0]["path"] =
            json!(Path::new(&turn.app.project).join("example.txt"));
        turn.record_file_event("item/started", &event, proposals)?;
        let request = file_request(id, id);
        turn.record_file_decision(native, &request, &request["params"], proposals)
            .await
            .map_err(|error| match error {
                ControlError::Delivery(cause) | ControlError::Other(cause) => cause,
            })
    }

    fn record_response(
        app: &App,
        decision: &Decision,
        response: DecisionResponse,
    ) -> Result<Decision, crate::decisions::ResolveError> {
        app.store.lock().unwrap().resolve(
            &decision.id,
            &Resolve {
                api: API,
                command_id: format!("response-{}", decision.request.trim_matches('"')),
                expected_revision: decision.revision,
                response,
            },
        )
    }

    #[tokio::test]
    async fn reviewed_file_decision_limit_admits_sixteenth_and_preserves_existing_decisions() {
        let (_dir, app, receipt) = fixture(false, "#!/bin/sh\nexit 0\n");
        let turn = native_turn(&app, &receipt);
        let mut proposals = FileProposals::default();
        let mut native = Native::start(&app.binary).await.unwrap();
        for count in 1..=16 {
            record_reviewed_file(&turn, &mut native, &mut proposals, count)
                .await
                .unwrap();
            assert_eq!(app.receipt(turn.id).unwrap().decisions.len(), count);
        }
        let before = app.receipt(turn.id).unwrap().decisions;
        let err = record_reviewed_file(&turn, &mut native, &mut proposals, 17)
            .await
            .unwrap_err();
        assert_eq!(err, "Decision limit exceeded");
        assert_eq!(app.receipt(turn.id).unwrap().decisions, before);
        native.terminate().await.unwrap();
    }

    #[test]
    fn question_decision_limit_admits_sixteenth_and_preserves_existing_decisions() {
        let (_dir, app, receipt) = fixture(false, "#!/bin/sh\nexit 0\n");
        let turn = native_turn(&app, &receipt);
        let record = |id| {
            let value = json!({"id":id,"params":{"threadId":"thread","turnId":"turn","itemId":format!("q-{id}"),
                "questions":[{"id":"choice","header":"Choice","question":"Which option?"}]}});
            turn.record_question_decision(&value, &value["params"])
        };
        for count in 1..=16 {
            record(count).unwrap();
            assert_eq!(app.receipt(turn.id).unwrap().decisions.len(), count);
        }
        let before = app.receipt(turn.id).unwrap().decisions;
        assert_eq!(record(17).unwrap_err(), "Decision limit exceeded");
        assert_eq!(app.receipt(turn.id).unwrap().decisions, before);
    }

    #[test]
    fn proposal_buffer_rejects_duplicates_and_overflow_and_frees_completed_slots() {
        let (_dir, app, receipt) = fixture(true, "#!/bin/sh\nexit 0\n");
        let turn = native_turn(&app, &receipt);
        let mut proposals = FileProposals::default();
        for count in 1..=15 {
            turn.record_file_event("item/started", &proposal(count, "original"), &mut proposals)
                .unwrap();
            assert_eq!(proposals.items.len(), count);
        }
        assert_eq!(
            turn.record_file_event("item/started", &proposal(1, "replacement"), &mut proposals)
                .unwrap_err(),
            "Native changed an unresolved proposal"
        );
        assert_eq!(proposals.items["file-1"]["changes"][0]["diff"], "original");
        turn.record_file_event("item/started", &proposal(16, "sixteenth"), &mut proposals)
            .unwrap();
        assert_eq!(proposals.items.len(), 16);
        assert_eq!(
            turn.record_file_event("item/started", &proposal(17, "seventeenth"), &mut proposals)
                .unwrap_err(),
            "Proposal buffer exceeded"
        );
        assert!(!proposals.items.contains_key("file-17"));
        turn.record_file_event("item/completed", &proposal(1, "original"), &mut proposals)
            .unwrap();
        assert_eq!(proposals.items.len(), 15);
        assert!(!proposals.scoped.contains("file-1"));
        turn.record_file_event(
            "item/started",
            &proposal(17, "now admitted"),
            &mut proposals,
        )
        .unwrap();
        assert_eq!(proposals.items.len(), 16);
        assert!(proposals.scoped.contains("file-17"));
    }

    #[tokio::test]
    async fn failed_control_reply_records_accepted_text_without_settling_turn() {
        let (_dir, app, receipt) = fixture(
            false,
            r#"#!/usr/bin/env python3
import json, sys

def send(frame):
    print(json.dumps(frame), flush=True)

for line in sys.stdin:
    call = json.loads(line)
    method = call["method"]
    if method == "thread/resume":
        result = {"thread": {"id": "thread"}}
    elif method == "turn/start":
        result = {"turn": {"id": "turn"}}
    elif method == "test/emit":
        p = {"threadId": "thread", "turnId": "turn", "itemId": "message"}
        for text in (" first", " second"):
            send({"method": "item/agentMessage/delta", "params": {**p, "delta": text}})
        send({"id": "expired", "method": "item/commandExecution/requestApproval", "params": p})
        send({"method": "serverRequest/resolved", "params": {**p, "requestId": "expired"}})
        send({"method": "item/agentMessage/delta", "params": {**p, "delta": " third"}})
        send({"id": "unanswered", "method": "item/tool/requestUserInput", "params": p})
        send({"method": "item/agentMessage/delta", "params": {**p, "delta": " fourth"}})
        send({"method": "turn/completed", "params": {"threadId": "thread", "turn": {"id": "turn", "status": "completed"}}})
        result = {}
    else:
        raise AssertionError(method)
    send({"id": call["id"], "result": result})
"#,
        );
        let turn = native_turn(&app, &receipt);
        let mut native = Native::start(&app.binary).await.unwrap();
        native.transport = Some(std::sync::Arc::new(
            super::super::transport::Transport::start().await.unwrap(),
        ));
        native.retain_reader().unwrap();
        native
            .request("thread/resume", json!({"threadId": "thread"}))
            .await
            .unwrap();
        native
            .request("turn/start", json!({"threadId": "thread"}))
            .await
            .unwrap();
        // The reply follows the notifications on stdout, so they have all
        // reached the mailbox before the consumer can write the denial.
        native.request("test/emit", json!({})).await.unwrap();

        let (_tx, mut rx) = watch::channel(false);
        let error = tokio::time::timeout(
            Duration::from_secs(5),
            turn.receive(
                &mut native,
                None,
                &receipt.attempt,
                receipt.text.len(),
                false,
                &mut rx,
            ),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(error.contains("no longer pending on this route"), "{error}");
        let saved = app.receipt(turn.id).unwrap();
        assert_eq!(
            saved.text,
            format!("{} first second third fourth", receipt.text)
        );
        assert_eq!(saved.phase, Phase::Running);
        assert!(saved.decisions.is_empty());
        let process = native.shared.as_ref().unwrap();
        assert!(process.alive());
        process.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn cancellation_cannot_release_a_pending_reply_or_retry_a_dispatching_reply() {
        let (_dir, app, receipt) = fixture(false, "#!/bin/sh\nexit 0\n");
        let turn = native_turn(&app, &receipt);
        let mut native = Native::start(&app.binary).await.unwrap();
        let mut proposals = FileProposals::default();
        for cancel_before in [true, false] {
            app.change(turn.id, |r| r.cancel_requested = false).unwrap();
            record_reviewed_file(
                &turn,
                &mut native,
                &mut proposals,
                if cancel_before { 1 } else { 2 },
            )
            .await
            .unwrap();
            let decision = app.receipt(turn.id).unwrap().decisions.pop().unwrap();
            record_response(&app, &decision, DecisionResponse::AllowOnce).unwrap();
            let authorize = || {
                app.store
                    .lock()
                    .unwrap()
                    .authorize_response(turn.id, &decision.id, turn.generation)
                    .unwrap()
            };
            if !cancel_before {
                assert_eq!(authorize().unwrap().state, DecisionState::Dispatching);
            }
            app.change(turn.id, |r| {
                r.cancel_requested = true;
                crate::decisions::invalidate_native_attempt(r, "Cancelled");
            })
            .unwrap();
            assert!(authorize().is_none());
            let mut current = app.receipt(turn.id).unwrap();
            let before = current.decisions.last().unwrap().clone();
            assert_eq!(
                before.state,
                if cancel_before {
                    DecisionState::Invalidated
                } else {
                    DecisionState::Dispatching
                }
            );
            record_decision_delivery(&mut current, &decision.id);
            let after = current.decisions.last().unwrap();
            if cancel_before {
                assert_eq!(after, &before);
            } else {
                assert_eq!(after.state, DecisionState::Delivered);
                assert!(after.delivered_ms.is_some());
                // A delayed acknowledgement after settlement must leave even
                // the observed result and release timestamp intact.
                let last = current.decisions.last_mut().unwrap();
                last.state = DecisionState::Uncertain;
                last.detail = "Outcome unavailable".into();
                let uncertain = last.clone();
                record_decision_delivery(&mut current, &decision.id);
                assert_eq!(current.decisions.last(), Some(&uncertain));
            }
        }
        native.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn completed_turn_without_file_result_preserves_uncertainty_and_queued_input_after_reopen()
     {
        let (dir, app, receipt) = fixture(
            false,
            r#"#!/bin/sh
IFS= read -r reply || exit 1
case "$reply" in *'"decision":"accept"'*) ;; *) exit 1 ;; esac
printf '%s\n' '{"method":"thread/tokenUsage/updated","params":{"threadId":"thread","turnId":"turn","tokenUsage":{"last":{"totalTokens":42}}}}'
printf '%s\n' '{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":"completed"}}}'
"#,
        );
        let turn = native_turn(&app, &receipt);
        let mut native = Native::start(&app.binary).await.unwrap();
        app.store
            .lock()
            .unwrap()
            .bind_native(
                &receipt.session,
                turn.thread,
                receipt.mode.clone(),
                deck2_shared::NativeRunner::Codex,
            )
            .unwrap();
        record_reviewed_file(&turn, &mut native, &mut FileProposals::default(), 1)
            .await
            .unwrap();
        let decision = app.receipt(turn.id).unwrap().decisions.pop().unwrap();
        record_response(&app, &decision, DecisionResponse::AllowOnce).unwrap();
        let input = serde_json::from_value(json!({
            "api":API, "id":"queued-follow-up","session":receipt.session,
            "mode":"reviewed_edit", "prompt":"Next user input", "queue":true
        }))
        .unwrap();
        assert_eq!(
            app.store.lock().unwrap().admit(&input).unwrap().phase,
            Phase::Queued
        );

        let (_tx, mut rx) = watch::channel(false);
        tokio::time::timeout(
            Duration::from_secs(5),
            turn.receive(
                &mut native,
                None,
                &receipt.attempt,
                receipt.text.len(),
                false,
                &mut rx,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let settled = app.receipt(turn.id).unwrap();
        assert_eq!(settled.phase, Phase::Uncertain);
        let reviewed = &settled.decisions[0];
        assert_eq!(reviewed.state, DecisionState::Uncertain);
        assert!(reviewed.delivered_ms.is_some());
        assert!(reviewed.file.as_ref().unwrap().native_status.is_none());
        app.clear_active(turn.id);
        assert_eq!(
            app.receipt("queued-follow-up").unwrap().phase,
            Phase::Queued
        );
        drop(app);

        let mut store =
            crate::Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
        let restored = store.get(&receipt.id).unwrap().unwrap();
        assert_eq!(restored.phase, Phase::Uncertain);
        assert_eq!(restored.decisions, settled.decisions);
        assert_eq!(
            settled.context.observation.as_ref().unwrap().tokens,
            Some(42)
        );
        assert_eq!(restored.context, settled.context);
        assert_eq!(
            store
                .session_by_id(&receipt.session)
                .unwrap()
                .native
                .unwrap()
                .thread,
            "thread"
        );
        assert_eq!(
            (&restored.thread, &restored.turn, &restored.text),
            (&receipt.thread, &receipt.turn, &receipt.text)
        );
        assert!(store.claim_next().unwrap().is_none());
        let queued = store.get("queued-follow-up").unwrap().unwrap();
        assert_eq!(queued.phase, Phase::Queued);
        assert!(queued.dispatch_ms.is_none());
    }

    #[tokio::test]
    async fn compacted_file_approvals_keep_exact_identity_and_wire_request_without_reusable_scope()
    {
        let (_dir, app, receipt) = fixture(true, "#!/bin/sh\ncat\n");
        let turn = native_turn(&app, &receipt);
        let mut native = Native::start(&app.binary).await.unwrap();
        let mut proposals = FileProposals::default();
        let mut identities = Vec::new();
        for (id, diff, response, expected) in [
            (21, "A", DecisionResponse::AllowOnce, "accept"),
            (22, "B", DecisionResponse::Deny, "decline"),
        ] {
            let event = proposal(1, &diff.repeat(70 * 1024));
            turn.record_file_event("item/started", &event, &mut proposals)
                .unwrap();
            turn.record_connected_decision(&mut native, file_request(id, 1), None, &mut proposals)
                .await
                .unwrap();
            let mut decision = app.receipt(turn.id).unwrap().decisions.pop().unwrap();
            let approval = decision.native.as_ref().unwrap();
            let retained: Value = serde_json::from_str(&approval.parameters).unwrap();
            assert_eq!(retained["paths"], json!(["example.txt"]));
            assert!(retained.get("changes").is_none());
            let original = &proposals.items["file-1"]["changes"];
            assert_eq!(original, &event["item"]["changes"]);
            let mut full_request = file_request(id, 1);
            full_request["params"]["changes"] = original.clone();
            let expected_digest =
                crate::tasks::digest(full_request["params"].to_string().as_bytes());
            assert_eq!(retained["omitted_request"]["sha256"], expected_digest);
            identities.push(approval.identity.clone().unwrap());
            assert!(crate::native_approval::permission_material(&decision).is_none());
            assert!(!crate::native_approval::supports_persistent(&decision));
            assert!(
                !app.store
                    .lock()
                    .unwrap()
                    .reuse_permission(&mut decision)
                    .unwrap()
            );
            assert!(record_response(&app, &decision, DecisionResponse::AllowSession).is_err());
            record_response(&app, &decision, response).unwrap();
            let current = app.receipt(turn.id).unwrap();
            turn.deliver_decision_replies(&mut native, &current, &mut Default::default())
                .await
                .unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(5), native.read())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(reply, json!({"id":id,"result":{"decision":expected}}));
            assert_eq!(
                app.receipt(turn.id)
                    .unwrap()
                    .decisions
                    .last()
                    .unwrap()
                    .state,
                DecisionState::Delivered
            );
            turn.record_file_event("item/completed", &event, &mut proposals)
                .unwrap();
        }
        assert_ne!(identities[0], identities[1]);
        native.terminate().await.unwrap();
    }

    #[test]
    fn connected_decision_capacity_counts_only_in_flight_requests() {
        let (_dir, app, receipt) = fixture(true, "#!/bin/sh\nexit 0\n");
        let record = |id| {
            let current = app.receipt(&receipt.id).unwrap();
            let decision = crate::codex_protocol::native_decision(
                &current,
                &receipt.generation,
                "thread",
                "turn",
                &file_request(id, id),
            )
            .unwrap();
            crate::codex_protocol::record_decision(&app, decision).unwrap()
        };
        for n in 1..=64 {
            assert_eq!(record(n), None);
            let current = app.receipt(&receipt.id).unwrap();
            assert_eq!(current.decisions.len(), n);
            assert_eq!(crate::native_approval::at_capacity(&current), n == 64);
        }
        let before = app.receipt(&receipt.id).unwrap().decisions;
        assert_eq!(record(65), Some(crate::native_approval::CAPACITY_DENIAL));
        assert_eq!(app.receipt(&receipt.id).unwrap().decisions, before);
        app.change(&receipt.id, |r| {
            r.decisions[0].state = DecisionState::Settled;
            r.decisions[1].state = DecisionState::Delivered;
            r.decisions[2].state = DecisionState::Responded;
            r.decisions[3].state = DecisionState::Dispatching;
        })
        .unwrap();
        assert_eq!(record(65), None);
        assert_eq!(record(66), None);
        assert_eq!(record(67), Some(crate::native_approval::CAPACITY_DENIAL));
    }

    #[test]
    fn native_parameters_reject_serialized_overflow_at_each_method_limit() {
        let (_dir, app, receipt) = fixture(true, "#!/bin/sh\nexit 0\n");
        let turn = native_turn(&app, &receipt);
        for (method, max_bytes) in [
            ("item/commandExecution/requestApproval", 64 * 1024),
            ("item/fileChange/requestApproval", 8 * 1024 * 1024),
        ] {
            let mut request = json!({"id":1,"method":method,"params":{
                "threadId":"thread","turnId":"turn","itemId":"file-1","reason":""
            }});
            let overhead = request["params"].to_string().len();
            let exact = format!(
                "{}{}",
                "\n".repeat((max_bytes - overhead) / 2),
                "x".repeat((max_bytes - overhead) % 2)
            );
            request["params"]["reason"] = json!(exact);
            let draft = |value: &Value| {
                crate::codex_protocol::native_decision(
                    &receipt,
                    turn.generation,
                    turn.thread,
                    turn.turn_id,
                    value,
                )
            };
            assert!(draft(&request).is_ok());
            request["params"]["reason"] = json!(format!("{exact}x"));
            assert_eq!(
                draft(&request).err().as_deref(),
                Some("Oversized native action")
            );
            assert!(app.receipt(turn.id).unwrap().decisions.is_empty());
        }
    }

    fn queue_hint_script() -> &'static str {
        r#"#!/usr/bin/env python3
import sys, json, pathlib, threading, time
root = pathlib.Path(__file__).parent
wire = root / "wire.jsonl"
def watch_complete():
    while True:
        if (root / "finish-turn").exists():
            print(json.dumps({"method": "turn/completed", "params": {"threadId": "thread", "turn": {"id": "turn", "status": "completed"}}}), flush=True)
            return
        time.sleep(0.01)
threading.Thread(target=watch_complete, daemon=True).start()
for line in sys.stdin:
    v = json.loads(line)
    with wire.open("a") as f:
        f.write(line)
    m = v.get("method")
    if m == "turn/steer":
        if (root / "nack-hint").exists() and v.get("id", "").startswith("deck-queue-hint-"):
            print(json.dumps({"id": v["id"], "error": {"code": -32600, "message": "busy"}}), flush=True)
            if (root / "late-hint-ack").exists():
                print(json.dumps({"id": v["id"], "result": {"turnId": "old-turn"}}), flush=True)
        else:
            print(json.dumps({"id": v["id"], "result": {"turnId": v["params"]["expectedTurnId"]}}), flush=True)
        if (root / "complete-after-hint").exists() and v.get("id", "").startswith("deck-queue-hint-"):
            print(json.dumps({"method": "turn/completed", "params": {"threadId": "thread", "turn": {"id": "turn", "status": "completed"}}}), flush=True)
    elif m == "turn/interrupt":
        print(json.dumps({"id": v["id"], "result": {}}), flush=True)
        print(json.dumps({"method": "turn/completed", "params": {"threadId": "thread", "turn": {"id": "turn", "status": "interrupted"}}}), flush=True)
"#
    }

    fn read_wire(dir: &tempfile::TempDir) -> Vec<Value> {
        let path = dir.path().join("wire.jsonl");
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        raw.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn hint_steers(dir: &tempfile::TempDir) -> Vec<Value> {
        read_wire(dir)
            .into_iter()
            .filter(|v| {
                v["method"] == "turn/steer"
                    && v["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("deck-queue-hint-"))
            })
            .collect()
    }

    fn queue_user_input(app: &App, session: &str, id: &str, prompt: &str) -> Receipt {
        let mut store = app.store.lock().unwrap();
        let submit = serde_json::from_value(json!({
            "api": API, "id": id, "session": session,
            "prompt": prompt, "mode": "session_v1", "queue": true
        }))
        .unwrap();
        store.admit(&submit).unwrap()
    }

    fn steerable_fixture(connected: bool) -> (tempfile::TempDir, App, Receipt) {
        let (dir, app, mut receipt) = fixture(connected, queue_hint_script());
        if connected {
            receipt.can_steer = true;
            let mut store = app.store.lock().unwrap();
            let mut session = store.session_by_id("approval-session").unwrap();
            let mut members = session.contract.as_mut().unwrap().members.clone();
            members.insert(
                "investigate".into(),
                serde_json::from_value(json!({"runnerId": "codex", "modelId": "gpt-6.1-sol"})).unwrap(),
            );
            session.contract.as_mut().unwrap().members = members;
            store.save_session(&session).unwrap();
            if let Some(c) = receipt.configuration.as_mut().and_then(|c| c.session_contract.as_mut()) {
                c.members = session.contract.unwrap().members;
            }
            store.save(&mut receipt).unwrap();
        }
        (dir, app, receipt)
    }

    // Protects the first turn of a backlog from an immediate yield instruction.
    #[tokio::test(start_paused = true)]
    async fn queue_hint_preserves_current_work_before_the_first_safe_handoff() {
        let (_dir, app, receipt) = steerable_fixture(true);
        let mut turn = native_turn(&app, &receipt);
        turn.can_steer = true;
        queue_user_input(&app, &receipt.session, "behind-active-turn", "Next request");
        let mut control = TurnControls::default();
        assert!(!turn.should_send_queue_hint(&receipt, &mut control));
        tokio::time::advance(Duration::from_secs(11)).await;
        assert!(turn.should_send_queue_hint(&receipt, &mut control));
    }

    // Protects idle turns from doing a second queue probe on every control tick.
    #[tokio::test(start_paused = true)]
    async fn queue_hint_throttles_idle_probes_without_losing_followups() {
        let (_dir, app, receipt) = steerable_fixture(true);
        let mut turn = native_turn(&app, &receipt);
        turn.can_steer = true;
        let mut control = TurnControls::default();
        tokio::time::advance(Duration::from_secs(11)).await;
        assert!(!turn.should_send_queue_hint(&receipt, &mut control));
        queue_user_input(&app, &receipt.session, "after-idle", "Next request");
        tokio::time::advance(Duration::from_millis(100)).await;
        assert!(!turn.should_send_queue_hint(&receipt, &mut control));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(turn.should_send_queue_hint(&receipt, &mut control));
    }

    // Protects exact-turn delivery, payload separation and coalescing despite late replies.
    #[tokio::test]
    async fn queue_hint_signals_busy_lead_once_for_queued_user_input_and_ignores_bad_acks() {
        let (dir, app, receipt) = steerable_fixture(true);
        std::fs::write(dir.path().join("nack-hint"), "").unwrap();
        std::fs::write(dir.path().join("late-hint-ack"), "").unwrap();
        {
            let mut store = app.store.lock().unwrap();
            let other = serde_json::from_value(json!({
                "api": API, "id": "other-session", "title": "Other",
                "members": {"lead": {"runnerId": "codex", "modelId": "gpt-6.1-sol"}}
            }))
            .unwrap();
            store.create_session(&other).unwrap();
        }
        let mut turn = native_turn(&app, &receipt);
        turn.can_steer = true;
        let mut native = Native::start(&app.binary).await.unwrap();
        let (_tx, mut rx) = watch::channel(false);
        let completed = {
            let receive = turn.receive(&mut native, None, &receipt.attempt, receipt.text.len(), false, &mut rx);
            tokio::pin!(receive);
            let first_secret = "Secret user follow-up payload";
            let observe = async {
                // Move the timer past startup while retaining real subprocess I/O.
                tokio::task::yield_now().await;
                tokio::time::pause();
                tokio::time::advance(QUEUE_HINT_GRACE).await;
                tokio::time::resume();
                tokio::time::sleep(Duration::from_millis(250)).await;
                assert!(read_wire(&dir).is_empty(), "idle turn must not receive hint");

                queue_user_input(&app, "other-session", "other-queued", "Unrelated secret");
                tokio::time::sleep(Duration::from_millis(250)).await;
                assert!(read_wire(&dir).is_empty(), "unrelated session must not trigger hint");

                let first = queue_user_input(&app, "approval-session", "queued-first", first_secret);
                let hint = tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        let steers = hint_steers(&dir);
                        if !steers.is_empty() {
                            break steers;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("busy steerable Codex Lead should receive a queue wake-up hint");
                assert_eq!(hint.len(), 1);
                let msg = &hint[0];
                assert_eq!(msg["params"]["threadId"], "thread");
                assert_eq!(msg["params"]["expectedTurnId"], "turn");
                let client_id = msg["params"]["clientUserMessageId"].as_str().unwrap();
                assert!(uuid::Uuid::parse_str(client_id).is_ok());
                let text = msg["params"]["input"][0]["text"].as_str().unwrap();
                assert!(!text.contains(first_secret));
                assert!(!text.contains("queued-first"));
                assert!(!text.contains("Unrelated secret"));
                let lowered = text.to_lowercase();
                assert!(lowered.contains("queue") || lowered.contains("pending"));
                assert!(lowered.contains("yield"));
                assert!(lowered.contains("poll"));
                assert!(lowered.contains("no new user"));

                let second = queue_user_input(&app, "approval-session", "queued-second", "Second secret");
                tokio::time::sleep(Duration::from_millis(300)).await;
                assert_eq!(hint_steers(&dir).len(), 1, "hints must coalesce to one per turn");

                let store_check = app.store.lock().unwrap();
                let after_first = store_check.get(&first.id).unwrap().unwrap();
                let after_second = store_check.get(&second.id).unwrap().unwrap();
                assert_eq!(after_first.phase, Phase::Queued);
                assert_eq!(after_second.phase, Phase::Queued);
                assert!(after_first.dispatch_ms.is_none() && after_first.steered_to.is_none());
                assert!(after_second.dispatch_ms.is_none() && after_second.steered_to.is_none());
                let root_now = store_check.get("approval-root").unwrap().unwrap();
                assert!(root_now.steering.is_empty());
                assert_eq!(root_now.phase, Phase::Running);
                drop(store_check);
                std::fs::write(dir.path().join("finish-turn"), "").unwrap();
            };
            tokio::select! {
                result = &mut receive => panic!("turn exited before observation completed: {result:?}"),
                () = observe => tokio::time::timeout(Duration::from_secs(2), &mut receive)
                    .await
                    .expect("turn should complete cleanly after negative and late hint acks")
                    .expect("negative and late hint acks must not fail the active turn"),
            }
        };
        assert!(!completed);
        assert_eq!(app.receipt("approval-root").unwrap().phase, Phase::Completed);
        native.terminate().await.unwrap();
    }

    // Protects the durable outcome when the native runner rejects a hint.
    #[tokio::test]
    async fn queue_hint_signals_queued_member_outcome_and_yields_cleanly() {
        let (dir, app, receipt) = steerable_fixture(true);
        std::fs::write(dir.path().join("nack-hint"), "").unwrap();
        std::fs::write(dir.path().join("complete-after-hint"), "").unwrap();
        let task_id = {
            let mut store = app.store.lock().unwrap();
            let delegated = crate::session_tasks::tool(
                &mut store,
                "approval-root",
                "deck_delegate",
                &json!({"agent": "investigate", "task": "Inspect sensitive target"}),
                "delegate-hint-test",
            )
            .unwrap();
            let id = delegated["taskId"].as_str().unwrap().to_owned();
            let mut task = store.task(&id).unwrap();
            let attempt = &mut task.attempts[0];
            attempt.phase = Phase::Completed;
            attempt.settled_ms = Some(crate::now());
            attempt.report = Some(deck2_shared::TaskReport {
                attempt: attempt.id.clone(),
                digest: crate::tasks::digest(b"Sensitive member evidence"),
                text: "Sensitive member evidence".into(),
            });
            let attempt_id = attempt.id.clone();
            store.save_normal_task(&task).unwrap();
            store.enqueue_task_outcome(&id, &attempt_id).unwrap();
            id
        };
        let mut turn = native_turn(&app, &receipt);
        turn.can_steer = true;
        let mut native = Native::start(&app.binary).await.unwrap();
        let (_tx, mut rx) = watch::channel(false);
        let result = tokio::time::timeout(QUEUE_HINT_GRACE + Duration::from_secs(3),
            turn.receive(&mut native, None, &receipt.attempt, receipt.text.len(), false, &mut rx),
        )
        .await
        .expect("busy steerable Codex Lead should yield after outcome queue hint")
        .expect("negative hint ack must not fail the active turn");
        assert!(!result);
        let steers = hint_steers(&dir);
        assert_eq!(steers.len(), 1);
        let text = steers[0]["params"]["input"][0]["text"].as_str().unwrap();
        assert!(!text.contains("Sensitive member evidence"));
        assert!(!text.contains("Inspect sensitive target"));
        assert!(!text.contains(&task_id));
        let outcome = app
            .store
            .lock()
            .unwrap()
            .pending_receipts()
            .unwrap()
            .into_iter()
            .find(|r| r.continuation.is_some())
            .unwrap();
        assert_eq!(outcome.phase, Phase::Queued);
        assert!(outcome.dispatch_ms.is_none());
        native.terminate().await.unwrap();
    }

    // Protects explicit controls and recovery of adopted work across interruption.
    #[tokio::test]
    async fn queue_hint_skips_ineligible_states_and_preserves_explicit_steering_and_approvals() {
        // 1. Non-steerable Codex turn (can_steer = false)
        {
            let (dir, app, receipt) = steerable_fixture(true);
            queue_user_input(&app, "approval-session", "q-non-steerable", "Wait");
            let mut turn = native_turn(&app, &receipt);
            turn.can_steer = false;
            let mut native = Native::start(&app.binary).await.unwrap();
            let (_tx, mut rx) = watch::channel(false);
            let _ = tokio::time::timeout(
                Duration::from_millis(250),
                turn.receive(&mut native, None, &receipt.attempt, receipt.text.len(), false, &mut rx),
            )
            .await;
            assert!(hint_steers(&dir).is_empty(), "non-steerable turn must not get hint");
            native.terminate().await.unwrap();
        }
        // 2. Non-session_v1 turn
        {
            let (dir, app, receipt) = steerable_fixture(false);
            let mut turn = native_turn(&app, &receipt);
            turn.can_steer = true;
            let mut native = Native::start(&app.binary).await.unwrap();
            let (_tx, mut rx) = watch::channel(false);
            let _ = tokio::time::timeout(
                Duration::from_millis(250),
                turn.receive(&mut native, None, &receipt.attempt, receipt.text.len(), false, &mut rx),
            )
            .await;
            assert!(hint_steers(&dir).is_empty(), "non-session_v1 turn must not get hint");
            native.terminate().await.unwrap();
        }
        // 3. Pending approval defers hint until decision is resolved and delivered
        {
            let (dir, app, receipt) = steerable_fixture(true);
            queue_user_input(&app, "approval-session", "q-during-approval", "Next");
            let decision = {
                let current = app.receipt(&receipt.id).unwrap();
                crate::codex_protocol::native_decision(
                    &current,
                    &receipt.generation,
                    "thread",
                    "turn",
                    &file_request(42, 42),
                )
                .unwrap()
            };
            crate::codex_protocol::record_decision(&app, decision).unwrap();
            let mut turn = native_turn(&app, &receipt);
            turn.can_steer = true;
            let mut native = Native::start(&app.binary).await.unwrap();
            let (tx, rx) = watch::channel(false);
            let mut control = TurnControls {
                next_hint_check: Some(tokio::time::Instant::now()),
                ..TurnControls::default()
            };
            let sleep = tokio::time::sleep(Duration::from_secs(10));
            tokio::pin!(sleep);
            turn.poll_controls(&mut native, &rx, &mut control, sleep.as_mut())
                .await
                .unwrap();
            assert!(hint_steers(&dir).is_empty(), "pending approval must defer hint");
            app.change(&receipt.id, |r| {
                r.decisions[0].state = DecisionState::Delivered;
            })
            .unwrap();
            turn.poll_controls(&mut native, &rx, &mut control, sleep.as_mut())
                .await
                .unwrap();
            let steers = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let s = hint_steers(&dir);
                    if !s.is_empty() {
                        break s;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("hint should fire after approval is delivered");
            assert_eq!(steers.len(), 1);
            let _ = tx.send(true);
            turn.poll_controls(&mut native, &rx, &mut control, sleep.as_mut())
                .await
                .unwrap();
            assert_eq!(app.receipt(&receipt.id).unwrap().phase, Phase::Cancelling);
            assert_eq!(hint_steers(&dir).len(), 1);
            native.terminate().await.unwrap();
        }
        // 4. Explicit Send now pending/dispatching takes priority over queue hint
        {
            let (dir, app, receipt) = steerable_fixture(true);
            let source = queue_user_input(&app, "approval-session", "q-explicit-steer", "Explicit text");
            app.change(&receipt.id, |r| {
                r.steering.push(deck2_shared::SteeringReceipt {
                    command: deck2_shared::SteeringCommand {
                        id: uuid::Uuid::new_v4().to_string(),
                        session: "approval-session".into(),
                        thread_id: "thread".into(),
                        expected_turn_id: "turn".into(),
                        text: "Explicit text".into(),
                    },
                    state: deck2_shared::SteeringState::Pending,
                    admitted_ms: crate::now(),
                    queued_source: Some(deck2_shared::QueuedSteeringSource {
                        id: source.id.clone(),
                        attempt: source.attempt.clone(),
                    }),
                    resend_requested: false,
                });
            })
            .unwrap();
            let mut turn = native_turn(&app, &receipt);
            turn.can_steer = true;
            let mut native = Native::start(&app.binary).await.unwrap();
            let (_tx, rx) = watch::channel(false);
            let mut control = TurnControls {
                next_hint_check: Some(tokio::time::Instant::now()),
                ..TurnControls::default()
            };
            let sleep = tokio::time::sleep(Duration::from_secs(10));
            tokio::pin!(sleep);
            turn.poll_controls(&mut native, &rx, &mut control, sleep.as_mut())
                .await
                .unwrap();
            let wire = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let wire = read_wire(&dir);
                    if wire.iter().any(|v| {
                        v["method"] == "turn/steer"
                            && v["id"]
                                .as_str()
                                .is_some_and(|id| id.starts_with("deck-steer-"))
                    }) {
                        break wire;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "explicit Send now must dispatch normally; wire={:?} steering={:?}",
                    read_wire(&dir),
                    app.receipt(&receipt.id).unwrap().steering
                )
            });
            assert!(
                wire.iter().any(|v| v["method"] == "turn/steer"
                    && v["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("deck-steer-"))),
                "explicit Send now must dispatch normally"
            );
            assert!(hint_steers(&dir).is_empty(), "queue hint must not fire alongside explicit Send now");
            native.terminate().await.unwrap();
        }
        // 5. Already-integrated member outcome does not trigger a wake-up hint
        {
            let (dir, app, receipt) = steerable_fixture(true);
            {
                let mut store = app.store.lock().unwrap();
                let mut prior = store
                    .admit(&serde_json::from_value(json!({
                        "api": API, "id": "prior-completed-lead", "session": "approval-session",
                        "prompt": "Prior turn", "mode": "session_v1", "queue": true
                    }))
                    .unwrap())
                    .unwrap();
                prior.phase = Phase::Running;
                store.save(&mut prior).unwrap();
                let delegated = crate::session_tasks::tool(
                    &mut store,
                    "prior-completed-lead",
                    "deck_delegate",
                    &json!({"agent": "investigate", "task": "Already integrated task"}),
                    "delegate-integrated",
                )
                .unwrap();
                let id = delegated["taskId"].as_str().unwrap().to_owned();
                let mut task = store.task(&id).unwrap();
                let attempt = &mut task.attempts[0];
                attempt.phase = Phase::Completed;
                attempt.settled_ms = Some(crate::now());
                attempt.report = Some(deck2_shared::TaskReport {
                    attempt: attempt.id.clone(),
                    digest: crate::tasks::digest(b"Done"),
                    text: "Done".into(),
                });
                let attempt_id = attempt.id.clone();
                store.save_normal_task(&task).unwrap();
                store.enqueue_task_outcome(&id, &attempt_id).unwrap();
                let report = crate::session_tasks::tool(
                    &mut store,
                    "prior-completed-lead",
                    "deck_task_result",
                    &json!({"taskId": id, "attempt": 1}),
                    "read-integrated",
                )
                .unwrap();
                crate::session_tasks::tool(
                    &mut store,
                    "prior-completed-lead",
                    "deck_task_integrate",
                    &json!({"taskId": id, "attempt": 1, "state": "integrated", "note": "Reviewed", "evidenceSeqs": report["evidenceSeqs"]}),
                    "integrate-done",
                )
                .unwrap();
                let outcome = store.pending_receipts().unwrap().into_iter()
                    .find(|r| r.continuation.is_some()).unwrap();
                assert!(!store.outcome_already_integrated(&outcome).unwrap(),
                    "a crash before Lead settlement must preserve recovery");
                assert!(!store.has_queued_session_work(&prior).unwrap(),
                    "a running Lead must not be nudged about its own adoption");
                assert!(store.has_queued_session_work(&receipt).unwrap(),
                    "another Lead must still see the unsettled adoption");
                prior.phase = Phase::Completed;
                store.save(&mut prior).unwrap();
            }
            let mut turn = native_turn(&app, &receipt);
            turn.can_steer = true;
            let mut native = Native::start(&app.binary).await.unwrap();
            let (_tx, rx) = watch::channel(false);
            let mut control = TurnControls {
                next_hint_check: Some(tokio::time::Instant::now()),
                ..TurnControls::default()
            };
            let sleep = tokio::time::sleep(Duration::from_secs(10));
            tokio::pin!(sleep);
            turn.poll_controls(&mut native, &rx, &mut control, sleep.as_mut())
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert!(
                !app.store
                    .lock()
                    .unwrap()
                    .has_queued_session_work(&receipt)
                    .unwrap(),
                "already-integrated outcome must not count as pending queued work"
            );
            assert!(hint_steers(&dir).is_empty(), "already-integrated outcome must not trigger hint");
            native.terminate().await.unwrap();
        }
    }
}
