use crate::{Store, server::App};
use deck2_shared::{Phase, Task, TaskAttempt};
use std::time::Duration;

pub(crate) fn update(
    app: &App,
    task: &str,
    attempt: &str,
    f: impl FnOnce(&mut TaskAttempt),
) -> Result<(), String> {
    let store = app.store.lock().map_err(|_| "State lock failed")?;
    let mut task = store.task(task)?;
    let a = task
        .attempts
        .iter_mut()
        .find(|a| a.id == attempt)
        .ok_or("Attempt missing")?;
    f(a);
    if !a.phase.active() {
        a.context.compacting = None;
    }
    if a.phase != Phase::Running {
        a.context.provider_retry = None;
    }
    store.save_normal_task(&task)
}
pub fn start(app: App, task: String, attempt: String) {
    tokio::spawn(async move {
        let execution = app.clone();
        let task_id = task.clone();
        let attempt_id = attempt.clone();
        let result = tokio::spawn(async move { run(&execution, &task_id, &attempt_id).await })
            .await
            .unwrap_or_else(|_| {
                Err("member_cleanup_uncertain: execution worker exited unexpectedly".into())
            });
        if let Err(error) = result
            && update(&app, &task, &attempt, |a| record_worker_failure(a, error)).is_err()
        {
            app.storage_failed();
        }
        let refresh = settle_member_decisions(&app, &task, &attempt).unwrap_or_else(|_| {
            app.storage_failed();
            false
        });
        let wake = {
            let mut store = app.store.lock().unwrap();
            if app
                .shutdown_requested
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                Ok(())
            } else {
                store.enqueue_task_outcome(&task, &attempt)
            }
        };
        if let Err(error) = wake {
            let _ = update(&app, &task, &attempt, |a| {
                a.detail
                    .push_str(&format!(" Lead continuation unavailable: {error}"))
            });
        }
        app.clear_active(&format!("child:{attempt}"));
        if refresh {
            crate::quota::refresh_agy_after_member(app, task, attempt);
        }
    });
}
fn record_worker_failure(attempt: &mut TaskAttempt, error: String) {
    attempt.phase = if error.starts_with("member_cleanup_uncertain:") {
        attempt.settled_ms = None;
        Phase::Uncertain
    } else {
        worker_exit_phase(attempt)
    };
    if attempt.phase != Phase::Uncertain {
        attempt.settled_ms = Some(crate::now());
    }
    attempt.detail = error;
}

fn worker_exit_phase(attempt: &TaskAttempt) -> Phase {
    if attempt.cancel_requested && (attempt.native_pid.is_none() || attempt.settled_ms.is_some()) {
        Phase::Cancelled
    } else if attempt.settled_ms.is_none()
        && (attempt.dispatch_ms.is_some() || attempt.native_pid.is_some())
    {
        Phase::Uncertain
    } else {
        Phase::Failed
    }
}

fn settle_member_decisions(app: &App, task: &str, attempt: &str) -> Result<bool, String> {
    use deck2_shared::DecisionState;
    let owns = |d: &deck2_shared::Decision| d.task.as_deref() == Some(task) && d.attempt == attempt;
    let (root, settled, refresh) = {
        let store = app.store.lock().map_err(|_| "State lock failed")?;
        let t = store.task(task)?;
        let a = t
            .attempts
            .iter()
            .find(|a| a.id == attempt)
            .ok_or("Attempt missing")?;
        let root = t.authority_root(a);
        let r = store.get(root)?.ok_or("Requesting Lead missing")?;
        let refresh = t.attempts.last().is_some_and(|last| last.id == attempt)
            && crate::quota::eligible_agy_member(&t, a);
        if !r.decisions.iter().any(|d| {
            owns(d)
                && matches!(
                    d.state,
                    DecisionState::Pending | DecisionState::Responded | DecisionState::Delivered
                )
        }) {
            return Ok(refresh);
        }
        (root.to_string(), a.settled_ms.is_some(), refresh)
    };
    let delivered_state = if settled {
        DecisionState::Settled
    } else {
        DecisionState::Uncertain
    };
    app.change(&root, |r| {
        for d in r.decisions.iter_mut().filter(|d| owns(d)) {
            match d.state {
                DecisionState::Pending | DecisionState::Responded => {
                    d.state = DecisionState::Invalidated;
                    d.detail = "Member authority ended; no outstanding reply may authorize another attempt".into();
                }
                DecisionState::Delivered => d.state = delivered_state.clone(),
                _ => {}
            }
        }
    })?;
    Ok(refresh)
}

