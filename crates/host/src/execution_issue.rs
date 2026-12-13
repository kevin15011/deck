//! Failure evidence is supplementary. It never grants authority or drives dispatch.
//! Keep the first cause across settlement, including when an older host rewrites a receipt.
use deck2_shared::{Phase, Receipt, Task};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Instant};

pub(crate) fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS execution_issues (
        session TEXT NOT NULL, owner TEXT NOT NULL, attempt TEXT NOT NULL,
        generation TEXT NOT NULL, origin TEXT NOT NULL, at_ms INTEGER NOT NULL,
        persistence_ms INTEGER NOT NULL, evidence TEXT NOT NULL,
        PRIMARY KEY(session, owner, attempt)
    )",
    )
    .map_err(|_| "Cannot initialize execution diagnostics".to_owned())
}

fn issue(phase: &Phase, detail: &str) -> Option<Value> {
    if !matches!(
        phase,
        Phase::Failed | Phase::Uncertain | Phase::Cancelled | Phase::Cancelling
    ) {
        return None;
    }
    let (kind, source) = if detail.contains("Native execution configuration changed") {
        ("configuration", "authority")
    } else if detail.contains("[identity method=") || detail.starts_with("Foreign member") {
        ("identity", "runtime")
    } else if detail.contains("queued_frames=")
        || detail.contains("Native transport")
        || detail.contains("Shared native process")
        || detail.contains("Native pipe")
        || detail.contains("Native exited before settlement")
        || detail.contains("Native thread event reader")
        || detail.contains("Native RPC reply channel")
        || detail.contains("reply failed before acknowledgement")
        || detail.contains("could not send request")
    {
        ("transport", "runtime")
    } else if detail.starts_with("Launch rejected before effects")
        || detail.starts_with("Current requesting Lead authority revoked")
    {
        ("interrupted", "authority")
    } else if matches!(phase, Phase::Cancelled | Phase::Cancelling) {
        ("cancelled", "unknown")
    } else if *phase == Phase::Uncertain {
        ("uncertain", "runtime")
    } else if detail.contains("stopped before") || detail.contains("interrupted") {
        ("interrupted", "runtime")
    } else {
        ("failure", "runtime")
    };
    let mut value = json!({"kind":kind,"source":source});
    // Parse only the bounded tokens emitted by the local transport and role
    // verifier. No arbitrary command, path, event body or provider text here.
    if kind == "configuration"
        && let Some((_, tail)) = detail.split_once("[configuration=")
    {
        let category = tail.split(']').next().unwrap_or_default();
        if category.len() <= 128
            && category.split(',').all(|k| {
                matches!(
                    k,
                    "features"
                        | "trust"
                        | "hooks"
                        | "permissions"
                        | "provider"
                        | "mcp"
                        | "plugins"
                        | "other"
                        | "unclassified"
                )
            })
        {
            value["category"] = json!(category);
        }
    }
    if kind == "identity"
        && let Some((_, tail)) = detail.split_once("[identity method=")
    {
        let method = tail.split_whitespace().next().unwrap_or_default();
        if matches!(
            method,
            "turn/completed"
                | "turn/started"
                | "item/started"
                | "item/completed"
                | "item/agentMessage/delta"
                | "item/fileChange/patchUpdated"
                | "item/commandExecution/outputDelta"
                | "other"
        ) {
            value["method"] = json!(method);
        }
        for token in tail.split_ascii_whitespace() {
            let Some((field, state)) = token.trim_end_matches(']').split_once('=') else {
                continue;
            };
            if matches!(field, "thread" | "turn" | "turn_field")
                && matches!(state, "absent" | "null" | "current" | "foreign" | "invalid")
            {
                value["identity"][field] = json!(state);
            }
        }
    }
    if kind == "transport" {
        for (marker, key) in [
            ("queued_frames=", "queuedFrames"),
            ("queued_bytes=", "queuedBytes"),
            ("oldest_ms=", "oldestMs"),
            ("process_frames=", "processFrames"),
            ("process_bytes=", "processBytes"),
            ("incoming_bytes=", "incomingBytes"),
        ] {
            if let Some(n) = detail
                .split_once(marker)
                .and_then(|(_, s)| s.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|v| v.parse::<u32>().ok())
            {
                value[key] = json!(n);
            }
        }
    }
    Some(value)
}

fn with_runner(evidence: &mut Value, admission: Option<&deck2_shared::AdmissionSnapshot>) {
    if let Some(native) = admission.and_then(|a| a.native.as_ref()) {
        evidence["runner"] = json!(native.runner);
        if let Ok(v) = semver::Version::parse(&native.version) {
            evidence["version"] = json!(format!("{}.{}.{}", v.major, v.minor, v.patch));
        }
    } else if admission.is_some_and(|a| a.codex_executable.is_some()) {
        evidence["runner"] = json!("codex");
    }
}

struct Attempt<'a> {
    session: &'a str,
    owner: &'a str,
    id: &'a str,
    generation: &'a str,
    origin: &'a str,
}
impl Attempt<'_> {
    fn record(&self, conn: &Connection, started: Instant, evidence: &Value) -> Result<(), String> {
        conn.execute("INSERT INTO execution_issues(session,owner,attempt,generation,origin,at_ms,persistence_ms,evidence)
          VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(session,owner,attempt) DO NOTHING",
          params![self.session,self.owner,self.id,self.generation,self.origin,crate::now(),started.elapsed().as_millis() as u64,evidence.to_string()])
          .map_err(|_|"Cannot persist execution failure evidence")?;
        Ok(())
    }
}

