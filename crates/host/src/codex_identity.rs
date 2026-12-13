//! Correlate app-server notifications before they can change attempt state.
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Identity {
    Absent,
    Null,
    Current,
    Foreign,
    Invalid,
}

impl Identity {
    fn read(value: Option<&Value>, expected: &str) -> Self {
        match value {
            None => Self::Absent,
            Some(Value::Null) => Self::Null,
            Some(Value::String(id))
                if !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control) =>
            {
                if id == expected {
                    Self::Current
                } else {
                    Self::Foreign
                }
            }
            _ => Self::Invalid,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Null => "null",
            Self::Current => "current",
            Self::Foreign => "foreign",
            Self::Invalid => "invalid",
        }
    }
}

// Called for notifications only. The RPC and approval paths keep their own
// exact correlation. A false result never reaches observation or output code.
pub(crate) fn notification(
    method: &str,
    p: &Value,
    thread: &str,
    turn: &str,
    legacy_delta: bool,
) -> Result<bool, String> {
    use Identity::*;
    let tid = Identity::read(p.get("threadId"), thread);
    let direct = Identity::read(p.get("turnId"), turn);
    let nested = matches!(method, "turn/started" | "turn/completed");
    let turn_id = if nested {
        Identity::read(p["turn"].get("id"), turn)
    } else {
        direct
    };
    let informational = match method {
        "hook/started" | "hook/completed" | "thread/goal/updated" => {
            matches!(tid, Current | Foreign) && !matches!(direct, Invalid)
        }
        "warning" | "mcpServer/startupStatus/updated" | "mcpServer/oauthLogin/completed" => {
            !matches!(tid, Invalid) && direct == Absent
        }
        _ => false,
    };
    if informational {
        return Ok(false);
    }
    let attributed = method.starts_with("item/") || method.starts_with("turn/");
    if !attributed {
        // Unknown notifications cannot publish text, complete a turn or grant
        // permission. Observations have their own strict identity checks.
        return Ok(matches!(tid, Current | Absent) && matches!(direct, Current | Absent));
    }
    let legacy = legacy_delta && method == "item/agentMessage/delta" && direct == Absent;
    if tid == Current
        && (turn_id == Current || legacy)
        && (!nested || matches!(direct, Absent | Current))
    {
        return Ok(true);
    }
    let kind = match method {
        "turn/completed" => "Native terminal event",
        _ => "Native event",
    };
    let safe_method = match method {
        "turn/completed"
        | "turn/started"
        | "item/started"
        | "item/completed"
        | "item/agentMessage/delta"
        | "item/fileChange/patchUpdated"
        | "item/commandExecution/outputDelta" => method,
        _ => "other",
    };
    Err(format!(
        "{kind} has a conflicting turn identity; outcome remains uncertain [identity method={safe_method} thread={} turn={} turn_field={}]",
        tid.label(),
        turn_id.label(),
        direct.label()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn classify(method: &str, params: Value) -> Result<bool, String> {
        notification(method, &params, "thread", "turn", false)
    }

    #[test]
    fn nullable_information_never_becomes_turn_output() {
        for method in ["hook/started", "hook/completed", "thread/goal/updated"] {
            for params in [
                json!({"threadId":"thread"}),
                json!({"threadId":"thread","turnId":null}),
                json!({"threadId":"thread","turnId":"prior"}),
            ] {
                assert!(!classify(method, params).unwrap());
            }
        }
        for method in [
            "mcpServer/startupStatus/updated",
            "mcpServer/oauthLogin/completed",
            "warning",
        ] {
            for params in [json!({}), json!({"threadId":null})] {
                assert!(!classify(method, params).unwrap());
            }
        }
    }

    #[test]
    fn output_effects_and_terminals_require_both_identities() {
        for method in [
            "item/started",
            "item/completed",
            "item/agentMessage/delta",
            "turn/completed",
            "turn/started",
        ] {
            let nested = method.starts_with("turn/");
            let mut p = if nested {
                json!({"threadId":"thread","turn":{"id":"turn"}})
            } else {
                json!({"threadId":"thread","turnId":"turn"})
            };
            assert!(classify(method, p.clone()).unwrap());
            for field in ["threadId", if nested { "turn" } else { "turnId" }] {
                let original = p[field].take();
                for invalid in [
                    Value::Null,
                    json!(false),
                    json!(""),
                    json!("private-foreign-value"),
                    json!({"id":"other"}),
                ] {
                    p[field] = invalid;
                    let err = classify(method, p.clone()).unwrap_err();
                    assert!(!err.contains("private-foreign-value"));
                }
                p.as_object_mut().unwrap().remove(field);
                assert!(classify(method, p.clone()).is_err());
                p[field] = original;
            }
        }
        assert!(
            classify(
                "turn/completed",
                json!({"threadId":"thread","turnId":null,"turn":{"id":"turn"}})
            )
            .is_err()
        );
    }
}
