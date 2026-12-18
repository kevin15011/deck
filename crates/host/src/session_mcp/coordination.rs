//! Task coordination and public evidence under the attempt's authority.
use super::{Scope, live, load_skill};
use crate::server::App;
use deck2_shared::Phase;
use serde_json::{Value, json};

pub(super) async fn guide_task(scope: &Scope, app: &App, args: &Value) -> Result<Value, String> {
    let admission = {
        let history = app
            .history
            .lock()
            .map_err(|_| "Original history unavailable")?;
        let store = app.store.lock().map_err(|_| "State lock failed")?;
        if scope.member_task.is_some()
            || !app.persistence_available()
            || app
                .shutdown_requested
                .load(std::sync::atomic::Ordering::SeqCst)
            || !live(scope, &store)
        {
            return Err("Lead authority revoked".into());
        }
        history.check_context(&store.session_by_id(&scope.session)?)?;
        let lead = store.get(&scope.root)?.ok_or("Lead unavailable")?;
        crate::member_guidance::admit(&store, &lead, args)?
    };
    crate::member_guidance::wait(app, admission).await
}

pub(super) fn call_store_tool(
    s: &Scope,
    app: &App,
    name: &str,
    args: &Value,
    id: &Value,
) -> Result<Value, String> {
    let original = app
        .history
        .lock()
        .map_err(|_| "Original history unavailable")?;
    let mut store = app.store.lock().map_err(|_| "State lock failed")?;
    // Recheck inside the serialization boundary, including for read-only tools.
    if !live(s, &store) {
        return Err("Attempt revoked".into());
    }
    match (name, s.member_task.as_deref()) {
        ("deck_skill_search", member) => {
            let result = crate::session_skills::call(name, args)?;
            if crate::session_skills::record_search(
                &store.conn,
                &s.session,
                member.unwrap_or(&s.root),
                &s.attempt,
                &result,
            )
            .is_err()
            {
                use std::io::Write as _;
                let _ = writeln!(std::io::stderr(), "Skill search evidence unavailable");
            }
            Ok(result)
        }
        ("deck_skill_load", _) => load_skill(s, app, &store, args),
        ("deck_session_history", _) => history(&store, &s.session, args),
        ("deck_task_result", Some(task)) => {
            let session = store.session_by_id(&s.session)?;
            let records = original.task_records_for(&store, &session)?;
            crate::session_tasks::member_result(&store, task, &s.attempt, args, &records)
        }
        (_, None) if name.starts_with("deck_decision_") => {
            crate::session_decisions::tool(&mut store, &s.root, name, args)
        }
        (_, None) => {
            let session = store.session_by_id(&s.session)?;
            let records = original.task_records_for(&store, &session)?;
            let binding = if name == "deck_delegate" {
                original_delegate_binding(&store, &original, &session, args, &records)?
            } else {
                None
            };
            let call = if name == "deck_task_integrate" || args.get("replan").is_some() {
                args["commandId"]
                    .as_str()
                    .ok_or("Stable commandId required")?
                    .to_string()
            } else {
                // Identity is host connection/caller + native invocation. Payload
                // is checked separately: changed arguments cannot mint a retry.
                format!("mcp:{}:{id}", s.attempt)
            };
            crate::session_tasks::tool_with_original(
                &mut store, &s.root, name, args, &call, binding, &records,
            )
        }
        (_, Some(_)) => Err("Tool unavailable".into()),
    }
}

fn original_delegate_binding(
    store: &crate::Store,
    original: &crate::history::Reader,
    session: &deck2_shared::Session,
    args: &Value,
    records: &[Value],
) -> Result<Option<(deck2_shared::OriginalTaskBinding, String)>, String> {
    store.execution_project(&session.id)?;
    original.check_context(session)?;
    let Some(id) = args["continueTaskId"]
        .as_str()
        .filter(|id| records.iter().any(|t| t["id"] == *id))
    else {
        return Ok(None);
    };
    if session.imported_history.is_some() {
        return Err(
            "Imported attempts are historical. Delegate a new task with current instructions."
                .into(),
        );
    }
    original.task_binding(session, id).map(Some)
}

