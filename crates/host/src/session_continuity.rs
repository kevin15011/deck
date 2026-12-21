//! A local correction can retain its assigned transcript if the previous
//! attempt is compatible and has headroom. Occupancy is a scheduling hint,
//! never a qualified compaction bound for imported tasks or overrides.
use crate::codex_protocol::native_model_id;
use deck2_shared::{Task, TaskAttempt};
use serde_json::{Value, json};
fn identity(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 256)
}
fn integer(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n <= 9_007_199_254_740_991)
}
pub(crate) fn input(v: &Value) -> bool {
    integer(&v["tokens"]).is_some()
        && [
            "codex-last-input",
            "claude-message-input",
            "opencode-verified-input",
        ]
        .contains(&v["basis"].as_str().unwrap_or(""))
        && ["nativeThreadId", "nativeTurnId", "modelId"]
            .iter()
            .all(|k| identity(&v[k]))
        && v["final"].is_boolean()
        && ["cachedReadTokens", "cacheWriteTokens"].iter().all(|k| {
            v.get(k).is_none_or(|n| {
                integer(n)
                    .zip(integer(&v["tokens"]))
                    .is_some_and(|(a, b)| a <= b)
            })
        })
}
fn automatic_predecessor_issue(
    p: &Value,
    now: &Value,
    policy: &Value,
    allow_adopted: bool,
) -> Option<&'static str> {
    if p["state"] != "completed" && p["stopOrigin"] != "user" && p["stopOrigin"] != "lead" {
        Some("non-operator-predecessor")
    } else if !allow_adopted && p["integrated"] == true {
        Some("latest-attempt-integrated")
    } else if p["endedAt"].as_u64().zip(now.as_u64()).is_none_or(|(at, now)| {
        now < at || now - at >= policy["autoNativeMaxAgeMs"].as_u64().unwrap_or(0)
    }) {
        Some("predecessor-age")
    } else {
        None
    }
}

const MAX_OCCUPANCY_PERCENT: u64 = 80;

fn local_correction(x: &Value, selection: &mut Value) -> &'static str {
    let prior = &x["predecessor"];
    let codex = x["runnerId"] == "codex";
    let reading = &x["occupancy"];
    let input_evidence = &prior["input"];
    selection["policy"] = json!({
        "mode":"local-correction", "handoffMaxBytes":32768,
        "maxOccupancyPercent":MAX_OCCUPANCY_PERCENT,
    });
    if prior["endedAt"].as_u64().zip(x["now"].as_u64()).is_none_or(|(at, now)| at > now) {
        return "predecessor-age";
    }
    if codex && (!input(input_evidence)
        || input_evidence["basis"] != "codex-last-input"
        || input_evidence["final"] != true
        || input_evidence["nativeThreadId"] != prior["nativeSessionId"]
        || input_evidence["nativeTurnId"] != prior["nativeTurnId"]
        || input_evidence["modelId"] != native_model_id(x["modelId"].as_str().unwrap_or_default()))
    {
        return "last-request-input-unknown";
    }
    // Claude and ACP already support transcript recovery without usage
    // telemetry. Codex requires both its exact input and model capacity.
    if codex || !reading.is_null() {
        let Some((used, window)) = integer(&reading["used"]).zip(integer(&reading["window"])) else {
            return "context-observation-unavailable";
        };
        let cap = window * MAX_OCCUPANCY_PERCENT / 100;
        selection["effectiveCap"] = json!(cap);
        selection["occupancy"] = reading.clone();
        if used >= cap || (codex && input_evidence["tokens"].as_u64().unwrap() >= cap) {
            return "effective-native-cap";
        }
    }
    selection["continuity"] = json!("native");
    match x["runnerId"].as_str() {
        Some("agy") => "eligible-completed-agy-member",
        Some("claude") => "eligible-completed-claude-member",
        _ => "eligible-automatic-native",
    }
}

