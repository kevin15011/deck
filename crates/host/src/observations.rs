//! Native observations are scoped by the already admitted execution, never by model names.
use crate::runner_compaction;
use deck2_shared::{ContextState, TurnUsage};
use serde_json::Value;

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

fn count(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| *n <= 9_007_199_254_740_991)
}

fn turn_usage(
    basis: &str,
    usage: &Value,
    thread: &str,
    turn: &str,
    attempt: &str,
    model: Option<&str>,
) -> Option<TurnUsage> {
    if ![thread, turn, attempt].into_iter().all(valid_id) {
        return None;
    }
    // Claude's bridge normalizes its snake_case SDK counters to ACP field names.
    let (read, write, thought) = if basis == "codex-last" {
        (
            "cachedInputTokens",
            "cacheWriteInputTokens",
            "reasoningOutputTokens",
        )
    } else {
        ("cachedReadTokens", "cachedWriteTokens", "thoughtTokens")
    };
    let counts = [
        "inputTokens",
        read,
        write,
        "outputTokens",
        thought,
        "totalTokens",
    ]
    .map(|k| count(&usage[k]));
    if counts.iter().all(Option::is_none) {
        return None;
    }
    let [
        input_tokens,
        cached_read_tokens,
        cached_write_tokens,
        output_tokens,
        thought_tokens,
        total_tokens,
    ] = counts;
    let observed_ms = crate::now();
    if observed_ms > 8_640_000_000_000_000 {
        return None;
    }
    Some(TurnUsage {
        basis: basis.into(),
        input_tokens,
        cached_read_tokens,
        cached_write_tokens,
        output_tokens,
        thought_tokens,
        total_tokens,
        native_thread_id: thread.into(),
        native_turn_id: turn.into(),
        attempt: attempt.into(),
        model_id: model.filter(|s| valid_id(s)).map(str::to_owned),
        observed_ms,
    })
}

fn scope_usage(state: &mut ContextState, thread: Option<&str>, turn: Option<&str>, attempt: &str) {
    if state.compacted
        || state.turn_usage.as_ref().is_some_and(|u| {
            Some(u.native_thread_id.as_str()) != thread
                || Some(u.native_turn_id.as_str()) != turn
                || u.attempt != attempt
        })
    {
        state.turn_usage = None;
    }
}

pub(crate) fn handles(value: &Value) -> bool {
    value.get("id").is_none()
        && (value["method"] == "thread/tokenUsage/updated"
            || matches!(
                value["method"].as_str(),
                Some("item/started" | "item/completed")
            ) && value["params"]["item"]["type"] == "contextCompaction")
}

pub(crate) fn advances(value: &Value) -> bool {
    (matches!(
        value["method"].as_str(),
        Some(
            "item/agentMessage/delta"
                | "item/reasoning/textDelta"
                | "item/reasoning/summaryTextDelta"
        )
    ) && value["params"]["delta"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty()))
        || matches!(
            value["method"].as_str(),
            Some("item/started" | "item/completed")
        ) && value["params"]["item"]["type"] != "contextCompaction"
}

pub(crate) fn observe(
    state: &mut ContextState,
    value: &Value,
    thread: &str,
    turn: &str,
    attempt: &str,
    model: Option<&str>,
) {
    let p = &value["params"];
    if value.get("id").is_some()
        || p["threadId"] != thread
        || p["turnId"] != turn
        || thread.is_empty()
        || turn.is_empty()
        || thread.len() > 256
        || turn.len() > 256
        || thread.chars().chain(turn.chars()).any(char::is_control)
    {
        return;
    }
    if value["method"] == "item/started"
        && p["item"]["type"] == "contextCompaction"
        && p["item"]["id"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 256)
    {
        state.observation = None;
        state.turn_usage = None;
        state.compacted = true;
        state.compacting = p["item"]["id"].as_str().map(str::to_owned);
        return;
    }
    if advances(value)
        || value["method"] == "item/completed"
            && p["item"]["type"] == "contextCompaction"
            && state
                .compacting
                .as_deref()
                .is_some_and(|id| p["item"]["id"] == id)
    {
        state.compacting = None;
    }
    if value["method"] != "thread/tokenUsage/updated" || state.compacted {
        return;
    }
    let usage = &p["tokenUsage"];
    state.turn_usage = turn_usage("codex-last", &usage["last"], thread, turn, attempt, model);
    state.observation = Some(deck2_shared::ContextReading {
        basis: "codex-last-total".into(),
        tokens: count(&usage["last"]["totalTokens"]),
        capacity: count(&usage["modelContextWindow"]).filter(|n| *n > 0),
        compact_window: runner_compaction::Runner::Codex.window(),
        native_thread_id: thread.into(),
        native_turn_id: turn.into(),
        attempt: attempt.into(),
        model_id: model
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .map(str::to_owned),
        observed_ms: crate::now(),
    });
}