pub(super) fn start_delegate(app: &App, value: &Value) {
    let (Some(task), Some(index)) = (
        value["internalTaskId"]
            .as_str()
            .or(value["taskId"].as_str()),
        value["attempt"].as_u64(),
    ) else {
        return;
    };
    let start = {
        let store = app.store.lock().unwrap();
        store
            .task(task)
            .ok()
            .and_then(|t| t.attempt_index(index).map(|i| t.attempts[i].clone()))
            .filter(|a| a.phase == Phase::Accepted)
    };
    if let Some(attempt) = start
        && app.start_task(task, &attempt.id).is_err()
    {
        app.storage_failed();
    }
}

fn history(store: &crate::Store, session: &str, args: &Value) -> Result<Value, String> {
    let cursor = HistoryCursor::parse(args)?;
    let (through, mut records) = read_history(store, session, &cursor)?;
    let HistoryCursor {
        after,
        exact,
        imported,
        ..
    } = cursor;
    let more = records.len() > 40;
    if more {
        records.pop();
    }
    records.reverse();
    if exact > 0 && records.is_empty() {
        return Err("Unknown or foreign history event".into());
    }
    Ok(
        json!({"sessionId":session,"imported":imported,"importedHistoryAvailable":store.session_by_id(session)?.imported_history.is_some(),"through":through,"resumeAfter":records.last().and_then(|r|r["seq"].as_i64()).unwrap_or(after),"records":records,"before":records.first().and_then(|r|r["seq"].as_i64()).unwrap_or(through+1),"hasMore":more,"availability":"Ordered local public Rust session evidence; native omissions and private history are not read. Offsets are UTF-8 bytes."}),
    )
}

fn read_history(
    store: &crate::Store,
    session: &str,
    cursor: &HistoryCursor,
) -> Result<(i64, Vec<Value>), String> {
    let HistoryCursor {
        before,
        after,
        exact,
        offset,
        imported,
    } = *cursor;
    let (boundary, events) = if imported {
        (
            "SELECT COALESCE(MAX(seq),0) FROM original_events WHERE session=?1",
            "SELECT seq,kind,CAST(raw AS TEXT) FROM original_events WHERE session=?1 AND seq<?2 AND seq>?3 AND (?4=0 OR seq=?4) ORDER BY seq DESC LIMIT 41",
        )
    } else {
        (
            "SELECT COALESCE(MAX(seq),0) FROM session_events WHERE session=?1",
            "SELECT seq,kind,body FROM session_events WHERE session=?1 AND seq<?2 AND seq>?3 AND (?4=0 OR seq=?4) ORDER BY seq DESC LIMIT 41",
        )
    };
    let through: i64 = store
        .conn
        .query_row(boundary, [session], |r| r.get(0))
        .map_err(|_| "Cannot read session history")?;
    let mut stmt = store
        .conn
        .prepare(events)
        .map_err(|_| "Cannot read session history")?;
    let mut records = vec![];
    for row in stmt
        .query_map(rusqlite::params![session, before, after, exact], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|_| "Cannot read session history")?
    {
        let (seq, kind, body) = row.map_err(|_| "Cannot read session history")?;
        records.push(history_record(seq, &kind, &body, offset)?);
    }
    Ok((through, records))
}

struct HistoryCursor {
    before: i64,
    after: i64,
    exact: i64,
    offset: usize,
    imported: bool,
}

impl HistoryCursor {
    fn parse(args: &Value) -> Result<Self, String> {
        if !crate::session_decisions::keys(
            args,
            &["before", "after", "eventSeq", "offset", "imported"],
        ) {
            return Err("Invalid history cursor".into());
        }
        let number = |key: &str, default: i64| -> Result<i64, String> {
            match args.get(key) {
                None => Ok(default),
                Some(v) => v
                    .as_i64()
                    .filter(|n| *n >= 0)
                    .ok_or("Invalid history cursor".into()),
            }
        };
        let before = number("before", i64::MAX)?;
        let after = number("after", 0)?;
        let exact = number("eventSeq", 0)?;
        let offset = number("offset", 0)? as usize;
        let imported = match args.get("imported") {
            Some(value) => value.as_bool().ok_or("Invalid imported history selector")?,
            None => false,
        };
        Ok(Self {
            before,
            after,
            exact,
            offset,
            imported,
        })
    }
}

