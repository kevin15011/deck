use crate::{Store, tasks::digest};
use deck2_shared::{Mode, Phase, Receipt, Task};
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn terminal_seq(store: &Store, task: &str, attempt: &str) -> Result<u64, String> {
    store
        .conn
        .query_row(
            "SELECT seq FROM session_events WHERE task=?1 AND attempt=?2 AND kind='task.terminal'",
            params![task, attempt],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|_| "Terminal event evidence missing".to_string())
        .and_then(|n| u64::try_from(n).map_err(|_| "Invalid terminal event sequence".into()))
}
pub(super) fn record_terminal_events(
    conn: &rusqlite::Connection,
    task: &Task,
) -> Result<(), String> {
    for (index, a) in task.attempts.iter().enumerate() {
        if !a.phase.active()
            && a.phase != Phase::Queued
            && a.phase != Phase::Uncertain
            && (a.settled_ms.is_some() || a.dispatch_ms.is_none())
        {
            let body = json!({"taskId":task.id,"memberId":task.owner,"attempt":task.number(index),"digest":a.report.as_ref().map(|r|&r.digest),"phase":a.phase});
            conn.execute("INSERT INTO session_events(session,task,attempt,kind,body) VALUES (?1,?2,?3,'task.terminal',?4) ON CONFLICT(task,attempt,kind) DO NOTHING",params![task.session,task.id,a.id,body.to_string()]).map_err(|_|"Cannot persist terminal event")?;
        }
    }
    Ok(())
}
impl Store {
    pub(crate) fn save_normal_task(&self, task: &Task) -> Result<(), String> {
        self.save_normal_task_with_prior(task, None)
    }
    pub(crate) fn save_normal_task_with_prior(
        &self,
        task: &Task,
        prior: Option<&Task>,
    ) -> Result<(), String> {
        // One transaction owns the report and its terminal event. A crash cannot
        // publish an integrable report without the exact corresponding sequence.
        self.conn
            .execute_batch("SAVEPOINT normal_task_report")
            .map_err(|_| "Cannot begin terminal report")?;
        let result = (|| -> Result<(), String> {
            self.save_task_with_prior(task, prior)?;
            record_terminal_events(&self.conn, task)?;
            self.conn
                .execute_batch("RELEASE normal_task_report")
                .map_err(|_| "Cannot commit terminal report")?;
            Ok(())
        })();
        if result.is_err() {
            let _ = self
                .conn
                .execute_batch("ROLLBACK TO normal_task_report; RELEASE normal_task_report");
        }
        result
    }
}
fn event_parents<T: serde::de::DeserializeOwned>(
    conn: &rusqlite::Connection,
    sql: &str,
    invalid: &str,
) -> Result<HashMap<String, T>, String> {
    let mut stmt = conn.prepare(sql).map_err(|_| invalid)?;
    stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })
    .map_err(|_| invalid)?
    .map(|row| {
        let (id, body) = row.map_err(|_| invalid)?;
        let parent = serde_json::from_str(&body).map_err(|_| invalid)?;
        Ok((id, parent))
    })
    .collect()
}

const INVALID_EVENT: &str = "Unsupported or corrupt connected session evidence; preserve state";

struct EventInspectCtx<'a> {
    conn: &'a rusqlite::Connection,
    tasks: &'a HashMap<String, Task>,
    receipts: &'a HashMap<String, Receipt>,
    notification_receipts: HashMap<(String, String), &'a Receipt>,
}

struct EventRow {
    seq: i64,
    session: String,
    task: String,
    attempt: String,
    kind: String,
    body: String,
}

pub fn inspect_events(conn: &rusqlite::Connection) -> Result<(), String> {
    let tasks = event_parents::<Task>(conn, "SELECT id, body FROM tasks", INVALID_EVENT)?;
    let receipts = event_parents::<Receipt>(conn, "SELECT id, body FROM receipts", INVALID_EVENT)?;
    // Keep the ledger's original SQL selection for notification ownership, even
    // if several receipts share a session and attempt. Resolve each pair once.
    let mut ctx = EventInspectCtx {
        conn,
        tasks: &tasks,
        receipts: &receipts,
        notification_receipts: HashMap::new(),
    };
    let mut stmt = conn
        .prepare("SELECT seq,session,task,attempt,kind,body FROM session_events ORDER BY seq")
        .map_err(|_| INVALID_EVENT)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(EventRow {
                seq: r.get(0)?,
                session: r.get(1)?,
                task: r.get(2)?,
                attempt: r.get(3)?,
                kind: r.get(4)?,
                body: r.get(5)?,
            })
        })
        .map_err(|_| INVALID_EVENT)?;
    for row in rows {
        inspect_event(&mut ctx, row.map_err(|_| INVALID_EVENT)?)?;
    }
    inspect_receipt_continuations(&ctx)?;
    inspect_task_contracts(&ctx)
}