/// Claude Code reports its own current-request occupancy (`getContextUsage`, summary detail):
/// the last response's input + cache accounting plus local estimates, against the resolved
/// window. It is never cumulative billing. Missing or malformed fields leave the prior reading.
pub(crate) fn observe_claude(
    state: &mut ContextState,
    event: &Value,
    thread: &str,
    turn: &str,
    attempt: &str,
    model: Option<&str>,
) {
    if event["session_id"] != thread || ![thread, turn, attempt].into_iter().all(valid_id) {
        return;
    }
    // Compaction boundary: earlier readings no longer describe the window.
    if event["type"] == "context_reset" {
        state.observation = None;
        state.turn_usage = None;
        return;
    }
    if event["type"] == "turn_usage" {
        state.turn_usage = turn_usage(
            "claude-result",
            &event["usage"],
            thread,
            turn,
            attempt,
            model,
        );
        return;
    }
    if event["type"] != "context" {
        return;
    }
    let Some(tokens) = count(&event["tokens"]) else {
        return;
    };
    // An absent or invalid window stays unknown; it is never guessed.
    let capacity = count(&event["capacity"]).filter(|n| *n > 0);
    state.observation = Some(deck2_shared::ContextReading {
        basis: "claude-context-usage".into(),
        tokens: Some(tokens),
        capacity,
        compact_window: runner_compaction::Runner::Claude.window(),
        native_thread_id: thread.into(),
        native_turn_id: turn.into(),
        attempt: attempt.into(),
        model_id: event["model"]
            .as_str()
            .or(model)
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
            .map(str::to_owned),
        observed_ms: crate::now(),
    });
    state.compacted = false;
    state.compacting = None;
}

pub(crate) fn agy_has_usage(params: &Value) -> bool {
    let update = &params["update"];
    update["sessionUpdate"] == "usage_update"
        || agy_usage(params).is_some()
        || agy_usage(update).is_some()
}

pub(crate) fn agy_usage(payload: &Value) -> Option<&Value> {
    payload["_meta"]["antigravity"]
        .get("turnUsage")
        .filter(|u| u.is_object())
}

/// Only called after matching the response to the active session/prompt request.
pub(crate) fn agy_result(
    state: &mut ContextState,
    usage: &Value,
    thread: &str,
    turn: &str,
    attempt: &str,
    model: Option<&str>,
) {
    state.turn_usage = turn_usage("agy-turn", usage, thread, turn, attempt, model);
}

/// ACP reports window occupancy, independently of the prompt result's billing counters.
pub(crate) fn observe_agy(
    state: &mut ContextState,
    event: &Value,
    thread: &str,
    turn: &str,
    attempt: &str,
    model: Option<&str>,
) {
    let params = &event["params"];
    if event["method"] != "session/update" || params["sessionId"] != thread {
        return;
    }
    let update = &params["update"];
    if state.compacting.is_none()
        && let Some(usage) = agy_usage(params).or_else(|| agy_usage(update))
    {
        state.turn_usage = turn_usage("agy-turn", usage, thread, turn, attempt, model);
    }
    if update["sessionUpdate"] != "usage_update" {
        return;
    }
    let (Some(tokens), Some(capacity)) = (
        count(&update["used"]),
        count(&update["size"]).filter(|n| *n > 0),
    ) else {
        return;
    };
    *state = ContextState {
        turn_usage: state.turn_usage.take(),
        observation: Some(deck2_shared::ContextReading {
            basis: "agy-acp-usage".into(),
            tokens: Some(tokens),
            capacity: Some(capacity),
            compact_window: runner_compaction::Runner::Agy.window(),
            native_thread_id: thread.into(),
            native_turn_id: turn.into(),
            attempt: attempt.into(),
            model_id: model.map(str::to_owned),
            observed_ms: crate::now(),
        }),
        ..Default::default()
    };
}

