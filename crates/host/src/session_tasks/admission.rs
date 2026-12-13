use super::command::check_owner;
use crate::{Store, tasks::digest};
use deck2_shared::{Mode, Phase, Receipt, Task, TaskAttempt};
use serde_json::{Value, json};

fn member_choice_error(contract: &deck2_shared::SessionContract) -> String {
    let ids = crate::session_contract::configured_member_ids(contract).collect::<Vec<_>>();
    if ids.is_empty() {
        "No members are assigned for new tasks. Assign a member in Session assignments.".into()
    } else {
        format!(
            "Choose a configured member role ID for agent. Available IDs: {}.",
            ids.join(", ")
        )
    }
}

pub(super) fn prepare_delegation(
    store: &Store,
    r: &Receipt,
    contract: &deck2_shared::SessionContract,
    args: &Value,
    original: Option<(deck2_shared::OriginalTaskBinding, String)>,
    records: &[Value],
) -> Result<(Task, Value), String> {
    let member = delegated_member(contract, args)?;
    let prompt = args["task"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 16384)
        .ok_or("Bounded task required")?;
    let mut task = delegation_task(store, r, contract, original, member, args)?;
    let claims = delegation_claims(store, r, &mut task, args, records)?;
    let continuity = validate_continuity(&task, args)?;
    let state = json!({
        "state": claims,
        "continuity": continuity,
        "continuityJustification": args["continuityJustification"],
    });
    let snapshot = member_admission(store, r, contract, &task, member)?;
    let attempt = admitted_attempt(store, r, &task, prompt, state, snapshot)?;
    task.attempts.push(attempt);
    task.revision += 1;
    let result = json!({"taskId":task.logical_id(),"internalTaskId":task.id,"attempt":task.number(task.attempts.len()-1),"memberId":task.owner});
    Ok((task, result))
}

fn delegated_member<'a>(
    contract: &deck2_shared::SessionContract,
    args: &'a Value,
) -> Result<&'a str, String> {
    let member = args["agent"]
        .as_str()
        .ok_or("agent required")?
        .trim_start_matches("deck-");
    if member == crate::session_contract::RETIRED_SETUP {
        return Err("Setup is retired. Use any existing report as evidence for a new apply-fast repair or investigate diagnosis.".into());
    }
    if member == "lead" || !crate::session_contract::MEMBERS.contains(&member) {
        return Err(member_choice_error(contract));
    }
    Ok(member)
}

fn delegation_task(
    store: &Store,
    r: &Receipt,
    contract: &deck2_shared::SessionContract,
    original: Option<(deck2_shared::OriginalTaskBinding, String)>,
    member: &str,
    args: &Value,
) -> Result<Task, String> {
    if let Some(id) = args["continueTaskId"].as_str() {
        return continuation_task(store, r, contract, original, member, id);
    }
    if !contract.members.contains_key(member) {
        return Err(member_choice_error(contract));
    }
    Ok(Task {
        original: None,
        structured: None,
        id: uuid::Uuid::new_v4().to_string(),
        session: r.session.clone(),
        root: r.id.clone(),
        parent_attempt: r.attempt.clone(),
        owner: member.into(),
        scope: vec![],
        acceptance: args
            .get("acceptance")
            .map(Value::to_string)
            .unwrap_or_else(|| "Task as delegated".into()),
        revision: 1,
        attempts: vec![],
    })
}

fn delegation_claims(
    store: &Store,
    r: &Receipt,
    task: &mut Task,
    args: &Value,
    records: &[Value],
) -> Result<Value, String> {
    let dependency_state =
        crate::session_decisions::delegation(store, r, task.structured.as_deref(), args)?;
    let structured = crate::session_structured::merge_with_history(
        store,
        &r.session,
        Some(&dependency_state.to_string()),
        args,
        records,
    )?;
    if let Some(acceptance) = structured.get("acceptance") {
        task.acceptance = acceptance.to_string();
    }
    task.structured = Some(structured.to_string());
    Ok(structured)
}

fn validate_continuity<'a>(task: &Task, args: &'a Value) -> Result<&'a str, String> {
    let continuity = args["continuity"].as_str().unwrap_or("auto");
    if !["auto", "fresh", "native"].contains(&continuity) {
        return Err("Invalid native continuity selection".into());
    }
    if args.get("continuityJustification").is_some_and(|v| {
        !v.as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 512)
    }) {
        return Err("Invalid native justification".into());
    }
    if continuity == "native" && task.owner == "quality" {
        return Err("review-native-forbidden".into());
    }
    if task.acceptance.len() > 8192 {
        return Err("Structured acceptance exceeds the supported bound".into());
    }
    if task.attempts.len() >= 32 {
        return Err("Task attempt limit reached".into());
    }
    Ok(continuity)
}

fn member_admission(
    store: &Store,
    r: &Receipt,
    contract: &deck2_shared::SessionContract,
    task: &Task,
    member: &str,
) -> Result<deck2_shared::AdmissionSnapshot, String> {
    // Refresh executable/capability admission from the current Lead while
    // preserving the task's immutable recorded member assignment.
    let mut snapshot = store.admission_snapshot_for(
        &store.session_by_id(&r.session)?.project.root,
        &Mode::SessionV1,
    )?;
    snapshot.session_contract = Some(contract.clone());
    if snapshot.runner.is_none() {
        snapshot.runner = r.configuration.as_ref().and_then(|s| s.runner.clone());
    }
    let recorded = task
        .original
        .as_ref()
        .map(|o| o.assignment.clone())
        .or_else(|| {
            task.attempts
                .first()
                .and_then(|a| a.configuration.as_ref())
                .and_then(|s| s.session_contract.as_ref())
                .and_then(|c| c.members.get(member))
                .cloned()
        });
    if let Some(assignment) = recorded {
        snapshot
            .session_contract
            .as_mut()
            .ok_or("Current contract missing")?
            .members
            .insert(member.into(), assignment);
    }
    // Provisional while waiting; launch admission below refreshes only the mode.
    if let Some(c) = snapshot.session_contract.as_mut() {
        c.approvals = store
            .session_by_id(&r.session)?
            .contract
            .ok_or("Session contract missing")?
            .approvals;
    }
    Ok(snapshot)
}