pub(crate) fn select(x: &Value) -> Value {
    let request = x["request"].as_str().unwrap_or("auto");
    let justified = x["justification"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 512);
    let mut v = json!({"selectedAt":x["now"],"policy":{"mode":"policy","autoNativeMaxAgeMs":300000,"autoNativeMaxInputTokens":80000,"nativeHardCapInputTokens":160000,"handoffMaxBytes":32768},"override":if request=="native" {"refused"} else {"none"},"continuity":"reseeded"});
    if let Some(p) = x.get("policy").and_then(Value::as_object) {
        for (k, b) in p {
            v["policy"][k] = b.clone();
        }
    }
    let p = &x["predecessor"];
    let b = &x["bound"];
    let i = &p["input"];
    let local_member = x["localMemberPredecessor"].as_str();
    let completed_local_member = p["state"] == "completed"
        && local_member == Some("completed-local")
        && matches!(x["runnerId"].as_str(), Some("claude" | "agy" | "codex"));
    if input(i) {
        v["input"] = i.clone();
    }
    if !b.is_null() {
        v["bound"] = b.clone();
    }
    let reason = if x["role"] != "work" {
        if x["role"] == "review" {
            "assigned-review-role"
        } else {
            "unknown-assigned-role"
        }
    } else if request == "fresh" || v["policy"]["mode"] == "fresh" {
        "forced-fresh"
    } else if p.is_null() {
        "initial-attempt"
    } else if p["launched"] != true
        || p["nativeConfirmed"] != true
        || !identity(&p["nativeSessionId"])
        || !["completed", "cancelled", "interrupted", "failed"]
            .contains(&p["state"].as_str().unwrap_or(""))
    {
        "native-ownership-unproven"
    } else if p["state"] == "failed" {
        "failed-predecessor"
    } else if local_member == Some("incompatible") {
        "native-binding-mismatch"
    } else if completed_local_member && b.is_null()
        && (request == "auto" || x["runnerId"] != "codex")
    {
        if request == "native" && !justified {
            "native-justification-required"
        } else {
            let reason = local_correction(x, &mut v);
            if request == "native" && v["continuity"] == "native" {
                v["override"] = json!("granted");
                "justified-native-override"
            } else {
                reason
            }
        }
    } else if !input(i)
        || i["final"] != true
        || i["nativeThreadId"] != p["nativeSessionId"]
        || i["modelId"] != x["modelId"]
    {
        "last-request-input-unknown"
    } else if b["runnerId"] != x["runnerId"]
        || b["modelId"] != x["modelId"]
        || !["version", "configKey", "evidenceRef"]
            .iter()
            .all(|k| identity(&b[k]))
        || !["input", "input-equivalent"].contains(&b["basis"].as_str().unwrap_or(""))
        || integer(&b["inputSafeExclusiveCap"])
            .is_none_or(|n| n == 0 || integer(&b["triggerTokens"]).is_none_or(|t| n >= t))
    {
        "native-compaction-bound-unknown"
    } else {
        let cap = v["policy"]["nativeHardCapInputTokens"]
            .as_u64()
            .unwrap_or(0)
            .min(b["inputSafeExclusiveCap"].as_u64().unwrap());
        v["effectiveCap"] = json!(cap);
        if i["tokens"].as_u64().unwrap() >= cap {
            "effective-native-cap"
        } else if request == "native" {
            if !justified {
                "native-justification-required"
            } else {
                v["continuity"] = json!("native");
                v["override"] = json!("granted");
                "justified-native-override"
            }
        } else if let Some(reason) =
            automatic_predecessor_issue(p, &x["now"], &v["policy"], completed_local_member)
        {
            reason
        } else if i["tokens"].as_u64().unwrap()
            >= v["policy"]["autoNativeMaxInputTokens"]
                .as_u64()
                .unwrap_or(0)
        {
            "automatic-input-cap"
        } else {
            v["continuity"] = json!("native");
            "eligible-automatic-native"
        }
    };
    v["reason"] = json!(reason);
    v
}
pub(crate) fn predecessor(t: &Task, a: &TaskAttempt) -> Value {
    if let Some(p) = t.attempts.iter().take_while(|p| p.id != a.id).last() {
        let state: Value = p
            .structured
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(json!({}));
        json!({"state":p.phase,"endedAt":p.settled_ms,"launched":p.dispatch_ms.is_some(),"nativeConfirmed":p.acknowledgment_ms.is_some(),"nativeSessionId":p.native_session,"nativeTurnId":p.native_message,"input":state["requestInput"],"integrated":p.treatments.last().is_some_and(|t|t.disposition=="adopted"),"stopOrigin":state["stopOrigin"]})
    } else {
        t.original
            .as_ref()
            .map(|o| o.predecessor.clone())
            .unwrap_or(Value::Null)
    }
}
pub(crate) fn config_key(a: &TaskAttempt) -> String {
    crate::tasks::digest(
        serde_json::to_string(&(&a.configuration, &a.provenance))
            .unwrap()
            .as_bytes(),
    )
}
fn codex_compatible(t: &Task, prior: &TaskAttempt, next: &TaskAttempt) -> bool {
    use crate::member_integration::Integration;
    let (Some(old), Some(new)) = (&prior.configuration, &next.configuration) else { return false };
    let (Some(before), Some(after)) = (&old.session_contract, &new.session_contract) else { return false };
    Integration::for_attempt(t, prior) == Ok(Integration::Codex)
        && Integration::for_attempt(t, next) == Ok(Integration::Codex)
        && old.project == new.project
        && old.native == new.native
        && old.runner == new.runner
        && before.members.get(&t.owner) == after.members.get(&t.owner)
        && before.approvals == after.approvals
        && before.grants_revoked_at == after.grants_revoked_at
        && prior.provenance == next.provenance
        && prior.observed_model.as_deref() == Some(native_model_id(&next.requested_model))
}