pub(crate) fn lead(conn: &Connection, r: &Receipt, started: Instant) -> Result<(), String> {
    let Some(mut evidence) = issue(&r.phase, &r.detail) else {
        return Ok(());
    };
    with_runner(&mut evidence, r.configuration.as_ref());
    Attempt {
        session: &r.session,
        owner: &r.id,
        id: &r.attempt,
        generation: &r.generation,
        origin: &r.id,
    }
    .record(conn, started, &evidence)
}

pub(crate) fn member(
    conn: &Connection,
    t: &Task,
    prior: Option<&Task>,
    started: Instant,
) -> Result<(), String> {
    for a in &t.attempts {
        if prior.is_some_and(|old| {
            old.attempts
                .iter()
                .any(|v| v.id == a.id && v.phase == a.phase)
        }) {
            continue;
        }
        let Some(mut evidence) = issue(&a.phase, &a.detail) else {
            continue;
        };
        with_runner(&mut evidence, a.configuration.as_ref());
        if matches!(a.phase, Phase::Cancelled | Phase::Cancelling) {
            for source in ["user", "task", "lead", "shutdown", "authority"] {
                if a.detail.ends_with(&format!("[source={source}]")) {
                    evidence["source"] = json!(source);
                    break;
                }
            }
        }
        Attempt {
            session: &t.session,
            owner: &t.id,
            id: &a.id,
            generation: &a.generation,
            origin: t.authority_root(a),
        }
        .record(conn, started, &evidence)?;
    }
    Ok(())
}

// Also called at explicit cancellation intent, before the runner has a
// chance to overwrite the detail with its acknowledgement.
pub(crate) fn requested(conn: &Connection, r: &Receipt, source: &str) -> Result<(), String> {
    Attempt {
        session: &r.session,
        owner: &r.id,
        id: &r.attempt,
        generation: &r.generation,
        origin: r.continuation.as_ref().map_or(&r.id, |c| &c.origin),
    }
    .record(
        conn,
        Instant::now(),
        &json!({"kind":if source == "shutdown" && !r.cancel_requested { "interrupted" } else { "cancelled" },"source":source}),
    )
}

pub(crate) fn best_effort(result: Result<(), String>) {
    if result.is_err() {
        eprintln!("Execution diagnostics unavailable");
    }
}

#[derive(Default)]
pub(crate) struct Projection(HashMap<(String, String, String), Value>);
impl Projection {
    pub(crate) fn read(conn: &Connection) -> Result<Self, String> {
        let mut stmt = conn
            .prepare("SELECT session,owner,attempt,evidence FROM execution_issues")
            .map_err(|_| "Cannot read execution issues")?;
        let mut data = HashMap::new();
        let mut rows = stmt
            .query([])
            .map_err(|_| "Cannot select execution issues")?;
        while let Some(row) = rows.next().map_err(|_| "Cannot read execution issue")? {
            let (Ok(s), Ok(o), Ok(a), Ok(raw)) =
                (row.get(0), row.get(1), row.get(2), row.get::<_, String>(3))
            else {
                continue;
            };
            if let Ok(value @ Value::Object(_)) = serde_json::from_str(&raw) {
                data.insert((s, o, a), value);
            }
        }
        Ok(Self(data))
    }
    pub(crate) fn attach(
        &mut self,
        session: &str,
        owner: &str,
        attempt: &str,
        phase: &Phase,
        settling: bool,
        value: &mut Value,
    ) {
        if matches!(
            phase,
            Phase::Completed
                | Phase::Accepted
                | Phase::Preparing
                | Phase::Running
                | Phase::Dispatching
        ) {
            return;
        }
        let Some(mut evidence) = self
            .0
            .remove(&(session.into(), owner.into(), attempt.into()))
        else {
            return;
        };
        evidence["recovery"] = json!(if settling || *phase == Phase::Cancelling {
            "settling"
        } else if *phase == Phase::Uncertain {
            "wait"
        } else if *phase == Phase::Cancelled {
            "continue"
        } else {
            "review"
        });
        value["executionIssue"] = evidence;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn health2_failure_metadata_is_bounded_and_does_not_copy_event_values() {
        let e = issue(&Phase::Failed, "private [identity method=turn/completed thread=current turn=foreign turn_field=null payload=secret]").unwrap();
        assert_eq!(
            e["identity"],
            json!({"thread":"current","turn":"foreign","turn_field":"null"})
        );
        assert!(!e.to_string().contains("secret"));
        let e = issue(&Phase::Uncertain, "Native turn/start reply failed before acknowledgement: Native exited before settlement").unwrap();
        assert_eq!(e["kind"], "transport");
    }

    #[test]
    fn first_cause_survives_settlement_and_reopen_without_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("evidence.sqlite");
        let conn = Connection::open(&path).unwrap();
        init(&conn).unwrap();
        let id = Attempt {
            session: "s",
            owner: "t",
            id: "a",
            generation: "g",
            origin: "r",
        };
        let record = issue(
            &Phase::Uncertain,
            "private-message queued_frames=257, queued_bytes=5000, oldest_ms=76",
        )
        .unwrap();
        id.record(&conn, Instant::now(), &record).unwrap();
        id.record(
            &conn,
            Instant::now(),
            &issue(&Phase::Failed, "later failure").unwrap(),
        )
        .unwrap();
        drop(conn);
        let mut projection = Projection::read(&Connection::open(&path).unwrap()).unwrap();
        let mut view = json!({});
        projection.attach("s", "other", "a", &Phase::Failed, false, &mut view);
        assert!(view.get("executionIssue").is_none());
        projection.attach("s", "t", "a", &Phase::Failed, false, &mut view);
        assert_eq!(view["executionIssue"]["queuedFrames"], 257);
        assert_eq!(view["executionIssue"]["recovery"], "review");
        assert!(!view.to_string().contains("private-message"));
    }
}
