//! Host-wide snapshots. Only the active name reservation and retirement
//! timestamp change. Pinned reads never consult defaults or discovery.
use crate::{
    Store,
    server::{App, ProjectState, problem},
    session_contract as contract,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    response::Response,
    routing::{get, post},
};
use deck2_shared::MemberAssignment;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

type Members = BTreeMap<String, MemberAssignment>;
const REVISION: u32 = 4;
const MAX_PROFILES: i64 = 128;

#[derive(Serialize)]
pub(crate) struct Profile {
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub members: Members,
    pub approvals: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Save {
    name: String,
    members: Members,
    #[serde(default = "relay")]
    approvals: String,
    expected_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Retire {
    expected_revision: u64,
}

fn relay() -> String {
    "relay".into()
}

fn valid_assignment(a: &MemberAssignment) -> bool {
    let id = &a.model_id;
    let atom = |s: &str| {
        !s.is_empty()
            && !matches!(s, "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-:+".contains(&b))
    };
    if !a.thinking.as_deref().is_none_or(atom) {
        return false;
    }
    match a.runner_id.as_str() {
        "codex" => {
            let raw = crate::codex_protocol::native_model_id(id);
            atom(raw) && !raw.contains([':', '+'])
        }
        "opencode" => id.contains('/') && id.split('/').all(atom),
        crate::claude::RUNNER => crate::claude::valid_model(id),
        crate::agy::RUNNER => crate::agy::valid_id(id, 160) && id.split('/').all(atom),
        _ => false,
    }
}

fn failure() -> Response {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "profile_storage",
        "Cannot access host profiles",
    )
}
fn invalid(message: &str) -> Response {
    problem(StatusCode::BAD_REQUEST, "invalid_profile", message)
}
fn conflict() -> Response {
    problem(
        StatusCode::CONFLICT,
        "profile_conflict",
        "Profile changed or retired. Reload profiles.",
    )
}

impl Store {
    pub(crate) fn init_forge_profiles(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS forge_profiles(
              id TEXT NOT NULL, revision INTEGER NOT NULL, name TEXT NOT NULL,
              members TEXT NOT NULL, created_ms INTEGER NOT NULL, retired_ms INTEGER,
              active_name TEXT UNIQUE, PRIMARY KEY(id,revision)) WITHOUT ROWID;",
            )
            .map_err(|_| "Cannot initialize host profiles")?;
        if Self::schema_revision(&self.conn)? < REVISION {
            self.conn
                .execute(
                    "INSERT INTO meta VALUES('schema_revision',?1)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    [REVISION.to_string()],
                )
                .map_err(|_| "Cannot publish profile revision")?;
        }
        Ok(())
    }

    pub(crate) fn forge_profile(
        &self,
        id: &str,
        revision: u64,
    ) -> rusqlite::Result<Option<Profile>> {
        self.conn
            .query_row(
                "SELECT id,revision,name,members,coalesce(meta.value,'relay')
                 FROM forge_profiles LEFT JOIN meta ON meta.key='forge-approvals:'||id||':'||revision
                 WHERE id=?1 AND revision=?2",
                params![id, revision],
                profile,
            )
            .optional()
    }

