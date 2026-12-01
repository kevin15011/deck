use super::{Runtime, Snapshot, TTL, logs};
use crate::{
    remote_access::http::can_manage,
    server::{App, problem},
};
use axum::{
    Json, Router,
    extract::{
        ConnectInfo, DefaultBodyLimit, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::{net::SocketAddr, sync::Arc};

type Peer = Option<axum::Extension<ConnectInfo<SocketAddr>>>;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/storage", get(usage))
        .route("/api/storage/details", get(details))
        .route("/api/storage/refresh", post(refresh))
        .route("/api/storage/clear-old-logs", post(clear))
        .layer(DefaultBodyLimit::max(1024))
}

fn manage(app: &App, headers: &HeaderMap, method: Method, peer: Peer) -> bool {
    let identity = app.web_identity.lock().unwrap().identity.clone();
    can_manage(app, &identity, headers, &method, peer.map(|p| p.0.0))
}

fn forbidden() -> Response {
    problem(
        StatusCode::FORBIDDEN,
        "storage-local-required",
        "Open Deck on this computer to manage storage",
    )
}

fn stale() -> Response {
    problem(
        StatusCode::CONFLICT,
        "storage-stale",
        "Storage measurements changed. Refresh and try again.",
    )
}

async fn usage(State(app): State<App>, headers: HeaderMap, peer: Peer) -> Response {
    let can_view_details = manage(&app, &headers, Method::GET, peer);
    Runtime::refresh(&app, false);
    let (snapshot, refreshing, failed) = {
        let cache = app.storage.state.lock().unwrap();
        (
            cache.snapshot.clone(),
            cache.job.is_some() || cache.clearing,
            cache.failed_at.is_some(),
        )
    };
    let value = if let Some(s) = snapshot {
        let complete = s.status() == "ready";
        let original = s.footprint.databases.get("originalHistory");
        json!({
            "generation": s.generation,
            "measuredAt": s.measured_at,
            "status": if failed { "partial" } else { s.status() },
            "refreshing": refreshing,
            "stale": s.completed.elapsed() >= TTL,
            "complete": complete && !failed,
            "remainingTables": s.content.as_ref().map(|c|c.remaining_tables),
            "skippedLocations": s.footprint.skipped_count,
            "totalAllocatedBytes": s.footprint.allocated.values().sum::<u64>(),
            "categories": s.categories(),
            "importedHistory": {
                "allocatedBytes": original.map_or(0, |d|d.total()),
                "storedContentBytes": original.and_then(|d|d.stored_content_bytes),
                "stateStoredContentBytes": s.content.as_ref().map(|c|c.categories.get("imported").copied().unwrap_or(0)),
            },
            "legacyDeck1": { "allocatedBytes": s.footprint.legacy_bytes },
            "canViewDetails": can_view_details
        })
    } else {
        json!({
            "generation": null, "measuredAt": null,
            "status": if failed { "partial" } else { "measuring" },
            "refreshing": refreshing, "stale": false, "complete": false,
            "remainingTables": null, "skippedLocations": null,
            "totalAllocatedBytes": null, "categories": [], "importedHistory": null, "legacyDeck1": null,
            "canViewDetails": can_view_details
        })
    };
    Json(value).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Generation {
    generation: String,
}

fn current(cache: &super::State, request: Generation) -> Option<Arc<Snapshot>> {
    cache
        .snapshot
        .as_ref()
        .filter(|s| {
            !cache.clearing && s.generation == request.generation && s.completed.elapsed() < TTL
        })
        .cloned()
}

async fn details(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    query: Result<Query<Generation>, QueryRejection>,
) -> Response {
    if !manage(&app, &headers, Method::GET, peer) {
        return forbidden();
    }
    let Ok(Query(request)) = query else {
        return problem(
            StatusCode::BAD_REQUEST,
            "storage-invalid",
            "A storage generation is required",
        );
    };
    let snapshot = current(&app.storage.state.lock().unwrap(), request);
    let Some(s) = snapshot else {
        Runtime::refresh(&app, false);
        return stale();
    };
    Json(json!({
        "generation": s.generation,
        "paths": {
            "state": s.roots.state().map(|p|p.display().to_string()),
            "managed": s.roots.managed.as_deref().map(|p|p.display().to_string()),
            "legacyDeck1": s.footprint.legacy_roots.iter().map(|p|p.display().to_string()).collect::<Vec<_>>(),
            "skipped": s.footprint.skipped.iter().map(|p|p.display().to_string()).collect::<Vec<_>>(),
        },
        "databaseComponents": s.footprint.databases,
        "unassignedStoredContentBytes": s.content.as_ref().map(|c| c.unassigned_bytes),
        "topProjects": s.content.as_ref().map_or(&[][..], |c| c.projects.as_slice()),
        "topSessions": s.content.as_ref().map_or(&[][..], |c| c.sessions.as_slice()),
        "eligibleLogArchives": s.archives,
    }))
    .into_response()
}

async fn refresh(State(app): State<App>, headers: HeaderMap, peer: Peer) -> Response {
    if !manage(&app, &headers, Method::POST, peer) {
        return forbidden();
    }
    let job_id = Runtime::refresh(&app, true);
    let cache = app.storage.state.lock().unwrap();
    (StatusCode::ACCEPTED, Json(json!({
        "jobId": job_id,
        "status": if cache.clearing { "clearing" } else if cache.job.is_some() { "refreshing" } else { "finished" },
        "generation": cache.snapshot.as_ref().map(|s| &s.generation),
    }))).into_response()
}

async fn clear(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    body: Result<Json<Generation>, JsonRejection>,
) -> Response {
    if !manage(&app, &headers, Method::POST, peer) {
        return forbidden();
    }
    let Ok(Json(request)) = body else {
        return problem(
            StatusCode::BAD_REQUEST,
            "storage-invalid",
            "A storage generation is required",
        );
    };
    let snapshot = {
        let mut cache = app.storage.state.lock().unwrap();
        // An in-flight refresh may be about to supersede this archive list.
        if cache.job.is_some() {
            return stale();
        }
        let Some(snapshot) = current(&cache, request) else {
            return stale();
        };
        cache.clearing = true;
        snapshot
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    // Own finalization independently of the request, including if the browser
    // disconnects after deletion starts.
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || {
            snapshot
                .roots
                .state()
                .map(|state| logs::clear(state, &snapshot.archives))
                .unwrap_or_default()
        })
        .await;
        {
            let mut cache = app.storage.state.lock().unwrap();
            cache.snapshot = None;
            cache.clearing = false;
        }
        Runtime::refresh(&app, true);
        let _ = tx.send(result);
    });
    match rx.await {
        Ok(Ok(result)) => Json(result).into_response(),
        _ => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage-cleanup-failed",
            "Unable to finish checking the log archives",
        ),
    }
}
