use super::{App, ProjectState, problem};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use deck2_shared::API;
use serde_json::json;
use std::sync::atomic::Ordering;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Trust {
    api: u32,
    project: String,
    trusted: bool,
    binding: Option<deck2_shared::ProjectBinding>,
}
async fn trust(State(app): State<App>, Json(body): Json<Trust>) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if body.api != API || app.broken.load(Ordering::SeqCst) {
        return problem(
            StatusCode::CONFLICT,
            "trust_rejected",
            "Incompatible API or unavailable store",
        );
    }
    let mut store = app.store.lock().unwrap();
    if body.trusted || body.binding.is_some() {
        let result = store.project_by_id(&crate::projects::id(&body.project)).and_then(|p| {
            if body.binding.as_ref().is_some_and(|expected| *expected != p) {
                return Err("The project folder changed. Reopen Project settings and try again.".into());
            }
            if body.trusted {
                crate::projects::validate(&p)?;
            }
            Ok(())
        });
        if let Err(e) = result {
            return problem(StatusCode::CONFLICT, "project", e);
        }
    }
    match store.set_trust(&body.project, body.trusted) {
        Ok(()) => {
            if !body.trusted {
                crate::cbm_automatic::stop(&app, &body.project);
            }
            Json(json!({"trusted":body.trusted})).into_response()
        }
        Err(e) => problem(StatusCode::CONFLICT, "trust_rejected", e),
    }
}

pub(super) async fn configuration(ProjectState(app): ProjectState<App>) -> Response {
    let s = app.store.lock().unwrap();
    let result = (|| -> Result<serde_json::Value, String> {
        let c = s.configuration_for(&app.project)?;
        let definitions = c
            .definitions
            .iter()
            .map(|id| {
                let mut d =
                    serde_json::to_value(s.definition(id)?).map_err(|_| "Cannot encode content")?;
                d.as_object_mut().unwrap().remove("body");
                Ok(d)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let prepared = app.team.lock().unwrap();
        let team = prepared.as_ref().filter(|r| r.matches_project(&app.project));
        Ok(
            json!({"api":API,"selected":c,"definitions":definitions,"observed":team.map(|r|json!({"assignment":crate::configuration::assignment_from_runner(r),"preparation_ms":r.preparation_ms,"tool_connection_ms":r.tool_connection_ms,"provenance":r.provenance})),"unavailable":if team.is_none(){Some(app.team_unavailable.lock().unwrap().clone())}else{None},"limitations":["External skill discovery is disabled; managed policies are not standalone loaded skills.","Hidden provider/native prompts and model compliance are not observable.","The full role/skill catalog, arbitrary helper platforms and arbitrary runner/model selection remain unavailable."]}),
        )
    })();
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "configuration_unavailable",
            e,
        ),
    }
}

