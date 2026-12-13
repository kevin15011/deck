//! Scoped project effects for image sharing, Git inspection, and previews.
use super::{Scope, live};
use crate::server::App;
use deck2_shared::Mode;
use serde_json::{Value, json};
use std::sync::Arc;

fn image_share_authority(
    s: &Scope,
    app: &App,
    store: &crate::Store,
) -> Result<deck2_shared::Receipt, String> {
    if s.member_task.is_some()
        || !app.persistence_available()
        || app
            .shutdown_requested
            .load(std::sync::atomic::Ordering::SeqCst)
        || !live(s, store)
    {
        return Err("Lead image sharing authority revoked".into());
    }
    let receipt = store
        .get(&s.root)?
        .filter(|r| r.mode == Mode::SessionV1)
        .ok_or("Lead receipt unavailable")?;
    let binding = store.session_project(&s.session)?;
    if receipt.configuration.as_ref().map(|config| &config.project) != Some(&binding) {
        return Err("Lead project binding changed".into());
    }
    Ok(receipt)
}

pub(super) async fn share_image(s: &Scope, app: &App, args: &Value) -> Result<Value, String> {
    let request = crate::images::ShareImage::parse(args)?;
    let fingerprint = request.fingerprint();
    let project = {
        let store = app.store.lock().map_err(|_| "State lock failed")?;
        let receipt = image_share_authority(s, app, &store)?;
        if let Some(id) =
            store.existing_lead_image(&receipt.id, &request.request_id, &fingerprint)?
        {
            return Ok(json!({"imageId": id}));
        }
        receipt
            .configuration
            .ok_or("Lead admission missing")?
            .project
    };
    let path = request.source_path().to_owned();
    let decoded =
        crate::images::decode_image(move || crate::images::read_project_image(&project, &path))
            .await;
    let id = commit_shared_image(s, app, &request, &fingerprint, decoded)?;
    Ok(json!({"imageId": id}))
}

pub(super) fn commit_shared_image(
    s: &Scope,
    app: &App,
    request: &crate::images::ShareImage,
    fingerprint: &str,
    decoded: Result<(deck2_shared::ImageAttachment, Vec<u8>), String>,
) -> Result<String, String> {
    // Shutdown uses the admission lock, cancellation and grant revocation use
    // the Store, and bridge retirement uses the credential lock. Hold all
    // three through publication so none can pass the final check mid-commit.
    let _admission = app.active.lock().map_err(|_| "Admission lock failed")?;
    let store = app.store.lock().map_err(|_| "State lock failed")?;
    let receipt = image_share_authority(s, app, &store)?;
    let credentials = app
        .session_credentials
        .lock()
        .map_err(|_| "Session credential lock failed")?;
    if credentials.get(&s.key()) != Some(&s.token) {
        return Err("Lead image sharing authority revoked".into());
    }
    store.publish_lead_image(&receipt, request, fingerprint, decoded)
}

pub(super) async fn inspect_git(s: &Arc<Scope>, app: &App, args: &Value) -> Result<Value, String> {
    if !args.as_object().is_some_and(|v| v.is_empty()) {
        return Err("Git inspection takes no arguments and uses the assigned worktree".into());
    }
    let project = s.git_project.clone().ok_or("Git inspection unavailable")?;
    let task = s.member_task.clone().ok_or("Member authority required")?;
    app.check_original_context(&s.session)?;
    let permit = app
        .git_review
        .gate
        .clone()
        .try_acquire_owned()
        .map_err(|_| "Git inspection busy; retry shortly")?;
    let scope = s.clone();
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let authority = || {
            let store = app.store.lock().map_err(|_| "State lock failed")?;
            if !app.persistence_available()
                || app
                    .shutdown_requested
                    .load(std::sync::atomic::Ordering::SeqCst)
                || !live(&scope, &store)
                || store.execution_project(&scope.session)? != project
                || !store.trusted_project(&project.root)?
            {
                return Err("Git inspection authority revoked".into());
            }
            let t = store.task(&task)?;
            let a = t
                .attempts
                .iter()
                .find(|a| a.id == scope.attempt)
                .ok_or("Member attempt missing")?;
            crate::session_tasks::validate_authority(&store, &t, a)
        };
        crate::git_review::member_inspection(&project, Arc::new(permit), &authority)
    })
    .await
    .map_err(|_| "Git inspection did not complete")?
}

fn scoped_project(app: &App, scope: &Scope) -> Result<String, String> {
    use std::sync::atomic::Ordering;
    let store = app.store.lock().unwrap();
    if !app.persistence_available()
        || app.shutdown_requested.load(Ordering::Acquire)
        || !live(scope, &store)
    {
        return Err("Attempt authority revoked".to_owned());
    }
    Ok(store.execution_project(&scope.session)?.id)
}

pub(super) async fn preview_call(
    scope: Arc<Scope>,
    app: &App,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    use crate::previews::{Actor, Error, Options};
    let project = scoped_project(app, &scope)?;
    let actor = Actor::AgentTask(scope.member_task.as_ref().unwrap_or(&scope.root).clone());
    let app = app.clone();
    let engine = app.remote_engine.get().cloned();
    let authorize = {
        let project = project.clone();
        move || scoped_project(&app, &scope).is_ok_and(|current| current == project)
    };
    let error = |error: Error| format!("{}: {}", error.code(), error.message());
    match name {
        "deck_preview_list" => {
            if !args.is_null() && !args.as_object().is_some_and(|obj| obj.is_empty()) {
                return Err("Preview list takes no arguments".into());
            }
            let (ready, records) = if let Some(engine) = engine {
                engine
                    .list_previews(Some(&project), authorize)
                    .await
                    .map_err(error)?
            } else {
                (false, vec![])
            };
            Ok(
                json!({"transportReady": ready, "previews": records.into_iter().map(preview_summary).collect::<Vec<_>>()}),
            )
        }
        "deck_preview_expose" => {
            let options: Options =
                serde_json::from_value(args.clone()).map_err(|_| error(Error::Invalid))?;
            let record = engine
                .ok_or_else(|| error(Error::Transport))?
                .expose_preview(Some(project), options, actor, authorize)
                .await
                .map_err(error)?;
            Ok(preview_summary(record))
        }
        "deck_preview_stop" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Stop {
                id: String,
            }
            let Stop { id } =
                serde_json::from_value(args.clone()).map_err(|_| error(Error::Invalid))?;
            engine
                .ok_or_else(|| error(Error::Missing))?
                .stop_preview(id, Some(project), actor, authorize)
                .await
                .map_err(error)?;
            Ok(json!({"ok": true}))
        }
        _ => Err("Unknown preview tool".into()),
    }
}

fn preview_summary(record: crate::previews::Record) -> Value {
    json!({
        "id": record.id, "url": record.url, "status": record.status,
        "label": record.label, "targetPort": record.target_port, "rewriteHost": record.rewrite_host
    })
}