// Only a reading from this exact turn can inform the next launch. A stale
// or invalidated observation is distinct from an optional absent reading.
fn occupancy(prior: &TaskAttempt, runner: &str) -> Value {
    let state = &prior.context;
    let invalid = || json!({"unavailable":true});
    if state.compacted || state.compacting.is_some() {
        return invalid();
    }
    let Some(reading) = &state.observation else { return Value::Null };
    let (basis, enabled) = match runner {
        "codex" => ("codex-last-total", crate::runner_compaction::codex_enabled()),
        "claude" => ("claude-context-usage", crate::runner_compaction::claude_enabled()),
        "agy" => ("agy-acp-usage", crate::runner_compaction::agy_enabled()),
        _ => return invalid(),
    };
    if reading.basis != basis || reading.attempt != prior.id
        || Some(&reading.native_thread_id) != prior.native_session.as_ref()
        || Some(&reading.native_turn_id) != prior.native_message.as_ref()
        || reading.model_id != prior.observed_model
    {
        return invalid();
    }
    let Some(capacity) = reading.capacity.filter(|v| *v > 0) else { return invalid() };
    let window = if enabled {
        capacity.min(reading.compact_window.unwrap_or(crate::runner_compaction::WINDOW)).min(crate::runner_compaction::WINDOW)
    } else {
        capacity
    };
    json!({"used":reading.tokens,"window":window})
}