pub(super) async fn run(app: &App, task: &str, attempt: &str) -> Result<(), String> {
    let session = app.store.lock().unwrap().task(task)?.session;
    let app = &app.for_session(&session)?;
    let initial = { app.store.lock().unwrap().task(task)? };
    if initial.owner == crate::session_contract::RETIRED_SETUP {
        return Err("Setup specialist retired".into());
    }
    validate_original_task(app, &initial)?;
    {
        let store = app.store.lock().unwrap();
        let t = store.task(task)?;
        let a = t
            .attempts
            .iter()
            .find(|a| a.id == attempt)
            .ok_or("Attempt missing")?;
        validate_authority(&store, &t, a)?;
        if a.phase != Phase::Preparing || a.cancel_requested {
            return Err("Member preparation lease revoked".into());
        }
    }
    let t = app.store.lock().unwrap().task(task)?;
    let a = t
        .attempts
        .iter()
        .find(|a| a.id == attempt)
        .ok_or("Attempt missing")?;
    match crate::member_integration::Integration::for_attempt(&t, a)? {
        crate::member_integration::Integration::Codex => {
            crate::codex_member::run(app, task, attempt).await
        }
        crate::member_integration::Integration::OpenCode => {
            crate::connected_opencode::execution::member(app, task, attempt).await
        }
        crate::member_integration::Integration::Claude => {
            crate::claude::member::run(app, task, attempt).await
        }
        crate::member_integration::Integration::Agy => {
            crate::agy::member::run(app, task, attempt).await
        }
    }
}

pub(crate) async fn cancelled(app: &App, task: &str, attempt: &str) {
    loop {
        if app
            .shutdown_requested
            .load(std::sync::atomic::Ordering::SeqCst)
            || !app.persistence_available()
            || app.store.lock().unwrap().task(task).ok().is_none_or(|t| {
                t.attempts
                    .iter()
                    .find(|a| a.id == attempt)
                    .is_none_or(|a| a.cancel_requested || !a.phase.active())
            })
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

pub(crate) fn validate_authority(store: &Store, t: &Task, a: &TaskAttempt) -> Result<(), String> {
    let r = store
        .get(t.authority_root(a))?
        .ok_or("Current requesting Lead unavailable")?;
    let session = store.session_by_id(&t.session)?;
    let admitted = a
        .configuration
        .as_ref()
        .and_then(|s| s.session_contract.as_ref())
        .ok_or("Attempt admission unavailable")?;
    let current = session
        .contract
        .as_ref()
        .ok_or("Current session unavailable")?;
    if r.cancel_requested
        || r.phase == Phase::Cancelled
        || r.session != t.session
        || a.authority.as_ref().is_some_and(|v| v.attempt != r.attempt)
        || current.lead_task != admitted.lead_task
        || current.generation != admitted.generation
        || current.grants_revoked_at > admitted.grants_revoked_at
    {
        return Err("Current requesting Lead authority revoked or replaced".into());
    }
    Ok(())
}
pub(crate) fn validate_original_task(app: &App, t: &Task) -> Result<(), String> {
    let Some(original) = &t.original else {
        return Ok(());
    };
    let history = app
        .history
        .lock()
        .map_err(|_| "Original history unavailable")?;
    let store = app.store.lock().map_err(|_| "State lock failed")?;
    store.execution_project(&t.session)?;
    let (current, owner) =
        history.task_binding(&store.session_by_id(&t.session)?, &original.task_id)?;
    if current != *original || owner != t.owner {
        return Err("Original task identity or source changed".into());
    }
    Ok(())
}