/// Progressive transcript reads are exact session/task/attempt reads, never report retrieval/integration.
pub(crate) async fn transcript(
    axum::extract::State(app): axum::extract::State<crate::server::App>,
    axum::extract::Path((session, task, attempt)): axum::extract::Path<(String, String, String)>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let store = app.store.lock().unwrap();
    let task = match store.task(&task) {
        Ok(t) if t.session == session => t,
        _ => {
            return crate::server::problem(
                axum::http::StatusCode::NOT_FOUND,
                "transcript-unavailable",
                "Task is unavailable in this session.",
            );
        }
    };
    let a = match task.attempts.iter().find(|a| a.id == attempt) {
        Some(a) => a,
        None => {
            return crate::server::problem(
                axum::http::StatusCode::NOT_FOUND,
                "transcript-unavailable",
                "Attempt is unavailable.",
            );
        }
    };
    let offset = query
        .get("offset")
        .map(|v| v.parse::<usize>())
        .unwrap_or(Ok(0));
    let text = if a.text.is_empty() {
        a.report.as_ref().map(|r| r.text.as_str()).unwrap_or("")
    } else {
        &a.text
    };
    let offset = match offset {
        Ok(o) if o <= text.len() && text.is_char_boundary(o) => o,
        _ => {
            return crate::server::problem(
                axum::http::StatusCode::BAD_REQUEST,
                "transcript-cursor",
                "Invalid transcript cursor.",
            );
        }
    };
    let mut end = (offset + 32768).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    axum::Json(serde_json::json!({"session":session,"task":task.id,"attempt":attempt,"prompt":if offset==0 {Some(&a.prompt)}else{None},"text":&text[offset..end],"offset":offset,"nextOffset":end,"more":end<text.len(),"settled":!a.phase.active()})).into_response()
}