pub(crate) fn launch(app: &crate::server::App, t: &Task, a: &TaskAttempt) -> Result<Value, String> {
    let state: Value = a
        .structured
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| "Corrupt continuity state")?
        .unwrap_or(json!({}));
    let role = if t.owner == "quality" {
        "review"
    } else {
        t.original
            .as_ref()
            .map(|o| o.continuity_role.as_str())
            .unwrap_or("work")
    };
    let bound: Option<Value> = {
        #[cfg(test)]
        {
            app.continuity_bound.lock().unwrap().clone()
        }
        #[cfg(not(test))]
        {
            let _ = app;
            None
        }
    };
    let runner=a.configuration.as_ref().and_then(|s|s.session_contract.as_ref()).and_then(|c|c.members.get(&t.owner)).map(|a|a.runner_id.as_str()).unwrap_or("codex");
    let version=a.configuration.as_ref().and_then(|s|s.native.as_ref()).map(|n|n.version.as_str()).unwrap_or("0.166.0");
    let bound = bound.filter(|b| b["version"] == version && b["configKey"] == config_key(a));
    let prior = t.attempts.iter().take_while(|p| p.id != a.id).last();
    let mut usage = Value::Null;
    let local_member_predecessor = prior.and_then(|p| {
        let compatible = match runner {
            "agy" => crate::agy::member::compatible_predecessor(t, p, a)
                && crate::agy::member::has_native_state(app, t, p),
            "claude" => crate::claude::member::compatible_predecessor(t, p, a),
            "codex" if bound.is_none() && state["continuity"].as_str().unwrap_or("auto") == "auto" => codex_compatible(t, p, a),
            _ => return None,
        };
        if !compatible {
            Some("incompatible")
        } else if p.phase == deck2_shared::Phase::Completed && !p.cancel_requested
            && p.report.as_ref().is_some_and(|r| r.attempt == p.id && !r.text.trim().is_empty())
        {
            usage = occupancy(p, runner);
            Some("completed-local")
        } else {
            Some("settled-local")
        }
    });
    let selection = select(
        &json!({"now":crate::now(),"role":role,"request":state["continuity"],"justification":state["continuityJustification"],"runnerId":runner,"modelId":a.requested_model,"bound":bound,"predecessor":predecessor(t,a),"localMemberPredecessor":local_member_predecessor,"occupancy":usage}),
    );
    Ok(selection)
}
/// Integration-normalized input evidence; no wire methods or native defaults.
pub(crate) enum InputObservation {
    Unchanged,
    Invalidated,
    Exact { tokens: u64, basis: &'static str },
}
/// Retain only exact request-input counters; finality is added after settlement.
pub(crate) fn observe(a: &mut TaskAttempt, observation: InputObservation) {
    let request_input = match observation {
        InputObservation::Unchanged => return,
        InputObservation::Invalidated => Value::Null,
        InputObservation::Exact { tokens, basis } => json!({"tokens":tokens,"basis":basis,"nativeThreadId":a.native_session,"nativeTurnId":a.native_message,"modelId":a.observed_model,"final":false}),
    };
    let mut state: Value = a.structured.as_deref()
        .and_then(|s| serde_json::from_str(s).ok()).unwrap_or(json!({}));
    state["requestInput"] = request_input;
    a.structured = Some(state.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    // Protects long-running local corrections, independent review and the
    // exclusive headroom boundary across the three resumable runners.
    #[test]
    fn hybrid_local_correction_uses_observed_headroom() {
        for runner in ["codex", "claude", "agy"] {
            let mut x = json!({
                "role":"work", "runnerId":runner, "modelId":"model", "now":9_000_000,
                "localMemberPredecessor":"completed-local",
                "occupancy":{"used":180000,"window":250000},
                "predecessor":{"state":"completed","integrated":true,"endedAt":500000,
                    "launched":true,"nativeConfirmed":true,"nativeSessionId":"thread",
                    "nativeTurnId":"turn",
                    "input":{"tokens":179000,"basis":"codex-last-input","nativeThreadId":"thread",
                        "nativeTurnId":"turn","modelId":"model","final":true}}
            });
            assert_eq!(select(&x)["continuity"], "native", "{runner}");
            x["role"] = json!("review");
            assert_eq!(select(&x)["continuity"], "reseeded");
            x["role"] = json!("work");
            x["request"] = json!("fresh");
            assert_eq!(select(&x)["continuity"], "reseeded");
            x["request"] = json!("auto");
            x["occupancy"]["used"] = json!(200000);
            assert_eq!(select(&x)["continuity"], "reseeded");
            x["occupancy"]["used"] = json!(199999);
            assert_eq!(select(&x)["continuity"], "native");
            x["predecessor"]["endedAt"] = json!(9000001);
            assert_eq!(select(&x)["continuity"], "reseeded");
            x["predecessor"]["endedAt"] = json!(500000);
            x["predecessor"]["input"]["nativeTurnId"] = json!("other");
            if runner == "codex" {
                assert_eq!(select(&x)["continuity"], "reseeded");
                x["predecessor"]["input"]["nativeTurnId"] = json!("turn");
                x["modelId"] = json!("openai-codex/model");
                assert_eq!(select(&x)["continuity"], "native", "supported Codex alias");
                x["occupancy"] = Value::Null;
                assert_eq!(select(&x)["continuity"], "reseeded");
            }
            x["localMemberPredecessor"] = json!("incompatible");
            assert_eq!(select(&x)["continuity"], "reseeded");
        }
    }

    // Oracle: exact Deck1 selector order, including exclusive caps and override.
    #[test]
    fn original_selector_table() {
        let base = json!({"now":1000000,"role":"work","request":"auto","runnerId":"codex","modelId":"model","predecessor":{"state":"completed","endedAt":999999,"launched":true,"nativeConfirmed":true,"nativeSessionId":"thread","input":{"tokens":100,"basis":"codex-last-input","nativeThreadId":"thread","nativeTurnId":"turn","modelId":"model","final":true}},"bound":{"runnerId":"codex","modelId":"model","version":"0.166.0","configKey":"verified-config","inputSafeExclusiveCap":150000,"triggerTokens":160000,"basis":"input","evidenceRef":"fixture-qualified-bound"}});
        let cases: Vec<(&str, Value, &str, &str)> = vec![
            (
                "review",
                json!({"role":"review","request":"native"}),
                "assigned-review-role",
                "reseeded",
            ),
            (
                "unknown role",
                json!({"role":"unknown"}),
                "unknown-assigned-role",
                "reseeded",
            ),
            (
                "fresh",
                json!({"request":"fresh"}),
                "forced-fresh",
                "reseeded",
            ),
            (
                "initial",
                json!({"predecessor":null}),
                "initial-attempt",
                "reseeded",
            ),
            (
                "ownership",
                json!({"predecessor":{"nativeConfirmed":false}}),
                "native-ownership-unproven",
                "reseeded",
            ),
            (
                "failed",
                json!({"predecessor":{"state":"failed"}}),
                "failed-predecessor",
                "reseeded",
            ),
            (
                "nonfinal",
                json!({"predecessor":{"input":{"final":false}}}),
                "last-request-input-unknown",
                "reseeded",
            ),
            (
                "wrong thread",
                json!({"predecessor":{"input":{"nativeThreadId":"foreign"}}}),
                "last-request-input-unknown",
                "reseeded",
            ),
            (
                "wrong model",
                json!({"predecessor":{"input":{"modelId":"foreign"}}}),
                "last-request-input-unknown",
                "reseeded",
            ),
            (
                "no bound",
                json!({"bound":null}),
                "native-compaction-bound-unknown",
                "reseeded",
            ),
            (
                "wrong runner",
                json!({"bound":{"runnerId":"other"}}),
                "native-compaction-bound-unknown",
                "reseeded",
            ),
            (
                "exclusive cap",
                json!({"predecessor":{"input":{"tokens":150000}}}),
                "effective-native-cap",
                "reseeded",
            ),
            (
                "justification",
                json!({"request":"native"}),
                "native-justification-required",
                "reseeded",
            ),
            (
                "override",
                json!({"request":"native","justification":"Current work needs retained context"}),
                "justified-native-override",
                "native",
            ),
            (
                "system stop",
                json!({"predecessor":{"state":"interrupted","stopOrigin":"system"}}),
                "non-operator-predecessor",
                "reseeded",
            ),
            (
                "integrated",
                json!({"predecessor":{"integrated":true}}),
                "latest-attempt-integrated",
                "reseeded",
            ),
            (
                "adopted Claude",
                json!({"runnerId":"claude","localMemberPredecessor":"completed-local","bound":null,
                    "predecessor":{"integrated":true,"input":null}}),
                "eligible-completed-claude-member",
                "native",
            ),
            (
                "older adopted Claude",
                json!({"runnerId":"claude","localMemberPredecessor":"completed-local","bound":null,
                    "predecessor":{"integrated":true,"input":null,"endedAt":700000}}),
                "eligible-completed-claude-member",
                "native",
            ),
            (
                "unjustified explicit Claude",
                json!({"runnerId":"claude","localMemberPredecessor":"completed-local","bound":null,
                    "request":"native","predecessor":{"input":null}}),
                "native-justification-required",
                "reseeded",
            ),
            (
                "explicit Claude binding mismatch",
                json!({"runnerId":"claude","localMemberPredecessor":"incompatible","bound":null,
                    "request":"native","justification":"Correction requires the transcript","predecessor":{"input":null}}),
                "native-binding-mismatch",
                "reseeded",
            ),
            (
                "explicit Claude review",
                json!({"runnerId":"claude","localMemberPredecessor":"completed-local","bound":null,
                    "role":"review","request":"native","justification":"Use the transcript","predecessor":{"input":null}}),
                "assigned-review-role",
                "reseeded",
            ),
            (
                "age",
                json!({"predecessor":{"endedAt":700000}}),
                "predecessor-age",
                "reseeded",
            ),
            (
                "future",
                json!({"predecessor":{"endedAt":1000001}}),
                "predecessor-age",
                "reseeded",
            ),
            (
                "automatic cap",
                json!({"predecessor":{"input":{"tokens":80000}}}),
                "automatic-input-cap",
                "reseeded",
            ),
            ("eligible", json!({}), "eligible-automatic-native", "native"),
        ];
        fn merge(to: &mut Value, from: Value) {
            if let Value::Object(o) = from {
                for (k, v) in o {
                    if v.is_object() && to[&k].is_object() {
                        merge(&mut to[&k], v)
                    } else {
                        to[&k] = v;
                    }
                }
            } else {
                *to = from;
            }
        }
        for (label, delta, reason, continuity) in cases {
            let mut x = base.clone();
            merge(&mut x, delta);
            let s = select(&x);
            assert_eq!(s["reason"], reason, "{label}");
            assert_eq!(s["continuity"], continuity, "{label}");
        }
    }
}
