use super::{
    admission::prepare_delegation,
    evidence::{current_report, historical_tool, listed_tasks, record_integration},
    ledger::record_terminal_events,
};
use crate::{Store, tasks::digest};
use deck2_shared::{Mode, Phase, Receipt, Task};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

pub fn tool(
    store: &mut Store,
    root: &str,
    name: &str,
    args: &Value,
    call: &str,
) -> Result<Value, String> {
    tool_with_original(store, root, name, args, call, None, &[])
}
pub(crate) fn tool_with_original(
    store: &mut Store,
    root: &str,
    name: &str,
    args: &Value,
    call: &str,
    original: Option<(deck2_shared::OriginalTaskBinding, String)>,
    records: &[Value],
) -> Result<Value, String> {
    let r = active_caller(store, root)?;
    check_original_identities(store, &r, records)?;
    let fields = args.as_object().ok_or("Task arguments must be an object")?;
    if name == "deck_task_list" {
        return Ok(json!({"tasks": listed_tasks(store, &r.session, records)?}));
    }

    validate_fields(name, fields)?;
    let encoded = encode_command(name, args, call)?;
    if let Some(result) = prior_result(store, root, &r, name, args, call, &encoded)? {
        return Ok(result);
    }
    validate_command_identity(store, &r, args, call)?;
    let (result, changes) = prepare_command(store, root, &r, name, args, original, records)?;

    let tx = store
        .conn
        .transaction()
        .map_err(|_| "Cannot begin task operation")?;
    for task in changes {
        persist_task_change(&tx, name, task)?;
    }
    persist_command_receipt(&tx, root, &r, name, args, call, &encoded, &result)?;
    tx.commit().map_err(|_| "Cannot commit task operation")?;
    Ok(result)
}

fn active_caller(store: &Store, root: &str) -> Result<Receipt, String> {
    let r = store.get(root)?.ok_or("Unknown active caller")?;
    if r.mode != Mode::SessionV1 || r.phase != Phase::Running || r.cancel_requested {
        return Err("Caller authority inactive".into());
    }
    let admitted = r
        .configuration
        .as_ref()
        .and_then(|s| s.session_contract.as_ref())
        .ok_or("Missing admitted session authority")?;
    let session = store.session_by_id(&r.session)?;
    let current = session
        .contract
        .as_ref()
        .ok_or("Current session authority unavailable")?;
    if current.lead_task != admitted.lead_task
        || current.generation != admitted.generation
        || current.grants_revoked_at > admitted.grants_revoked_at
    {
        return Err("Caller session authority revoked or replaced".into());
    }
    Ok(r)
}

fn check_original_identities(store: &Store, r: &Receipt, records: &[Value]) -> Result<(), String> {
    for record in records {
        if store.tasks()?.iter().any(|t| {
            t.session == r.session
                && Some(t.logical_id()) == record["id"].as_str()
                && t.original.is_none()
        }) {
            return Err("Ambiguous original/current logical task identity".into());
        }
    }
    Ok(())
}

fn validate_fields(name: &str, fields: &serde_json::Map<String, Value>) -> Result<(), String> {
    let allowed: &[&str] = match name {
        "deck_delegate" => &[
            "agent",
            "task",
            "continueTaskId",
            "acceptance",
            "findings",
            "sourceTasks",
            "continuity",
            "continuityJustification",
            "dependsOn",
            "action",
            "replan",
            "commandId",
        ],
        "deck_task_result" => &["taskId", "attempt"],
        "deck_task_cancel" => &["taskId", "attempt"],
        "deck_task_integrate" => &[
            "taskId",
            "attempt",
            "commandId",
            "state",
            "note",
            "evidenceSeqs",
            "findingResolutions",
        ],
        _ => return Err("Unknown task operation".into()),
    };
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("Task operation contains unsupported fields; no claims were changed".into());
    }
    Ok(())
}

fn encode_command(name: &str, args: &Value, call: &str) -> Result<String, String> {
    let payload = serde_json::to_string(&(name, args)).map_err(|_| "Invalid task arguments")?;
    if payload.len() > 65536 || call.is_empty() || call.len() > 256 {
        return Err("Invalid task command identity or size".into());
    }
    // Mutation receipts use the existing typed envelope. User-provided metadata is
    // historical evidence carried in prompt, never deserialized as execution policy.
    let envelope = crate::tasks::Operation {
        task: String::new(),
        attempt: String::new(),
        prompt: payload,
        scope: vec![],
        acceptance: String::new(),
        report: String::new(),
        disposition: String::new(),
        reason: String::new(),
    };
    serde_json::to_string(&(name, envelope)).map_err(|_| "Cannot encode task command".into())
}