fn inspect_event(ctx: &mut EventInspectCtx<'_>, row: EventRow) -> Result<(), String> {
    let kind = row.kind.as_str();
    if kind.starts_with("instruction:delivery:") || kind.starts_with("instruction:search:") {
        return crate::session_skills::inspect_skill_event(
            ctx.receipts.get(&row.task),
            ctx.tasks.get(&row.task),
            row.seq,
            &row.session,
            &row.attempt,
            kind,
            &row.body,
        );
    }
    if kind.starts_with("public:") || kind.starts_with("panel.dismiss:") {
        let parent = ctx
            .tasks
            .get(&row.task)
            .ok_or("Invalid public panel evidence")?;
        return crate::task_panel::inspect(
            parent,
            &row.session,
            &row.task,
            &row.attempt,
            kind,
            &row.body,
        );
    }
    inspect_session_event(ctx, row)
}

fn inspect_session_event(ctx: &mut EventInspectCtx<'_>, row: EventRow) -> Result<(), String> {
    let kind = row.kind.as_str();
    if kind.starts_with("notification:attention:") || kind.starts_with("notification:message:") {
        return inspect_notification(ctx, row);
    }
    if kind.starts_with("integration:") {
        return inspect_integration(ctx, row);
    }
    if kind.starts_with("decision:") {
        return inspect_decision(row);
    }
    if kind.starts_with("receipt:") || kind.starts_with("steering:") {
        return inspect_receipt(ctx, row);
    }
    match kind {
        "task.accepted" => inspect_task_accepted(ctx, row),
        "task.terminal" => inspect_task_terminal(ctx, row),
        _ => Err(INVALID_EVENT.into()),
    }
}

fn matches_lead_attempt(receipt: &Receipt, session: &str, attempt: &str, task: &str) -> bool {
    receipt.session == session
        && receipt.attempt == attempt
        && receipt_matches_lead_task(receipt, task)
}

fn receipt_matches_lead_task(receipt: &Receipt, task: &str) -> bool {
    receipt
        .configuration
        .as_ref()
        .and_then(|s| s.session_contract.as_ref())
        .is_some_and(|c| c.lead_task == task)
}

impl<'a> EventInspectCtx<'a> {
    fn notification_receipt(
        &mut self,
        session: String,
        attempt: String,
    ) -> Result<&'a Receipt, String> {
        Ok(match self.notification_receipts.entry((session, attempt)) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let (session, attempt) = entry.key();
                let id: String = self
                    .conn
                    .query_row(
                        "SELECT id FROM receipts WHERE json_extract(body,'$.session')=?1
                     AND json_extract(body,'$.attempt')=?2",
                        params![session, attempt],
                        |row| row.get(0),
                    )
                    .map_err(|_| INVALID_EVENT)?;
                *entry.insert(self.receipts.get(&id).ok_or(INVALID_EVENT)?)
            }
        })
    }
}

fn inspect_notification(ctx: &mut EventInspectCtx<'_>, row: EventRow) -> Result<(), String> {
    let EventRow {
        seq,
        session,
        task,
        attempt,
        kind,
        body,
    } = row;
    let data: Value = serde_json::from_str(&body).map_err(|_| INVALID_EVENT)?;
    let r = ctx.notification_receipt(session.clone(), attempt)?;
    if seq <= 0 || !receipt_matches_lead_task(r, &task) {
        return Err(INVALID_EVENT.into());
    }
    if kind.starts_with("notification:attention:") {
        inspect_attention(r, &session, &kind, &data)
    } else {
        inspect_message(r, &kind, &data)
    }
}