    fn current_profiles(&self) -> rusqlite::Result<Vec<Profile>> {
        self.conn.prepare("SELECT id,revision,name,members,coalesce(meta.value,'relay')
                 FROM forge_profiles LEFT JOIN meta ON meta.key='forge-approvals:'||id||':'||revision
                 WHERE active_name IS NOT NULL ORDER BY active_name")?.query_map([],profile)?.collect()
    }

    // A project owns one ordinary host profile. Reuse its snapshot across
    // policy edits and failed config writes without revising unrelated profiles.
    pub(crate) fn project_profile(
        &mut self,
        project: &str,
        members: Members,
        approvals: String,
    ) -> Result<Profile, Response> {
        let key = format!("forge-project-profile:{project}");
        let owned = self
            .conn
            .query_row("SELECT value FROM meta WHERE key=?1", [&key], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(|_| failure())?;
        let current = self
            .current_profiles()
            .map_err(|_| failure())?
            .into_iter()
            .find(|p| Some(&p.id) == owned.as_ref());
        let name = current
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("Forge · {project}"));
        if let Some(p) = current.as_ref()
            && p.approvals == approvals
            && p.members == members
        {
            return Ok(current.unwrap());
        }
        let input = Save {
            name,
            members,
            approvals,
            expected_revision: current.as_ref().map(|p| p.revision),
        };
        let Json(profile) = self.save_profile(current.map(|p| p.id), input, Some(key))?;
        Ok(profile)
    }

    fn save_profile(
        &mut self,
        target: Option<String>,
        input: Save,
        project_key: Option<String>,
    ) -> Result<Json<Profile>, Response> {
        if !matches!(input.approvals.as_str(), "relay" | "yolo") {
            return Err(invalid("Invalid approval mode"));
        }
        let name = input.name.trim();
        if name.is_empty() || name.len() > 160 || name.chars().any(char::is_control) {
            return Err(invalid("Invalid profile name"));
        }
        if target.is_some() != input.expected_revision.is_some() {
            return Err(invalid("Only edits require expectedRevision"));
        }
        let mut members = self.host_team_defaults().map_err(|_| failure())?.members;
        members.extend(input.members);
        let Some(lead) = members.get("lead").cloned() else {
            return Err(invalid("Choose a Lead assignment"));
        };
        if !matches!(
            lead.runner_id.as_str(),
            crate::claude::RUNNER | crate::agy::RUNNER
        ) {
            for role in contract::MEMBERS {
                members
                    .entry((*role).into())
                    .or_insert_with(|| lead.clone());
            }
        }
        if members.len() != contract::MEMBERS.len()
            || !contract::valid_members(&members)
            || !members.values().all(valid_assignment)
        {
            return Err(invalid("Provide valid assignments for all canonical roles"));
        }
        let body = serde_json::to_string(&members).map_err(|_| failure())?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| failure())?;
        let (id, revision) = if let (Some(id), Some(expected)) = (target, input.expected_revision) {
            release(&tx, &id, expected, None)?;
            (id, expected + 1)
        } else {
            let count: i64 = tx
                .query_row(
                    "SELECT count(*) FROM forge_profiles WHERE active_name IS NOT NULL",
                    [],
                    |r| r.get(0),
                )
                .map_err(|_| failure())?;
            if count >= MAX_PROFILES {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "profile_limit",
                    "Retire a profile before adding another",
                ));
            }
            (uuid::Uuid::new_v4().to_string(), 1)
        };
        let key = name.to_lowercase();
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM forge_profiles WHERE active_name=?1)",
                [&key],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| failure())?
        {
            return Err(problem(
                StatusCode::CONFLICT,
                "profile_exists",
                "A profile with this name already exists. Reload profiles.",
            ));
        }
        tx.execute("INSERT INTO forge_profiles(id,revision,name,members,created_ms,active_name) VALUES(?1,?2,?3,?4,?5,?6)",params![id,revision,name,body,crate::now(),key]).map_err(|_|failure())?;
        // Keep legacy profile rows readable without allocating a table in every Deck store.
        tx.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)",
            params![format!("forge-approvals:{id}:{revision}"), input.approvals],
        )
        .map_err(|_| failure())?;
        if let Some(key) = project_key {
            tx.execute(
                "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
                params![key, id],
            )
            .map_err(|_| failure())?;
        }
        tx.commit().map_err(|_| failure())?;
        Ok(Json(Profile {
            id,
            revision,
            name: name.into(),
            members,
            approvals: input.approvals,
        }))
    }
}

fn profile(row: &rusqlite::Row<'_>) -> rusqlite::Result<Profile> {
    let members = serde_json::from_str(&row.get::<_, String>(3)?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Profile {
        id: row.get(0)?,
        revision: row.get(1)?,
        name: row.get(2)?,
        approvals: row.get(4)?,
        members,
    })
}

fn release(
    conn: &rusqlite::Connection,
    id: &str,
    expected: u64,
    retired: Option<u64>,
) -> Result<(), Response> {
    if expected>i64::MAX as u64 || conn.execute("UPDATE forge_profiles SET active_name=NULL,retired_ms=?3 WHERE id=?1 AND revision=?2 AND active_name IS NOT NULL",params![id,expected,retired]).map_err(|_|failure())?!=1 {return Err(conflict())}
    Ok(())
}

// Discovery can launch runner processes. Keep a single bounded, project-scoped
// snapshot and fail closed while a cold or expired inventory refreshes.
#[derive(Default)]
pub(crate) struct Inventory {
    project: String,
    runners: BTreeSet<String>,
    checked: Option<Instant>,
    data: Value,
    refreshing: bool,
}

async fn list(ProjectState(app): ProjectState<App>) -> Result<Json<Vec<Value>>, Response> {
    summaries(&app, true).map(Json)
}

