use super::{App, problem};
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use deck2_shared::{API, Workspace};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    sync::atomic::Ordering,
};

#[derive(serde::Deserialize)]
struct WorkspaceQuery { transport: Option<String> }

async fn workspace(State(app): State<App>, uri: axum::http::Uri) -> Response {
    if axum::extract::Query::<WorkspaceQuery>::try_from_uri(&uri)
        .is_ok_and(|q| q.transport.as_deref() == Some("events")) {
        return crate::workspace_events::bootstrap(app).await;
    }
    tokio::task::spawn_blocking(move || workspace_response(&app))
        .await
        .unwrap_or_else(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())
}

pub(super) fn workspace_response(app: &App) -> Response {
    match project_workspace(app) {
        Ok(value) => Json(value).into_response(),
        Err(error) => error,
    }
}

pub(crate) fn project_workspace(app: &App) -> Result<serde_json::Value, Response> {
    // Match admission lock order. Release shared state before projecting JSON.
    let mut trace = crate::latency::Trace::new("workspace");
    let active = trace.lock(&app.active, crate::latency::Lock::Active);
    let history = trace.lock(&app.history, crate::latency::Lock::History);
    let store = trace.lock(&app.store, crate::latency::Lock::Store);
    let storage = |error: String| problem(StatusCode::SERVICE_UNAVAILABLE, "storage", error);
    // Capture the durable rows under the admission locks. Only turns with
    // approvals or a possible steering role need decoding before release.
    #[cfg(test)]
    crate::workspace_events::RECEIPT_SCANS.with(|count| count.set(count.get() + 1));
    let receipt_rows = (|| -> rusqlite::Result<Vec<(String, bool)>> {
        let mut stmt = store.conn.prepare_cached(
            "SELECT body, COALESCE(json_array_length(body, '$.decisions') > 0
             OR json_extract(body, '$.phase') IN ('queued', 'running'), false)
             FROM receipts ORDER BY rowid",
        )?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
    })().map_err(|_| storage("State read failed".into()))?;
    let decode = |body: &str| {
        serde_json::from_str::<deck2_shared::Receipt>(body)
            .map_err(|_| storage("Corrupt receipt; preserve state for inspection".into()))
    };
    let relevant_receipts: Vec<_> = receipt_rows.iter()
        .filter(|(_, relevant)| *relevant)
        .map(|(body, _)| decode(body))
        .collect::<Result<_, _>>()?;
    let mut tasks = store.tasks().map_err(storage)?;
    let sessions = store.sessions().map_err(storage)?;
    let host_id = store.host_id().map_err(storage)?;
    let queue_paused = store.queue_paused().map_err(storage)?;
    let trusted =
        !app.project.is_empty() && store.trusted_project(&app.project).map_err(storage)?;
    let steerable_queued =
        crate::steering::eligible_queue_ids(&store, &relevant_receipts).map_err(storage)?;
    let dismissal_blockers: Vec<_> = tasks
        .iter()
        .map(|task| {
            crate::task_panel::failure_dismissal_blocker(task, &relevant_receipts, |attempt| {
                active.contains_key(&format!("child:{attempt}"))
            })
        })
        .collect();
    let process_active = active.keys().any(|key| key != crate::quota::AGY_REFRESH_KEY);
    let active_receipts: std::collections::HashSet<_> = active.keys().cloned().collect();
    let default_session = if store.session.is_empty() {
        sessions
            .first()
            .map(|session| session.id.clone())
            .unwrap_or_default()
    } else {
        store.session.clone()
    };

    let broken = app.broken.load(Ordering::SeqCst);
    let unavailable =
        broken.then(|| "Receipt persistence failed; dispatch is blocked.".to_string());
    let availability = if broken {
        Some("Receipt persistence failed. Stop Deck and inspect its state directory; dispatch is blocked.".into())
    } else {
        app.runner_available_for(&store, &app.project)
    };
    let projects = store.projects().unwrap_or_default();
    let project_trust: BTreeMap<_, _> = projects
        .iter()
        .map(|p| {
            (
                p.id.clone(),
                store.trusted_project(&p.root).unwrap_or(false),
            )
        })
        .collect();
    let project_availability: BTreeMap<_, _> = projects
        .iter()
        .map(|p| {
            let reason = unavailable
                .clone()
                .or_else(|| crate::projects::validate(p).err())
                .or_else(|| app.runner_available_for(&store, &p.root));
            (p.id.clone(), reason)
        })
        .collect();
    let mut reconnected = Vec::new();
    let mut availability_by_runner = HashMap::new();
    let session_availability: BTreeMap<_, _> = sessions
        .iter()
        .filter_map(|session| {
            if let Err(error) = store
                .authorized_binding(&session.project)
                .and_then(|current| {
                    if session.imported_history.is_some() {
                        crate::projects::validate(&current)?;
                    }
                    if current != session.project {
                        reconnected.push(session.id.clone());
                    }
                    Ok(())
                })
            {
                return Some((session.id.clone(), Some(error)));
            }
            let runner = &session.contract.as_ref()?.members.get("lead")?.runner_id;
            let root = &session.project.root;
            let reason = availability_by_runner
                .entry((runner, root))
                .or_insert_with(|| {
                    unavailable.clone().or_else(|| match runner.as_str() {
                        "opencode" => crate::connected_opencode::source::executable().err(),
                        crate::agy::RUNNER => crate::agy::executable().err(),
                        crate::claude::RUNNER => crate::claude::executable()
                            .and_then(|_| crate::claude::node_runtime())
                            .err(),
                        "codex" => app.runner_available_for(&store, root),
                        _ => Some("Selected runner is unavailable".into()),
                    })
                });
            Some((session.id.clone(), reason.clone()))
        })
        .collect();
    let team = app.team.lock().unwrap();
    let team_disabled =
        "Team investigation is disabled for new work. Review Configuration to re-enable it.";
    let team_availability = |project: &str, is_initial| {
        if !store
            .configuration_for(project)
            .is_ok_and(|c| c.team_enabled)
        {
            Some(team_disabled.to_string())
        } else if team
            .as_ref()
            .is_some_and(|runner| runner.matches_project(project))
        {
            None
        } else if is_initial {
            Some(app.team_unavailable.lock().unwrap().clone())
        } else {
            Some("Investigator is not prepared for this project.".to_string())
        }
    };
    let team_availability_for_initial = team_availability(&app.project, true);
    let project_team_availability: BTreeMap<_, _> = projects
        .iter()
        .map(|p| (p.id.clone(), team_availability(&p.root, false)))
        .collect();
    drop(team);

    let mut boundary_by_session = HashMap::new();
    let decision_notifications: HashMap<_, Vec<_>> = relevant_receipts
        .iter()
        .filter(|receipt| !receipt.decisions.is_empty())
        .map(|receipt| {
            let offset = *boundary_by_session
                .entry(&receipt.session)
                .or_insert_with(|| history.notification_boundary(&receipt.session).unwrap_or(0));
            let occurrences = receipt.decisions.iter().map(|decision| {
                crate::web_push::decision_occurrence(&store, receipt, decision)
                    .ok()
                    .flatten()
                    .map(|(seq, _)| seq + offset)
            }).collect();
            (receipt.id.as_str(), occurrences)
        })
        .collect();
    let decision_revisions = (|| -> rusqlite::Result<BTreeMap<String, u64>> {
        let mut stmt = store
            .conn
            .prepare_cached("SELECT session, COUNT(*) FROM decision_commands GROUP BY session")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    })()
    .map_err(|_| storage("Decision revisions unavailable".into()))?;
    let mut issues = crate::execution_issue::Projection::read(&store.conn).unwrap_or_else(|_| {
        eprintln!("Execution diagnostics unavailable for workspace");
        Default::default()
    });
    let mut lead_images = store.lead_image_projection(None).map_err(storage)?;
    let mut skill_deliveries =
        crate::session_skills::DeliveryProjection::read(&store.conn).map_err(storage)?;
    drop(boundary_by_session);
    drop(availability_by_runner);
    trace.release();
    drop(store);
    drop(history);
    drop(active);

    let mut receipts = receipt_rows.into_iter()
        .map(|(body, _)| decode(&body))
        .collect::<Result<Vec<_>, _>>()?;
    for receipt in &mut receipts {
        receipt.lead_images = lead_images.remove(&receipt.id).unwrap_or_default();
    }
    crate::observations::project(&mut receipts, &mut tasks, &sessions);
    let snapshot = Workspace {
        tasks,
        team_availability: team_availability_for_initial,
        host_id,
        sessions,
        queue_paused,
        steering_unavailable: "Live steering requires a running Lead turn that accepts live input.".into(),
        trusted,
        api: API,
        session: default_session,
        project: app.project.clone(),
        runner: "Codex · reviewed edits / read-only".into(),
        availability,
        receipts,
    };
    let mut value = serde_json::to_value(&snapshot).unwrap();
    for (receipt, value) in snapshot
        .receipts
        .iter()
        .zip(value["receipts"].as_array_mut().unwrap())
    {
        crate::execution_view::project_receipt(receipt, value);
        if receipt.phase == deck2_shared::Phase::Uncertain
            && (active_receipts.contains(&receipt.id)
                || receipt.native_pid.and_then(|pid| i32::try_from(pid).ok())
                    .is_some_and(|pid| pid > 1 && !crate::claude::process_group_stopped(pid)))
        {
            value["settling"] = json!(true);
        }
        issues.attach(&receipt.session, &receipt.id, &receipt.attempt, &receipt.phase, value["settling"] == true, value);
        skill_deliveries.attach(&receipt.session, &receipt.id, &receipt.attempt, value);
        if receipt.lead_images.is_empty() {
            value["leadImages"] = json!([]);
        }
        if let Some(notifications) = decision_notifications.get(receipt.id.as_str()) {
            for (at, seq) in notifications.iter().enumerate() {
                if let Some(seq) = seq {
                    value["decisions"][at]["notificationSeq"] = json!(seq);
                }
            }
        }
    }
    for ((value, task), blocker) in value["tasks"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(&snapshot.tasks)
        .zip(dismissal_blockers)
    {
        let attempts = value["attempts"].as_array_mut().unwrap();
        for (attempt, value) in task.attempts.iter().zip(attempts.iter_mut()) {
            issues.attach(&task.session, &task.id, &attempt.id, &attempt.phase,
                attempt.settled_ms.is_none() && attempt.phase == deck2_shared::Phase::Uncertain, value);
            skill_deliveries.attach(&task.session, &task.id, &attempt.id, value);
        }
        if let Some(blocker) = blocker {
            let attempt = attempts.last_mut().unwrap();
            attempt["failure_dismissal_blocker"] = json!(blocker);
        }
    }
    value["steerable_queued"] = json!(steerable_queued);
    value["process_active"] = json!(process_active);
    if !app.project.is_empty() {
        value["initial_project"] = json!(crate::projects::id(&app.project));
    }
    value["projects"] = json!(projects);
    value["project_trust"] = json!(project_trust);
    value["project_availability"] = json!(project_availability);
    value["reconnected_sessions"] = json!(reconnected);
    value["session_availability"] = json!(session_availability);
    value["project_team_availability"] = json!(project_team_availability);
    value["decision_revisions"] = json!(decision_revisions);
    if let Some(engine) = app.remote_engine.get() {
        value["preview_revision"] = json!(engine.preview_revision());
    }
    Ok(value)
}

pub(super) fn routes() -> Router<App> {
    Router::new().route("/api/workspace", get(workspace)).route(
        "/api/workspace/events",
        get(crate::workspace_events::events),
    )
}