/// Assignment/release and retry boundaries also apply after restart, without rewriting history.
pub(crate) fn project(
    receipts: &mut [deck2_shared::Receipt],
    tasks: &mut [deck2_shared::Task],
    sessions: &[deck2_shared::Session],
) {
    for r in receipts {
        scope_usage(
            &mut r.context,
            r.thread.as_deref(),
            r.turn.as_deref(),
            &r.attempt,
        );
        if !r.phase.active() {
            r.context.compacting = None;
        }
        let session = sessions.iter().find(|s| s.id == r.session);
        let admitted = r
            .configuration
            .as_ref()
            .and_then(|c| c.session_contract.as_ref());
        let changed = match (session.and_then(|s| s.contract.as_ref()), admitted) {
            (Some(now), Some(then)) => {
                now.generation != then.generation
                    || now.members.get("lead") != then.members.get("lead")
            }
            (None, None) => false,
            _ => true,
        };
        if changed
            || session
                .and_then(|s| s.native.as_ref())
                .is_none_or(|n| Some(&n.thread) != r.thread.as_ref())
        {
            r.context = Default::default();
        }
    }
    for t in tasks {
        let current = sessions
            .iter()
            .find(|s| s.id == t.session)
            .and_then(|s| s.contract.as_ref())
            .and_then(|c| c.members.get(&t.owner));
        let latest = t.attempts.last().map(|a| a.id.clone());
        for a in &mut t.attempts {
            scope_usage(
                &mut a.context,
                a.native_session.as_deref(),
                a.native_message.as_deref(),
                &a.id,
            );
            if !a.phase.active() {
                a.context.compacting = None;
            }
            let admitted = a
                .configuration
                .as_ref()
                .and_then(|s| s.session_contract.as_ref())
                .and_then(|c| c.members.get(&t.owner));
            if Some(&a.id) != latest.as_ref() || current != admitted {
                a.context = Default::default();
            }
            // The workspace carries metadata/results; transcript text is read progressively.
            a.text.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn usage(thread: &str, turn: &str) -> Value {
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread,"turnId":turn,"tokenUsage":{"last":{"totalTokens":34794,"inputTokens":33000,"cachedInputTokens":32000,"outputTokens":1794,"reasoningOutputTokens":15},"total":{"totalTokens":9000000},"modelContextWindow":258400}}})
    }
    #[test]
    fn usage_is_scoped_and_never_fills_missing_counters() {
        let mut c = ContextState::default();
        observe(&mut c, &usage("t", "u"), "t", "u", "a", None);
        let wire = serde_json::to_value(&c).unwrap();
        assert_eq!(wire["turn_usage"]["cached_read_tokens"], 32000);
        assert_eq!(wire["turn_usage"]["input_tokens"], 33000);
        assert_eq!(wire["turn_usage"]["thought_tokens"], 15);
        assert_eq!(wire["turn_usage"]["total_tokens"], 34794);
        for (thread, turn, attempt) in [("other", "u", "a"), ("t", "old", "a"), ("t", "u", "b")] {
            let mut stale = c.clone();
            scope_usage(&mut stale, Some(thread), Some(turn), attempt);
            assert!(stale.turn_usage.is_none());
        }
        let mut partial = usage("t", "u");
        partial["params"]["tokenUsage"]["last"] = json!({"inputTokens":9007199254740992_u64,"cachedInputTokens":0,"outputTokens":-1,"reasoningOutputTokens":"10"});
        observe(&mut c, &partial, "t", "u", "a", Some("bad\n"));
        let wire = serde_json::to_value(&c).unwrap();
        assert_eq!(wire["turn_usage"]["cached_read_tokens"], 0);
        for key in [
            "input_tokens",
            "output_tokens",
            "thought_tokens",
            "model_id",
            "total_tokens",
        ] {
            assert!(wire["turn_usage"][key].is_null());
        }
    }

    #[test]
    fn readings_record_enabled_compaction_without_changing_reported_capacity() {
        let mut state = ContextState::default();
        observe(
            &mut state,
            &usage("thread", "turn"),
            "thread",
            "turn",
            "attempt",
            None,
        );
        let reading = state.observation.as_ref().unwrap();
        assert_eq!(
            (reading.capacity, reading.compact_window),
            (Some(258_400), Some(500_000))
        );

        let claude =
            json!({"type":"context","session_id":"thread","tokens":250000,"capacity":1048576});
        observe_claude(&mut state, &claude, "thread", "turn", "attempt", None);
        let reading = state.observation.as_ref().unwrap();
        assert_eq!(
            (reading.capacity, reading.compact_window),
            (Some(1_048_576), Some(500_000))
        );

        let agy = json!({"method":"session/update","params":{"sessionId":"thread","update":{"sessionUpdate":"usage_update","used":250000,"size":1048576}}});
        observe_agy(&mut state, &agy, "thread", "turn", "attempt", None);
        let reading = state.observation.unwrap();
        assert_eq!(
            (reading.capacity, reading.compact_window),
            (Some(1_048_576), Some(500_000))
        );
        let mut disabled = reading;
        disabled.compact_window = None;
        assert!(
            serde_json::to_value(disabled)
                .unwrap()
                .get("compact_window")
                .is_none()
        );
    }

    // Oracle: original mapper/projection. Cumulative totals and foreign turns never feed occupancy.
    #[test]
    fn current_identity_only_and_compaction_invalidates() {
        let mut c = ContextState::default();
        observe(
            &mut c,
            &usage("foreign", "turn"),
            "thread",
            "turn",
            "attempt",
            None,
        );
        assert!(c.observation.is_none());
        observe(
            &mut c,
            &usage("thread", "old"),
            "thread",
            "turn",
            "attempt",
            None,
        );
        assert!(c.observation.is_none());
        observe(
            &mut c,
            &usage("thread", "turn"),
            "thread",
            "turn",
            "attempt",
            Some("observed"),
        );
        let reading = c.observation.as_ref().unwrap();
        assert_eq!(reading.tokens, Some(34794));
        assert_eq!(reading.capacity, Some(258400));
        assert_eq!(reading.attempt, "attempt");
        assert!(c.turn_usage.is_some());
        observe(
            &mut c,
            &json!({"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"id":"compact","type":"contextCompaction"}}}),
            "thread",
            "turn",
            "attempt",
            None,
        );
        observe(
            &mut c,
            &usage("thread", "turn"),
            "thread",
            "turn",
            "attempt",
            None,
        );
        assert!(c.observation.is_none());
        assert!(c.turn_usage.is_none());
    }
    #[test]
    fn acp_and_claude_usage_do_not_replace_the_window() {
        let mut c = ContextState::default();
        let usage = json!({"inputTokens":5,"cachedReadTokens":90,"cachedWriteTokens":5,"outputTokens":50,"thoughtTokens":10,"totalTokens":150});
        let event = json!({"method":"session/update","params":{"sessionId":"t","update":{
            "sessionUpdate":"usage_update","used":123,"size":456,"_meta":{"antigravity":{"turnUsage":usage}}
        }}});
        observe_agy(&mut c, &event, "foreign", "u", "a", None);
        assert!(c.turn_usage.is_none());
        observe_agy(&mut c, &event, "t", "u", "a", None);
        let window = c.observation.clone();
        assert_eq!(window.as_ref().unwrap().tokens, Some(123));
        let acp = c.turn_usage.as_ref().unwrap();
        assert_eq!(
            (
                acp.input_tokens,
                acp.cached_read_tokens,
                acp.cached_write_tokens
            ),
            (Some(5), Some(90), Some(5))
        );
        assert_eq!(acp.total_tokens, Some(150));
        agy_result(&mut c, &json!({"inputTokens":15}), "t", "u", "a", None);
        assert_eq!(c.turn_usage.as_ref().unwrap().cached_read_tokens, None);
        assert_eq!(c.observation, window);
        let result = json!({"session_id":"t","type":"turn_usage","usage":{"inputTokens":25,"cachedReadTokens":0,"cachedWriteTokens":75}});
        observe_claude(&mut c, &result, "t", "u", "a", None);
        assert_eq!(c.observation, window);
        let claude = c.turn_usage.as_ref().unwrap();
        assert_eq!(
            (
                claude.input_tokens,
                claude.cached_read_tokens,
                claude.cached_write_tokens
            ),
            (Some(25), Some(0), Some(75))
        );
        observe_claude(
            &mut c,
            &json!({"type":"context_reset","session_id":"t"}),
            "t",
            "u",
            "a",
            None,
        );
        assert!(c.turn_usage.is_none());
    }

    #[test]
    fn release_assignment_retry_projection_survives_roundtrip() {
        let mut c = ContextState::default();
        observe(
            &mut c,
            &usage("thread", "turn"),
            "thread",
            "turn",
            "a1",
            None,
        );
        let mut receipt:deck2_shared::Receipt=serde_json::from_value(json!({"id":"r","session":"s","prompt":"p","phase":"completed","text":"result","detail":"","native_pid":null,"model":null,"thread":"thread","turn":"turn","accepted_ms":1,"handshake_ms":null,"dispatch_ms":1,"first_output_ms":1,"revision":1,"policy":"fixture","runner":"codex","delivery":"settled","context":c})).unwrap();
        receipt.attempt = "a1".into();
        let mut legacy = serde_json::to_value(&receipt).unwrap();
        legacy["context"]
            .as_object_mut()
            .unwrap()
            .remove("turn_usage");
        legacy["context"]["observation"]
            .as_object_mut()
            .unwrap()
            .remove("compact_window");
        let legacy: deck2_shared::Receipt = serde_json::from_value(legacy).unwrap();
        assert!(legacy.context.turn_usage.is_none());
        assert_eq!(legacy.context.observation.unwrap().compact_window, None);
        let mut session: deck2_shared::Session = serde_json::from_value(
            json!({"id":"s","title":"Session","native":{"thread":"thread","mode":"read_only"}}),
        )
        .unwrap();
        let mut tasks = vec![];
        project(
            std::slice::from_mut(&mut receipt),
            &mut tasks,
            std::slice::from_ref(&session),
        );
        assert!(receipt.context.turn_usage.is_some());
        assert!(receipt.context.observation.is_some());
        // Snapshot/reload preserves the exact observation; release clears only its current projection.
        let historical: deck2_shared::Receipt =
            serde_json::from_str(&serde_json::to_string(&receipt).unwrap()).unwrap();
        session.native = None;
        project(
            std::slice::from_mut(&mut receipt),
            &mut tasks,
            std::slice::from_ref(&session),
        );
        assert!(receipt.context.turn_usage.is_none());
        assert!(receipt.context.observation.is_none());
        assert!(historical.context.observation.is_some());
        let assignment = json!({"runnerId":"codex","modelId":"fixture"});
        let contract = json!({"version":1,"revision":1,"generation":1,"members":{"lead":assignment,"quality":assignment},"approvals":"relay","leadTask":"lead"});
        let attempt = json!({"id":"a1","context":c,"text":"live text","prompt":"Delegation","source_report":null,"phase":"completed","detail":"","requested_model":"fixture","observed_model":"fixture","provenance":{"runner":"codex","integration":"fixture","executable":"hash","storage":"fixture","content":"fixture"},"native_session":"thread","native_message":"turn","generation":"g","accepted_ms":1,"dispatch_ms":1,"acknowledgment_ms":1,"first_output_ms":1,"settled_ms":1,"cancel_requested":false,"report":null,"treatments":[],"configuration":{"session_contract":contract,"revision":1,"codex_executable":null,"definitions":[],"investigator":null,"exclusions":[],"delivery_observed":true}});
        let mut task:deck2_shared::Task=serde_json::from_value(json!({"id":"task","session":"s","root":"r","parent_attempt":"lead-attempt","owner":"quality","scope":[],"acceptance":"Review","revision":1,"attempts":[attempt]})).unwrap();
        session.contract = Some(serde_json::from_value(contract).unwrap());
        let mut retry = task.attempts[0].clone();
        retry.id = "a2".into();
        retry.context.observation.as_mut().unwrap().attempt = "a2".into();
        task.attempts.push(retry);
        project(
            &mut [],
            std::slice::from_mut(&mut task),
            std::slice::from_ref(&session),
        );
        assert!(task.attempts.iter().all(|a| a.context.turn_usage.is_none()));
        assert!(task.attempts[0].context.observation.is_none());
        assert!(task.attempts[1].context.observation.is_some());
        assert!(task.attempts[1].text.is_empty());
        session
            .contract
            .as_mut()
            .unwrap()
            .members
            .get_mut("quality")
            .unwrap()
            .model_id = "changed".into();
        project(
            &mut [],
            std::slice::from_mut(&mut task),
            std::slice::from_ref(&session),
        );
        assert!(task.attempts[1].context.observation.is_none());
    }
    // DAILY52-Q02: completion clears matching progress, never its invalidation fence.
    #[test]
    fn compaction_progress_is_keyed_and_completion_does_not_restore_reading() {
        let mut c = ContextState::default();
        let event = |method: &str, id: &str, turn: &str| json!({"method":method,"params":{"threadId":"thread","turnId":turn,"item":{"id":id,"type":"contextCompaction"}}});
        let send =
            |c: &mut ContextState, v: Value| observe(c, &v, "thread", "turn", "attempt", None);
        send(&mut c, usage("thread", "turn"));
        send(&mut c, event("item/started", "c1", "turn"));
        assert_eq!(serde_json::to_value(&c).unwrap()["compacting"], "c1");
        send(&mut c, event("item/completed", "c1", "old"));
        send(&mut c, event("item/completed", "foreign", "turn"));
        assert_eq!(serde_json::to_value(&c).unwrap()["compacting"], "c1");
        send(&mut c, event("item/completed", "c1", "turn"));
        let reload: ContextState =
            serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
        assert!(serde_json::to_value(&reload).unwrap()["compacting"].is_null());
        assert!(reload.compacted && reload.observation.is_none());
        send(&mut c, usage("thread", "turn"));
        assert!(c.observation.is_none());
        send(&mut c, event("item/started", "c2", "turn"));
        send(
            &mut c,
            json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","delta":"later response"}}),
        );
        send(&mut c, event("item/completed", "c1", "turn"));
        assert!(
            serde_json::to_value(&c).unwrap()["compacting"].is_null(),
            "later response remains authoritative"
        );
        assert!(ContextState::default().observation.is_none());
    }
    #[test]
    fn malformed_counts_are_unknown_not_zero() {
        let mut c = ContextState::default();
        let mut v = usage("thread", "turn");
        v["params"]["tokenUsage"]["last"]["totalTokens"] = json!(3.5);
        v["params"]["tokenUsage"]["modelContextWindow"] = json!(0);
        observe(&mut c, &v, "thread", "turn", "attempt", None);
        let reading = c.observation.unwrap();
        assert_eq!(reading.tokens, None);
        assert_eq!(reading.capacity, None);
    }

    // Protects Claude context: partial/malformed/foreign frames never replace a good reading,
    // and a post-compaction reading supersedes the cleared state. Oracle: SDK
    // getContextUsage contract (integer totalTokens, positive rawMaxTokens, exact session).
    #[test]
    fn claude_reading_requires_complete_exact_data_and_latest_wins() {
        let frame = |tokens: Value, capacity: Value, session: &str| json!({"type":"context","session_id":session,"tokens":tokens,"capacity":capacity,"model":"m"});
        let mut c = ContextState::default();
        observe_claude(
            &mut c,
            &frame(json!(40000), json!(200000), "thread"),
            "thread",
            "turn",
            "attempt",
            None,
        );
        let good = c.observation.clone().unwrap();
        assert_eq!(
            (good.basis.as_str(), good.tokens, good.capacity),
            ("claude-context-usage", Some(40000), Some(200000))
        );
        assert_eq!(
            (good.native_turn_id.as_str(), good.model_id.as_deref()),
            ("turn", Some("m"))
        );
        for bad in [
            frame(json!(null), json!(200000), "thread"),
            frame(json!(-1), json!(200000), "thread"),
            frame(json!(1.5), json!(200000), "thread"),
            frame(json!(1), json!(200000), "foreign"),
        ] {
            observe_claude(&mut c, &bad, "thread", "turn", "attempt", None);
            assert_eq!(c.observation.as_ref(), Some(&good));
        }
        // A missing or invalid window keeps valid tokens and leaves capacity unknown.
        for window in [
            json!(null),
            json!(0),
            json!("200000"),
            json!(9_007_199_254_740_992u64),
        ] {
            let mut t = ContextState::default();
            observe_claude(
                &mut t,
                &frame(json!(7), window, "thread"),
                "thread",
                "turn",
                "attempt",
                None,
            );
            let r = t.observation.unwrap();
            assert_eq!((r.tokens, r.capacity), (Some(7), None));
        }
        observe_claude(
            &mut c,
            &json!({"type":"context_reset","session_id":"foreign"}),
            "thread",
            "turn",
            "attempt",
            None,
        );
        assert_eq!(c.observation.as_ref(), Some(&good));
        observe_claude(
            &mut c,
            &frame(json!(1), json!(200000), "thread"),
            "thread",
            "",
            "attempt",
            None,
        );
        assert_eq!(c.observation.as_ref(), Some(&good));
        observe_claude(
            &mut c,
            &json!({"type":"context_reset","session_id":"thread"}),
            "thread",
            "turn",
            "attempt",
            None,
        );
        assert!(c.observation.is_none());
        c.compacted = true;
        observe_claude(
            &mut c,
            &frame(json!(9000), json!(200000), "thread"),
            "thread",
            "turn",
            "attempt",
            None,
        );
        assert_eq!(
            (c.observation.unwrap().tokens, c.compacted),
            (Some(9000), false)
        );
    }
}
