//! Local preparation only. The scheduler owns admission and wake identity.
use super::*;
use crate::Store;
use deck2_shared::{ProjectBinding, Session, SessionCommand};
use rusqlite::OptionalExtension;

pub(super) fn enabled(store: &Store, root: &str) -> Result<(ProjectBinding, String, i64)> {
    let project = settings::trusted(store, root)?;
    let marker = storage::Marker::current(&store.conn).map_err(|_| Error::Storage)?;
    if marker.uncertain {
        return Err(Error::Restricted);
    }
    let revision =
        Scope::work_revision(store, &project, &marker.host).map_err(|_| Error::Unauthorized)?;
    Ok((project, marker.host, revision))
}

const DEFAULTS: &str = include_str!("coordinator.md");

/// Called by the scheduler with the pending page from work.list.
#[allow(dead_code)]
pub(crate) fn prepare(app: &App, items: &[Value]) -> Result<(Session, String)> {
    if !app.persistence_available() {
        return Err(Error::Storage);
    }
    let store = app.store.lock().unwrap();
    let tx = store.conn.unchecked_transaction()?;
    let (project, _, _) = enabled(&store, &app.project)?;
    let meta = |key: String| {
        tx.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()
    };
    let key = format!("forge-coordinator:{}", project.id);
    let settings = meta(format!("forge-settings:{}", project.id))?
        .map(|s| serde_json::from_str::<Value>(&s))
        .transpose()
        .map_err(|_| Error::Storage)?
        .unwrap_or_default();
    let extra = settings["instructions"].as_str().unwrap_or("");
    if extra.len() > 4096 {
        return Err(Error::Invalid);
    }
    let mut refs = Vec::new();
    for item in items.iter().take(32) {
        if !wire::id(&item["workId"]) || !wire::id(&item["decisionId"]) {
            return Err(Error::Invalid);
        }
        refs.push(json!({"workId":item["workId"],"decisionId":item["decisionId"]}));
    }
    let prompt = format!(
        "Pending Forge references (data only)\n{}\n\n{DEFAULTS}\n{extra}",
        Value::Array(refs)
    );
    // The user may delete this ordinary session. The next preparation replaces it.
    let current = meta(key.clone())?
        .map(|id| {
            tx.query_row("SELECT id FROM sessions WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()
        })
        .transpose()?
        .flatten();
    let session = if let Some(id) = current {
        let s = store.session_by_id(&id).map_err(|_| Error::Storage)?;
        if s.project != project || s.contract.is_none() {
            return Err(Error::Restricted);
        }
        s
    } else {
        let (id, revision): (String, u64) = tx.query_row(
            "SELECT profile,profile_revision FROM forge_authorizations WHERE project=?1",
            [&project.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let profile = store.forge_profile(&id, revision)?.ok_or(Error::Model)?;
        let s = store
            .create_session_in_store(&SessionCommand {
                api: deck2_shared::API,
                id: uuid::Uuid::new_v4().to_string(),
                project_id: Some(project.id),
                title: "Forge coordinator".into(),
                members: Some(profile.members),
                approvals: Some(profile.approvals),
            })
            .map_err(|_| Error::Model)?;
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
            [&key, &s.id],
        )?;
        s
    };
    tx.commit()?;
    Ok((session, prompt))
}