async fn plan_configuration(
    ProjectState(app): ProjectState<App>,
    Json(r): Json<crate::configuration::PlanRequest>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Management blocked by unavailable persistence",
        );
    }
    let mut s = app.store.lock().unwrap();
    match s.plan_configuration_for(&app.project,&r, &app.qualification()) {
        Ok(p) => Json(p).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "plan_rejected", e),
    }
}
async fn apply_configuration(
    ProjectState(app): ProjectState<App>,
    Path(id): Path<String>,
    Json(r): Json<crate::configuration::ApplyRequest>,
) -> Response {
    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Management blocked by unavailable persistence",
        );
    }
    let helper = app
        .store
        .lock()
        .unwrap()
        .helper_plan(&id)
        .is_ok_and(|p| p.helper.is_some());
    if helper {
        let root = match app.artifact_root() {
            Ok(p) => p,
            Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "helper_store", e),
        };
        let a =
            match tokio::task::spawn_blocking(move || crate::managed_tools::Artifacts::open(&root))
                .await
            {
                Ok(Ok(a)) => a,
                Ok(Err(e)) => return problem(StatusCode::CONFLICT, "helper_store", e),
                Err(_) => {
                    return problem(
                        StatusCode::CONFLICT,
                        "helper_store",
                        "Artifact inspection interrupted",
                    );
                }
            };
    if let Some(r) = crate::web_identity::effect_denied() { return r; }
        let result = app
            .store
            .lock()
            .unwrap()
            .accept_helper(&id, &r, &a.identity);
        return match result {
            Ok(o) => {
                if !crate::managed_tools::terminal(&o.phase) {
                    tokio::spawn(crate::managed_tools::run_operation(
                        app.clone(),
                        o.id.clone(),
                    ));
                }
                Json(o).into_response()
            }
            Err(e) => {
                let s = app.store.lock().unwrap();
                if s.operation_not_recorded(&r.operation_id) {
                    (StatusCode::CONFLICT,Json(json!({"api":API,"code":"management_not_applied","plan":id,"operation_id":r.operation_id,"message":e}))).into_response()
                } else {
                    problem(StatusCode::CONFLICT, "management_rejected", e)
                }
            }
        };
    }
    if let Some(r) = crate::web_identity::effect_denied() { return r; }
    let mut s = app.store.lock().unwrap();
    match s.apply_configuration(&id, &r, &app.qualification()) {
        Ok(o) => Json(o).into_response(),
        Err(e) if s.operation_not_recorded(&r.operation_id) => (StatusCode::CONFLICT,Json(json!({"api":API,"code":"management_not_applied","plan":id,"operation_id":r.operation_id,"message":e}))).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "management_rejected", e),
    }
}
async fn discard_configuration(ProjectState(app): ProjectState<App>, Path(id): Path<String>, Json(r): Json<crate::configuration::ApplyRequest>) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }
    if !app.persistence_available() { return problem(StatusCode::SERVICE_UNAVAILABLE,"storage","Cannot safely discard while storage is unavailable"); }
    let result = app.store.lock().unwrap().discard_configuration(&app.project,&id,&r);
    match result {
        Ok(o) => {
            if !crate::managed_tools::terminal(&o.phase) { tokio::spawn(crate::managed_tools::run_operation(app.clone(),o.id.clone())); }
            if o.phase == "cancelled" && !o.published {
                return (StatusCode::CONFLICT,Json(json!({"api":API,"code":"management_not_applied","plan":id,"operation_id":r.operation_id,"message":"Change discarded before activation"}))).into_response();
            }
            Json(o).into_response()
        },
        Err(e) => {
            let s = app.store.lock().unwrap();
            // A different immutable decision for this plan fences this absent
            // identity too. Storage errors or an uncertain identity prove nothing.
            let not_applied = s.operation_not_recorded(&r.operation_id)
                && s.helper_plan(&id).is_ok_and(|p| p.before.project == app.project && s.host_id().is_ok_and(|host| p.before.host_id == host))
                && s.conn.query_row("SELECT EXISTS(SELECT 1 FROM management_operations WHERE plan=?1)",[&id],|row|row.get::<_,bool>(0)).is_ok_and(|exists|exists);
            if not_applied {
                (StatusCode::CONFLICT,Json(json!({"api":API,"code":"management_not_applied","plan":id,"operation_id":r.operation_id,"message":"This change was not admitted; the review already has a decision"}))).into_response()
            } else { problem(StatusCode::CONFLICT,"management_rejected",e) }
        }
    }
}
async fn operation(ProjectState(app): ProjectState<App>, Path(id): Path<String>) -> Response {
    match app.store.lock().unwrap().operation(&id) {
        Ok(o) => Json(o).into_response(),
        Err(e) => problem(StatusCode::NOT_FOUND, "operation_unavailable", e),
    }
}