pub(crate) fn summaries(app: &App, include_approvals: bool) -> Result<Vec<Value>, Response> {
    let profiles = app
        .store
        .lock()
        .unwrap()
        .current_profiles()
        .map_err(|_| failure())?;
    if profiles.is_empty() {
        return Ok(vec![]);
    }
    let runners: BTreeSet<_> = profiles
        .iter()
        .flat_map(|p| p.members.values().map(|a| a.runner_id.clone()))
        .collect();
    let mut cache = app.forge_inventory.lock().unwrap();
    let fresh = cache.project == app.project
        && runners.is_subset(&cache.runners)
        && cache
            .checked
            .is_some_and(|t| t.elapsed() < Duration::from_secs(30));
    if !fresh && !cache.refreshing {
        cache.refreshing = true;
        let app = app.clone();
        tokio::spawn(async move {
            // A separate task contains a panic, so `refreshing` is always cleared.
            let (host, wanted) = (app.clone(), runners.clone());
            let data = tokio::spawn(async move {
                let ids = wanted.iter().map(String::as_str).collect::<Vec<_>>();
                contract::model_data_for(&host, &ids)
                    .await
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            *app.forge_inventory.lock().unwrap() = Inventory {
                project: app.project.clone(),
                runners,
                checked: Some(Instant::now()),
                data,
                refreshing: false,
            };
        });
    }
    let summaries = profiles
        .into_iter()
        .map(|p| {
            let available = fresh && contract::validate_inventory(&cache.data, &p.members).is_ok();
            let mut summary = json!({
                "id": p.id, "name": p.name, "revision": p.revision,
                "available": available
            });
            if include_approvals {
                summary["approvals"] = json!(p.approvals);
            }
            summary
        })
        .collect();
    Ok(summaries)
}

async fn exact(
    State(app): State<App>,
    Path((id, revision)): Path<(String, u64)>,
) -> Result<Json<Profile>, Response> {
    app.store
        .lock()
        .unwrap()
        .forge_profile(&id, revision)
        .map_err(|_| failure())?
        .map(Json)
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "profile_missing",
                "Unknown profile revision",
            )
        })
}

fn writable(app: &App) -> Result<(), Response> {
    if let Some(r) = crate::web_identity::effect_denied() {
        return Err(r);
    }
    if !app.persistence_available() {
        return Err(problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Host profiles cannot be saved while persistence is unavailable",
        ));
    }
    Ok(())
}

async fn save(
    State(app): State<App>,
    path: Option<Path<String>>,
    Json(body): Json<Save>,
) -> Result<Json<Profile>, Response> {
    writable(&app)?;
    app.store
        .lock()
        .unwrap()
        .save_profile(path.map(|p| p.0), body, None)
}

async fn retire(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(body): Json<Retire>,
) -> Result<Json<Value>, Response> {
    writable(&app)?;
    release(
        &app.store.lock().unwrap().conn,
        &id,
        body.expected_revision,
        Some(crate::now()),
    )?;
    Ok(Json(json!({"retired":true})))
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/forge/profiles", get(list).post(save))
        .route("/api/forge/profiles/{id}", post(save))
        .route("/api/forge/profiles/{id}/retire", post(retire))
        .route("/api/forge/profiles/{id}/{revision}", get(exact))
        .layer(DefaultBodyLimit::max(16 * 1024))
}

pub(crate) fn available(app: &App, profile: &Profile) -> bool {
    inventory_available(app, &profile.members)
}

// An unattended callback cannot depend on a browser warming discovery.
// Keep the result local: another project's refresh may replace the cache.
pub(crate) async fn ensure_available(app: &App, profile: &Profile) -> bool {
    available(app, profile)
        || (profile.members.values().all(valid_assignment)
            && contract::validate_available(app, &profile.members)
                .await
                .is_ok())
}

pub(crate) async fn warm(app: &App, profile: &Profile) {
    let runners: BTreeSet<_> = profile
        .members
        .values()
        .map(|m| m.runner_id.clone())
        .collect();
    let ids = runners.iter().map(String::as_str).collect::<Vec<_>>();
    if let Ok(data) = contract::model_data_for(app, &ids).await {
        *app.forge_inventory.lock().unwrap() = Inventory {
            project: app.project.clone(),
            runners,
            data,
            checked: Some(Instant::now()),
            refreshing: false,
        };
    }
}

pub(crate) fn inventory_available(app: &App, members: &Members) -> bool {
    let cache = app.forge_inventory.lock().unwrap();
    members.len() == contract::MEMBERS.len()
        && members.values().all(valid_assignment)
        && cache.project == app.project
        && cache
            .checked
            .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
        && contract::validate_inventory(&cache.data, members).is_ok()
}

#[cfg(test)]
pub(crate) fn fixture_inventory(app: &App, data: Value) {
    *app.forge_inventory.lock().unwrap() = Inventory {
        project: app.project.clone(),
        checked: Some(Instant::now()),
        data,
        ..Inventory::default()
    };
}