fn history_record(seq: i64, kind: &str, body: &str, offset: usize) -> Result<Value, String> {
    if offset > body.len() || !body.is_char_boundary(offset) {
        return Err("Invalid history record byte offset".into());
    }
    let mut end = (offset + 16384).min(body.len());
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let content = &body[offset..end];
    let total = body.len();
    Ok(
        json!({"v":1,"seq":seq,"kind":kind,"content":content,"offset":offset,"totalBytes":total,"nextOffset":if end<total{Some(end)}else{None}}),
    )
}

pub(super) async fn wait(s: &Scope, app: &App, args: &Value) -> Result<Value, String> {
    if !crate::session_decisions::keys(args, &["taskIds", "timeoutSec"]) {
        return Err("Invalid wait arguments".into());
    }
    let ids = args["taskIds"]
        .as_array()
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 100
                && v.iter().all(|v| crate::session_decisions::text(v, 128))
        })
        .ok_or("Invalid task wait selection")?;
    let seconds = args
        .get("timeoutSec")
        .map(|v| {
            v.as_f64()
                .filter(|n| n.is_finite() && (0.0..=50.0).contains(n))
                .ok_or("Invalid wait timeout")
        })
        .transpose()?
        .unwrap_or(50.0);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
    loop {
        if let Some(value) = wait_snapshot(s, app, ids, deadline)? {
            return Ok(value);
        }
        tokio::time::sleep_until(
            deadline.min(tokio::time::Instant::now() + std::time::Duration::from_millis(50)),
        )
        .await;
    }
}

fn wait_snapshot(
    s: &Scope,
    app: &App,
    ids: &[Value],
    deadline: tokio::time::Instant,
) -> Result<Option<Value>, String> {
    let history = app
        .history
        .lock()
        .map_err(|_| "Original history unavailable")?;
    let mut store = app.store.lock().map_err(|_| "State lock failed")?;
    if !live(s, &store)
        || !app.persistence_available()
        || app
            .shutdown_requested
            .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err("Wait authority revoked".into());
    }
    let session = store.session_by_id(&s.session)?;
    let records = history.task_records_for(&store, &session)?;
    let selections = ids
        .iter()
        .map(|id| {
            let id = id.as_str().unwrap();
            let (number, settled) = wait_attempt(&store, &s.session, id, &records)?;
            Ok::<_, String>((id, number, settled))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let settled = selections.iter().all(|(_, _, settled)| *settled);
    if !settled && tokio::time::Instant::now() < deadline {
        return Ok(None);
    }
    let mut reports = Vec::with_capacity(selections.len());
    for (id, number, done) in selections {
        let report = if done {
            let args = json!({"taskId":id,"attempt":number});
            crate::session_tasks::tool_with_original(
                &mut store,
                &s.root,
                "deck_task_result",
                &args,
                &format!("wait:{id}:{number}"),
                None,
                &records,
            )?
        } else {
            json!({"taskId":id,"attempt":number,"finalReport":false})
        };
        reports.push(report);
    }
    Ok(Some(json!({"tasks":reports,"timedOut":!settled})))
}

fn wait_attempt(
    store: &crate::Store,
    session: &str,
    id: &str,
    records: &[Value],
) -> Result<(u64, bool), String> {
    match store.logical_task(session, id) {
        Ok(task) => {
            let phase = &task.attempts.last().ok_or("Task attempt missing")?.phase;
            let settled = !phase.active() && !matches!(phase, Phase::Queued | Phase::Uncertain);
            Ok((task.number(task.attempts.len() - 1), settled))
        }
        Err(error) if error == "Unknown task" => {
            let attempt = records
                .iter()
                .find(|task| task["id"] == id)
                .and_then(|task| task["attempts"].as_array()?.last())
                .ok_or("Unknown wait task")?;
            let number = attempt["number"]
                .as_u64()
                .ok_or("Recorded attempt unavailable")?;
            let settled = matches!(
                attempt["state"].as_str(),
                Some("completed" | "failed" | "cancelled" | "interrupted")
            );
            Ok((number, settled))
        }
        Err(error) => Err(error),
    }
}