fn prior_result(
    store: &Store,
    root: &str,
    r: &Receipt,
    name: &str,
    args: &Value,
    call: &str,
    encoded: &str,
) -> Result<Option<Value>, String> {
    let prior: Option<(String, String)> = store
        .conn
        .query_row(
            "SELECT task_calls.payload,task_calls.result FROM task_calls JOIN receipts ON receipts.id=task_calls.root WHERE call=?2 AND (root=?1 OR (?3 AND json_extract(receipts.body,'$.session')=?4))",
            params![root, call, name=="deck_task_integrate" || args.get("replan").is_some(), r.session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| "Cannot read task command receipt")?;
    if let Some((p, v)) = prior.filter(|_| name != "deck_task_result") {
        return if p == encoded {
            serde_json::from_str(&v)
                .map(Some)
                .map_err(|_| "Corrupt task command receipt".into())
        } else {
            Err("Task command identity conflict".into())
        };
    }
    Ok(None)
}

fn validate_command_identity(
    store: &Store,
    r: &Receipt,
    args: &Value,
    call: &str,
) -> Result<(), String> {
    if store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM decision_commands WHERE session=?1 AND id=?2",
            params![r.session, call],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|_| "Cannot inspect command identity")?
        > 0
    {
        return Err("Command identity reused".into());
    }
    if args
        .get("continueTaskId")
        .is_some_and(|v| !crate::session_decisions::text(v, 128))
        || args
            .get("attempt")
            .is_some_and(|v| v.as_u64().is_none_or(|n| n == 0))
        || args.get("continuity").is_some_and(|v| !v.is_string())
    {
        return Err("Invalid exact task or continuation identity".into());
    }
    Ok(())
}

fn prepare_command(
    store: &Store,
    root: &str,
    r: &Receipt,
    name: &str,
    args: &Value,
    original: Option<(deck2_shared::OriginalTaskBinding, String)>,
    records: &[Value],
) -> Result<(Value, Vec<Task>), String> {
    if let Some(result) = historical_tool(store, r, name, args, records)? {
        let changes = if name == "deck_task_integrate" && args.get("findingResolutions").is_some() {
            let task = load_command_task(store, r, args)?;
            integration_changes(store, r, args, task)?
        } else {
            vec![]
        };
        return Ok((result, changes));
    }
    if name == "deck_delegate" {
        let admitted = r
            .configuration
            .as_ref()
            .and_then(|s| s.session_contract.as_ref())
            .ok_or("Missing admitted session authority")?;
        let (task, result) = prepare_delegation(store, r, admitted, args, original, records)?;
        return Ok((result, vec![task]));
    }
    prepare_attempt_command(store, root, r, name, args)
}

fn load_command_task(store: &Store, r: &Receipt, args: &Value) -> Result<Task, String> {
    store.logical_task(
        &r.session,
        args["taskId"].as_str().ok_or("taskId required")?,
    )
}

fn integration_changes(
    store: &Store,
    r: &Receipt,
    args: &Value,
    mut task: Task,
) -> Result<Vec<Task>, String> {
    let mut changes = crate::session_structured::resolutions(store, &r.session, &mut task, args)?;
    changes.push(task);
    Ok(changes)
}

fn prepare_attempt_command(
    store: &Store,
    root: &str,
    r: &Receipt,
    name: &str,
    args: &Value,
) -> Result<(Value, Vec<Task>), String> {
    let mut task = load_command_task(store, r, args)?;
    check_owner(store, r, &task)?;
    if name == "deck_task_integrate" && args["attempt"].as_u64().is_none_or(|n| n == 0) {
        return Err("Integration requires an exact positive attempt".into());
    }
    let number = args["attempt"]
        .as_u64()
        .unwrap_or_else(|| task.number(task.attempts.len() - 1));
    let index = task.attempt_index(number).ok_or("Unknown exact attempt")?;
    let logical = task.logical_id().to_string();
    let attempt = task
        .attempts
        .get_mut(index)
        .ok_or("Unknown exact attempt")?;
    match name {
        "deck_task_result" => {
            let result = current_report(store, &task.id, &logical, &task.owner, number, attempt)?;
            Ok((result, vec![]))
        }
        "deck_task_cancel" => {
            crate::tasks::cancel_attempt(attempt);
            let result = json!({"taskId": logical, "attempt": number, "phase": attempt.phase});
            Ok((result, vec![task]))
        }
        "deck_task_integrate" => {
            let result = record_integration(
                store, root, &r.attempt, args, &task.id, &logical, number, attempt,
            )?;
            Ok((result, integration_changes(store, r, args, task)?))
        }
        _ => Err("Unknown session task tool".into()),
    }
}