fn inspect_message(r: &Receipt, kind: &str, data: &Value) -> Result<(), String> {
    if data["receiptId"] != r.id
        || !data["final"].is_boolean()
        || !data["displayStart"].is_null() && !data["displayStart"].is_u64()
        || kind == "notification:message:"
    {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}

fn inspect_attention(r: &Receipt, session: &str, kind: &str, data: &Value) -> Result<(), String> {
    let id = data["decisionId"].as_str().ok_or(INVALID_EVENT)?;
    let revision = data["revision"]
        .as_u64()
        .filter(|r| *r > 0)
        .ok_or(INVALID_EVENT)?;
    if kind != format!("notification:attention:{id}:{revision}")
        || !data["at_ms"].is_u64()
        || !r.decisions.iter().any(|d| {
            d.id == id && d.revision >= revision && d.command == r.id && d.session == session
        })
    {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}

fn inspect_integration(ctx: &EventInspectCtx<'_>, row: EventRow) -> Result<(), String> {
    let EventRow {
        seq,
        session,
        task,
        attempt,
        kind,
        body,
    } = row;
    let data: Value = serde_json::from_str(&body).map_err(|_| INVALID_EVENT)?;
    let root = data["receiptId"].as_str().ok_or(INVALID_EVENT)?;
    let command = data["commandId"].as_str().ok_or(INVALID_EVENT)?;
    let r = ctx.receipts.get(root).ok_or(INVALID_EVENT)?;
    let (payload, result): (String, String) = ctx
        .conn
        .query_row(
            "SELECT payload,result FROM task_calls WHERE root=?1 AND call=?2",
            params![root, command],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| INVALID_EVENT)?;
    let (name, operation): (String, crate::tasks::Operation) =
        serde_json::from_str(&payload).map_err(|_| INVALID_EVENT)?;
    let (method, args): (String, Value) =
        serde_json::from_str(&operation.prompt).map_err(|_| INVALID_EVENT)?;
    if seq <= 0
        || kind != format!("integration:{command}")
        || name != "deck_task_integrate"
        || method != name
        || args != data["input"]
        || serde_json::from_str::<Value>(&result).map_err(|_| INVALID_EVENT)? != data["result"]
        || !matches_lead_attempt(r, &session, &attempt, &task)
    {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}

fn inspect_decision(row: EventRow) -> Result<(), String> {
    let EventRow {
        seq, task, body, ..
    } = row;
    let data: Value = serde_json::from_str(&body).map_err(|_| INVALID_EVENT)?;
    if data["decision"]["updatedSeq"] != seq
        || data["decision"]["origin"]["taskId"] != task
        || data["commandId"].as_str().is_none()
    {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}

fn inspect_receipt(ctx: &EventInspectCtx<'_>, row: EventRow) -> Result<(), String> {
    let EventRow {
        seq,
        session,
        task,
        attempt,
        kind,
        body,
    } = row;
    let steering_input = kind.strip_prefix("steering:");
    let data: Value = serde_json::from_str(&body).map_err(|_| INVALID_EVENT)?;
    let id = data["receiptId"].as_str().ok_or(INVALID_EVENT)?;
    let receipt = ctx.receipts.get(id).ok_or(INVALID_EVENT)?;
    if seq <= 0
        || receipt.session != session
        || receipt.attempt != attempt
        || !receipt_matches_lead_task(receipt, &task)
    {
        return Err(INVALID_EVENT.into());
    }
    let event_matches = match steering_input {
        Some(input) => crate::steering::matches_accepted_event(receipt, input, &data),
        None => data["revision"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= receipt.revision),
    };
    if !event_matches {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}

fn inspect_task_accepted(ctx: &EventInspectCtx<'_>, row: EventRow) -> Result<(), String> {
    let EventRow {
        seq,
        session,
        task,
        attempt,
        body,
        ..
    } = row;
    let t = ctx.tasks.get(&task).ok_or(INVALID_EVENT)?;
    let data: Value = serde_json::from_str(&body).map_err(|_| INVALID_EVENT)?;
    if seq <= 0
        || t.session != session
        || data["taskId"] != task
        || !t
            .attempts
            .iter()
            .position(|a| a.id == attempt)
            .is_some_and(|index| t.number(index) == data["attempt"].as_u64().unwrap_or(0))
    {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}

fn inspect_task_terminal(ctx: &EventInspectCtx<'_>, row: EventRow) -> Result<(), String> {
    let EventRow {
        seq,
        session,
        task,
        attempt,
        body,
        ..
    } = row;
    if seq <= 0 {
        return Err(INVALID_EVENT.into());
    }
    let data: Value = serde_json::from_str(&body).map_err(|_| INVALID_EVENT)?;
    let t = ctx.tasks.get(&task).ok_or(INVALID_EVENT)?;
    let index = data["attempt"]
        .as_u64()
        .and_then(|n| t.attempt_index(n))
        .ok_or(INVALID_EVENT)?;
    if t.session != session
        || data["taskId"] != task
        || t.attempts.get(index).is_none_or(|a| {
            a.id != attempt
                || match &a.report {
                    Some(r) => data["digest"] != r.digest,
                    None => !data["digest"].is_null(),
                }
        })
    {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}

fn inspect_receipt_continuations(ctx: &EventInspectCtx<'_>) -> Result<(), String> {
    for r in ctx.receipts.values() {
        if let Some(c) = &r.continuation {
            let t = ctx.tasks.get(&c.task).ok_or(INVALID_EVENT)?;
            let seq:i64=ctx.conn.query_row("SELECT seq FROM session_events WHERE task=?1 AND attempt=?2 AND kind='task.terminal'",params![c.task,c.attempt],|r|r.get(0)).map_err(|_|INVALID_EVENT)?;
            if r.mode != Mode::SessionV1
                || t.session != r.session
                || t.attempts
                    .iter()
                    .find(|a| a.id == c.attempt)
                    .is_none_or(|a| t.authority_root(a) != c.origin)
                || seq != c.source_seq
            {
                return Err(INVALID_EVENT.into());
            }
        }
    }
    Ok(())
}

fn inspect_task_contracts(ctx: &EventInspectCtx<'_>) -> Result<(), String> {
    for t in ctx.tasks.values() {
        let Some(c) = t
            .attempts
            .first()
            .and_then(|a| a.configuration.as_ref())
            .and_then(|s| s.session_contract.as_ref())
        else {
            continue;
        };
        let assignment = c.members.get(&t.owner).ok_or(INVALID_EVENT)?;
        if t.attempts.iter().any(|a| {
            a.requested_model != assignment.model_id
                || a.configuration.as_ref().and_then(|s| {
                    s.native
                        .as_ref()
                        .map(|n| &n.executable.executable)
                        .or(s.codex_executable.as_ref())
                }) != Some(&a.provenance.executable)
        }) {
            return Err(INVALID_EVENT.into());
        }
        inspect_original_binding(t, c, assignment)?;
        inspect_attempt_authorities(ctx, t, &c.lead_task)?;
        inspect_delegation_origin(ctx, t)?;
    }
    Ok(())
}

fn inspect_original_binding(
    t: &Task,
    c: &deck2_shared::SessionContract,
    assignment: &deck2_shared::MemberAssignment,
) -> Result<(), String> {
    if let Some(o) = &t.original {
        inspect_original_identity(t, o)?;
        if o.maximum == 0
            || o.capture_seq == 0
            || o.fingerprint.len() != 64
            || o.assignment != *assignment
            || o.lead != c.lead_task
            || o.role != format!("deck-{}", t.owner)
        {
            return Err(INVALID_EVENT.into());
        }
    }
    Ok(())
}

fn inspect_original_identity(
    t: &Task,
    o: &deck2_shared::OriginalTaskBinding,
) -> Result<(), String> {
    let expected = format!(
        "original-{}",
        digest(&serde_json::to_vec(&(&o.source, &t.session, &o.task_id)).unwrap())
    );
    if expected != t.id
        || o.display_id
            != serde_json::to_string(&(
                "original",
                &t.attempts[0]
                    .configuration
                    .as_ref()
                    .ok_or(INVALID_EVENT)?
                    .project
                    .root,
                &o.task_id,
            ))
            .map_err(|_| INVALID_EVENT)?
    {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}

fn inspect_attempt_authorities(
    ctx: &EventInspectCtx<'_>,
    t: &Task,
    lead_task: &str,
) -> Result<(), String> {
    for (i, a) in t.attempts.iter().enumerate() {
        let expected = t.original.as_ref().map(|o| o.maximum).unwrap_or(0) + i as u64 + 1;
        if t.number(i) != expected {
            return Err(INVALID_EVENT.into());
        }
        if let Some(authority) = &a.authority {
            let r = ctx.receipts.get(&authority.root).ok_or(INVALID_EVENT)?;
            if r.mode != Mode::SessionV1
                || !matches_lead_attempt(r, &t.session, &authority.attempt, lead_task)
            {
                return Err(INVALID_EVENT.into());
            }
        } else if t.original.is_some() {
            return Err(INVALID_EVENT.into());
        }
    }
    Ok(())
}

fn inspect_delegation_origin(ctx: &EventInspectCtx<'_>, t: &Task) -> Result<(), String> {
    let mut calls = ctx
        .conn
        .prepare("SELECT payload,result FROM task_calls WHERE root=?1")
        .map_err(|_| INVALID_EVENT)?;
    let mut origin = false;
    for call in calls
        .query_map([&t.root], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|_| INVALID_EVENT)?
    {
        let (payload, result) = call.map_err(|_| INVALID_EVENT)?;
        let (method, operation): (String, crate::tasks::Operation) =
            serde_json::from_str(&payload).map_err(|_| INVALID_EVENT)?;
        let result: Value = serde_json::from_str(&result).map_err(|_| INVALID_EVENT)?;
        if method == "deck_delegate"
            && result["taskId"] == t.logical_id()
            && result["attempt"] == t.number(0)
        {
            let (_, args): (String, Value) =
                serde_json::from_str(&operation.prompt).map_err(|_| INVALID_EVENT)?;
            if result["memberId"] != t.owner
                || args["agent"]
                    .as_str()
                    .map(|s| s.trim_start_matches("deck-"))
                    != Some(t.owner.as_str())
            {
                return Err(INVALID_EVENT.into());
            }
            origin = true;
        }
    }
    if !origin {
        return Err(INVALID_EVENT.into());
    }
    Ok(())
}