async fn helper_catalog(ProjectState(app): ProjectState<App>) -> Response {
    let root = match app.artifact_root() {
        Ok(p) => p,
        Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "helper_store", e),
    };
    let status=tokio::task::spawn_blocking(move||{
        if std::fs::symlink_metadata(&root).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound){
            let releases=["0.50.0","1.2.0"].into_iter().map(|v|crate::managed_tools::release(v).map(|r|json!({"installed":false,"issue":null,"release":r}))).collect::<Result<Vec<_>,String>>()?;
            return Ok(json!({"api":API,"store":"not initialized; review installation to create the private owned store","catalog":crate::managed_tools::catalog_digest(),"releases":releases}));
        }
        let a=crate::managed_tools::Artifacts::open(&root)?;
        let releases=["0.50.0","1.2.0"].into_iter().map(|v|{
            let r=crate::managed_tools::release(v)?;
            {let (installed,issue)=a.status(&r.selection);Ok(json!({"installed":installed,"issue":issue,"release":r}))}
        }).collect::<Result<Vec<_>,String>>()?;
        Ok::<_,String>(json!({"api":API,"store":a.identity,"catalog":crate::managed_tools::catalog_digest(),"releases":releases}))
    }).await;
    match status {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => problem(StatusCode::SERVICE_UNAVAILABLE, "helper_store", e),
        Err(_) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "helper_store",
            "Artifact inspection interrupted",
        ),
    }
}
async fn helper_plan(
    ProjectState(app): ProjectState<App>,
    Json(r): Json<crate::managed_tools::ReviewRequest>,
) -> Response {
    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Management persistence unavailable",
        );
    }
    let root = match app.artifact_root() {
        Ok(p) => p,
        Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "helper_store", e),
    };
    let a = match tokio::task::spawn_blocking(move || crate::managed_tools::Artifacts::open(&root))
        .await
    {
        Ok(Ok(a)) => a,
        Ok(Err(e)) => return problem(StatusCode::CONFLICT, "helper_store", e),
        Err(_) => {
            return problem(
                StatusCode::CONFLICT,
                "helper_store",
                "Artifact inspection interrupted",
            );
        }
    };
    if let Some(r) = crate::web_identity::effect_denied() { return r; }
    match app.store.lock().unwrap().plan_helper_for(&app.project,&r, &a.identity) {
        Ok(p) => Json(p).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "plan_rejected", e),
    }
}
async fn helper_cancel(ProjectState(app): ProjectState<App>, Path(id): Path<String>) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    let result = app.store.lock().unwrap().cancel_helper(&id);
    match result {
        Ok(o) => {
            if !crate::managed_tools::terminal(&o.phase) {
                tokio::spawn(crate::managed_tools::run_operation(
                    app.clone(),
                    o.id.clone(),
                ));
            }
            Json(o).into_response()
        }
        Err(e) => problem(StatusCode::CONFLICT, "operation_rejected", e),
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .merge(crate::runner_management::routes())
        .merge(crate::forge_profiles::routes())
        .route("/api/forge/settings", get(crate::forge::settings::read).post(crate::forge::settings::change))
        .route("/api/forge/status", get(crate::forge::status))
        .merge(crate::standalone_skills::routes())
        .merge(crate::dictation::setup::routes())
        .route("/api/dictation", get(crate::dictation::summary))
        .route(
            "/api/dictation/settings",
            axum::routing::put(crate::dictation::settings).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/dictation/transcriptions",
            post(crate::dictation::transcribe).layer(DefaultBodyLimit::max(10 * 1024 * 1024)),
        )
        .route("/api/dictation/refresh", post(crate::dictation::refresh))
        .route("/api/dictation/test", post(crate::dictation::test))
        .route("/api/dictation/legacy/preview", post(crate::dictation::legacy::preview))
        .route(
            "/api/dictation/legacy/cleanup",
            post(crate::dictation::legacy::cleanup).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/quota", get(crate::quota::read))
        .route("/api/quota/{runner}/refresh", post(crate::quota::refresh))
        .route(
            "/api/runners/auto-compact",
            get(crate::runner_compaction::inspect),
        )
        .route(
            "/api/runners/auto-compact/{runner}",
            post(crate::runner_compaction::change),
        )
        .route("/api/lead/limit", get(lead_limit).post(change_lead_limit))
        .route("/api/lead/personality", get(crate::lead_personality::inspect).post(crate::lead_personality::change))
        .route("/api/tools", get(crate::external_tools::inspect))
        .route("/api/tools/{tool}", post(crate::external_tools::change))
        .route(
            "/api/tools/rtk/runners/{runner}",
            post(crate::external_tools::runners::change),
        )
        .route(
            "/api/tools/context-mode",
            get(crate::external_tools::context_mode::inspect),
        )
        .route(
            "/api/tools/context-mode/runners/{runner}",
            get(crate::external_tools::context_mode::inspect_selected)
                .post(crate::external_tools::context_mode::change),
        )
        .route("/api/configuration", get(configuration))
        .route("/api/helpers", get(helper_catalog))
        .route("/api/helpers/plans", post(helper_plan))
        .route("/api/helpers/operations/{id}/cancel", post(helper_cancel))
        .route("/api/cbm", get(crate::cbm_management::inspect))
        .route(
            "/api/cbm/automatic",
            get(crate::cbm_automatic::inspect).post(crate::cbm_automatic::ensure),
        )
        .route("/api/cbm/plans", post(crate::cbm_management::plan))
        .route(
            "/api/cbm/plans/{id}/apply",
            post(crate::cbm_management::apply),
        )
        .route(
            "/api/cbm/operations/{id}",
            get(crate::cbm_management::operation),
        )
        .route("/api/configuration/plans", post(plan_configuration))
        .route(
            "/api/configuration/plans/{id}/discard",
            post(discard_configuration),
        )
        .route(
            "/api/configuration/plans/{id}/apply",
            post(apply_configuration),
        )
        .route("/api/operations/{id}", get(operation))
        .route("/api/project/trust", post(trust))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LeadLimit {
    api: u32,
    lead: usize,
}

async fn lead_limit(State(app): State<App>) -> Response {
    match app.store.lock().unwrap().lead_limit() {
        Ok(lead) => Json(json!({"api":API,"lead":lead})).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "lead_limit", e),
    }
}

async fn change_lead_limit(State(app): State<App>, Json(r): Json<LeadLimit>) -> Response {
    if let Some(response) = crate::web_identity::effect_denied() {
        return response;
    }
    if r.api != API {
        return problem(StatusCode::BAD_REQUEST, "api", "Unsupported API");
    }
    if !app.persistence_available() {
        return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", "Main session limit is unavailable");
    }
    let result = app.store.lock().unwrap().set_lead_limit(r.lead);
    match result {
        Ok(increased) => {
            if increased {
                app.pump_queue();
            }
            Json(json!({"api":API,"lead":r.lead})).into_response()
        }
        Err(e) => problem(StatusCode::CONFLICT, "lead_limit", e),
    }
}