fn persist_task_change(
    tx: &rusqlite::Transaction<'_>,
    name: &str,
    mut task: Task,
) -> Result<(), String> {
    if name == "deck_delegate" {
        record_acceptance(tx, &mut task)?;
    }
    let prior: Option<String> = tx
        .query_row("SELECT body FROM tasks WHERE id=?1", [&task.id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|_| "Cannot read prior task")?;
    let prior = prior
        .map(|s| serde_json::from_str::<Task>(&s).map_err(|_| "Corrupt prior task"))
        .transpose()?;
    crate::task_panel::record(tx, &task, prior.as_ref())?;
    tx.execute(
        "INSERT INTO tasks VALUES (?1,?2) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
        params![
            task.id,
            serde_json::to_string(&task).map_err(|_| "Cannot encode task")?
        ],
    )
    .map_err(|_| "Cannot persist task operation")?;
    if name == "deck_task_cancel" {
        record_terminal_events(tx, &task)?;
    }
    Ok(())
}

fn record_acceptance(tx: &rusqlite::Transaction<'_>, task: &mut Task) -> Result<(), String> {
    let a = task.attempts.last_mut().ok_or("Attempt missing")?;
    let body = json!({"taskId":task.id,"attempt":a.number});
    tx.execute("INSERT INTO session_events(session,task,attempt,kind,body) VALUES (?1,?2,?3,'task.accepted',?4)",params![task.session,task.id,a.id,body.to_string()]).map_err(|_|"Cannot persist acceptance order")?;
    let mut state: Value = serde_json::from_str(a.structured.as_deref().unwrap_or("{}"))
        .map_err(|_| "Invalid attempt state")?;
    state["acceptedSeq"] = json!(tx.last_insert_rowid());
    a.structured = Some(state.to_string());
    Ok(())
}

fn persist_command_receipt(
    tx: &rusqlite::Transaction<'_>,
    root: &str,
    r: &Receipt,
    name: &str,
    args: &Value,
    call: &str,
    encoded: &str,
    result: &Value,
) -> Result<(), String> {
    tx.execute(
        "INSERT INTO task_calls VALUES (?1,?2,?3,?4) ON CONFLICT(root,call) DO NOTHING",
        params![
            root,
            if name == "deck_task_result" {
                format!("read:{}", digest(format!("{call}:{result}").as_bytes()))
            } else {
                call.to_string()
            },
            encoded,
            result.to_string()
        ],
    )
    .map_err(|_| "Cannot persist task operation receipt")?;
    if name == "deck_task_integrate" {
        let admitted = r
            .configuration
            .as_ref()
            .and_then(|s| s.session_contract.as_ref())
            .ok_or("Missing admitted session authority")?;
        tx.execute(
            "INSERT INTO session_events(session,task,attempt,kind,body) VALUES (?1,?2,?3,?4,?5)",
            params![
                r.session,
                admitted.lead_task,
                r.attempt,
                format!("integration:{call}"),
                json!({"receiptId":root,"commandId":call,"input":args,"result":result}).to_string()
            ],
        )
        .map_err(|_| "Cannot persist integration event")?;
    }
    Ok(())
}

pub(crate) fn check_owner(
    store: &Store,
    r: &deck2_shared::Receipt,
    t: &Task,
) -> Result<(), String> {
    let lead = r
        .configuration
        .as_ref()
        .and_then(|s| s.session_contract.as_ref())
        .ok_or("Caller session contract missing")?;
    if let Some(o) = &t.original {
        if t.session != r.session || o.lead != lead.lead_task {
            return Err("Task belongs to another session or logical Lead".into());
        }
        return Ok(());
    }
    let origin = store
        .get(&t.root)?
        .and_then(|r| r.configuration)
        .and_then(|s| s.session_contract)
        .ok_or("Origin contract missing")?;
    if t.session != r.session || origin.lead_task != lead.lead_task {
        return Err("Task belongs to another session or logical Lead".into());
    }
    Ok(())
}