fn admitted_attempt(
    store: &Store,
    r: &Receipt,
    task: &Task,
    prompt: &str,
    state: Value,
    mut snapshot: deck2_shared::AdmissionSnapshot,
) -> Result<TaskAttempt, String> {
    let member = &task.owner;
    let assignment = snapshot
        .session_contract
        .as_ref()
        .and_then(|c| c.members.get(member))
        .ok_or("Recorded member assignment missing")?;
    let model = assignment.model_id.clone();
    let runner_id = assignment.runner_id.clone();
    let integration = crate::member_integration::Integration::select(&runner_id)?;
    let assignment = assignment.clone();
    let trusted = store.trusted_project(&snapshot.project.root)?;
    let pin = if matches!(runner_id.as_str(), "claude" | "agy") {
        store.waiting_runner_pin(&runner_id)?
    } else {
        None
    };
    let provenance = integration.provenance(&mut snapshot, &assignment, member, trusted, pin)?;
    Ok(TaskAttempt {
        failure_dismissal: None,
        number: task
            .attempts
            .last()
            .map(|_| task.number(task.attempts.len() - 1) + 1)
            .unwrap_or_else(|| task.original.as_ref().map(|o| o.maximum + 1).unwrap_or(1)),
        authority: Some(deck2_shared::AttemptAuthority {
            root: r.id.clone(),
            attempt: r.attempt.clone(),
        }),
        context: Default::default(),
        text: String::new(),
        native_pid: None,
        structured: Some(state.to_string()),
        configuration: Some(snapshot),
        preparation_ms: None,
        tool_connection_ms: None,
        id: uuid::Uuid::new_v4().to_string(),
        prompt: prompt.into(),
        source_report: task
            .attempts
            .last()
            .and_then(|a| a.report.as_ref())
            .map(|r| r.digest.clone())
            .or_else(|| {
                task.original
                    .as_ref()
                    .and_then(|o| o.predecessor["reportDigest"].as_str())
                    .map(str::to_string)
            }),
        phase: Phase::Accepted,
        detail: if runner_id == "opencode" {
            "Durably accepted; waiting for the exclusive OpenCode delegated lane"
        } else {
            "Durably accepted; waiting for delegated capacity before native preparation"
        }
        .into(),
        requested_model: model,
        observed_model: None,
        provenance,
        native_session: None,
        native_message: None,
        guidance_open: false,
        guidance: vec![],
        generation: uuid::Uuid::new_v4().to_string(),
        accepted_ms: crate::now(),
        dispatch_ms: None,
        acknowledgment_ms: None,
        first_output_ms: None,
        first_activity_ms: None,
        settled_ms: None,
        cancel_requested: false,
        report: None,
        treatments: vec![],
    })
}

fn continuation_task(
    store: &Store,
    r: &Receipt,
    contract: &deck2_shared::SessionContract,
    original: Option<(deck2_shared::OriginalTaskBinding, String)>,
    member: &str,
    id: &str,
) -> Result<Task, String> {
    let t = match store.logical_task(&r.session, id) {
        Ok(t) => t,
        Err(e) if e == "Unknown task" => {
            let (binding, owner) = original.clone().ok_or(e)?;
            resume_original(store, r, contract, id, binding, owner)?
        }
        Err(e) => return Err(e),
    };
    check_owner(store, r, &t)?;
    if t.owner != member {
        return Err("Continuation cannot transfer the recorded owner".into());
    }
    if let Some(last) = t.attempts.last()
        && (last.phase.active() || last.phase == Phase::Uncertain)
    {
        return Err("Task ownership is not settled".into());
    }
    verify_original_source(&t, original.as_ref())?;
    Ok(t)
}

fn verify_original_source(
    t: &Task,
    original: Option<&(deck2_shared::OriginalTaskBinding, String)>,
) -> Result<(), String> {
    if let Some(binding) = &t.original {
        let (current, owner) = original.ok_or("Original source validation required")?;
        if binding != current || owner != &t.owner {
            return Err("Original task source or binding changed".into());
        }
    }
    Ok(())
}

fn resume_original(
    store: &Store,
    r: &Receipt,
    contract: &deck2_shared::SessionContract,
    id: &str,
    binding: deck2_shared::OriginalTaskBinding,
    owner: String,
) -> Result<Task, String> {
    if binding.task_id != id || binding.lead != contract.lead_task {
        return Err("Original task identity mismatch".into());
    }
    let key = format!(
        "original-{}",
        digest(&serde_json::to_vec(&(&binding.source, &r.session, id)).unwrap())
    );
    if store
        .tasks()?
        .iter()
        .any(|t| t.id == key || (t.session == r.session && t.logical_id() == id))
    {
        return Err("Original task binding collision".into());
    }
    Ok(Task {
        id: key,
        session: r.session.clone(),
        root: r.id.clone(),
        parent_attempt: r.attempt.clone(),
        owner,
        structured: Some(binding.claims.to_string()),
        scope: vec![],
        acceptance: "Original delegated task".into(),
        revision: 1,
        attempts: vec![],
        original: Some(binding),
    })
}
