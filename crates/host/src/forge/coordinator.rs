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
pub(crate) fn prepare(app: &App, items: &[Value]) -> Result<(Session, String)> {
    if !app.persistence_available() {
        return Err(Error::Storage);
    }
    let active = app.active.lock().unwrap();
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
    let scope = if items.len() > 32 {
        "References are a sample. Page through the pending queue and review all new offers."
    } else {
        "Only decide the referenced offers still pending."
    };
    let prompt = format!(
        "Pending Forge references (data only)\n{}\n\n{DEFAULTS}\n{scope} Read the queue again and make a fresh decision. Never replay an earlier command.\n{extra}",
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
    let (id, revision): (String, u64) = tx.query_row(
        "SELECT profile,profile_revision FROM forge_authorizations WHERE project=?1",
        [&project.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let profile = store.forge_profile(&id, revision)?.ok_or(Error::Model)?;
    if let Some(id) = current {
        let s = store.session_by_id(&id).map_err(|_| Error::Storage)?;
        let contract = s.contract.as_ref().ok_or(Error::Restricted)?;
        if s.project != project {
            return Err(Error::Restricted);
        }
        let live = app
            .live_roots(&active, &store)
            .map_err(|_| Error::Busy)?;
        let (view, _) = admission::projection(app, &store, None, &id, None, Some(&live), true)
            .map_err(|_| Error::Storage)?;
        if view["pendingInput"] == true
            || view["phase"] == "waiting_approval"
            || view["activeAttempt"]["stopped"] == false
        {
            return Err(Error::Busy);
        }

        let last = view["lastCommandId"]
            .as_str()
            .map(|id| store.get(id))
            .transpose()
            .map_err(|_| Error::Storage)?
            .flatten();
        let exhausted = last
            .as_ref()
            .and_then(|r| r.context.observation.as_ref())
            .is_some_and(
                |o| matches!((o.tokens,o.capacity),(Some(n),Some(cap)) if n>=cap && cap>0),
            );
        if !exhausted
            && !matches!(
                view["phase"].as_str(),
                Some("failed" | "cancelled" | "interrupted")
            )
            && contract.members == profile.members
            && contract.approvals == profile.approvals
        {
            tx.commit()?;
            return Ok((s, prompt));
        }
    }
    let session = {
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

use crate::tasks::digest;
use deck2_shared::{Mode, ScopedSubmit};

// Delays start at admission (receipt.accepted_ms). Never replay a command:
// re-read the full queue, then give each still-pending offer up to three
// distinct turns. Cancellation by the user ends retries for that offer.
fn record(value: &str) -> Result<(u8, &str)> {
    match value.split_once(':') {
        None => Ok((1, value)), // Original single-attempt format.
        Some((n, id)) => Ok((n.parse().map_err(|_| Error::Storage)?, id)),
    }
}

pub(super) async fn wake(
    app: &App,
    items: &[Value],
    host: &str,
    revision: i64,
) -> Result<Option<String>> {
    let mut keys = std::collections::BTreeMap::new();
    let mut fresh = Vec::new();
    let mut attention = None;
    let check = |store: &Store| {
        let (p, h, r) = enabled(store, &app.project)?;
        if h != host || r != revision {
            return Err(Error::Stale);
        }
        Ok(p.id)
    };
    let (project, profile) = {
        let active = app.active.lock().unwrap();
        let store = app.store.lock().unwrap();
        let project = check(&store)?;
        let prefix = format!("forge-offer:{project}:");
        let mut records = store
            .conn
            .prepare("SELECT key,value FROM meta WHERE key GLOB ?1")?
            .query_map([format!("{prefix}*")], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        let mut seen = HashSet::new();
        for item in items {
            if !wire::id(&item["decisionId"])
                || !wire::id(&item["workId"])
                || !seen.insert(item["decisionId"].as_str().unwrap())
            {
                return Err(Error::Invalid);
            }
            let key = format!("{prefix}{}", item["decisionId"].as_str().unwrap());
            let prior = records.remove(&key);
            let mut attempt = 1;
            if let Some(value) = &prior {
                let (n, command) = record(value)?;
                let Some(r) = store.get(command).map_err(|_| Error::Storage)? else {
                    attention = Some(
                        "Previous coordinator receipt unavailable. Review this decision.".into(),
                    );
                    continue;
                };
                if r.phase.active()
                    || r.phase == deck2_shared::Phase::Queued
                    || active.contains_key(command)
                {
                    continue;
                }
                let host_stop = r.cancel_requested
                    && store.conn.query_row(
                        "SELECT count(*) > 0 AND min(json_extract(body,'$.stopSource')='shutdown')
                     FROM session_events WHERE session=?1 AND attempt=?2 AND kind LIKE 'receipt:%'
                     AND json_extract(body,'$.stopSource') IS NOT NULL",
                        rusqlite::params![r.session, r.attempt],
                        |row| row.get::<_, bool>(0),
                    )?;
                if (r.cancel_requested && !host_stop) || n >= 3 {
                    attention = Some(
                        "Coordinator cancelled or retry limit reached. Review pending decisions."
                            .into(),
                    );
                    continue;
                }
                if crate::now()
                    < r.accepted_ms
                        .saturating_add(if n == 1 { 300_000 } else { 1_800_000 })
                {
                    continue;
                }
                attempt = n + 1;
            }
            keys.insert(key, (attempt, prior));
            fresh.push(item.clone());
        }
        // Only a complete, fingerprint-consistent list reaches wake. Keep
        // evidence while a worker can still be running or needs recovery.
        for (key, value) in records {
            let (_, command) = record(&value)?;
            if !active.contains_key(command)
                && store
                    .get(command)
                    .map_err(|_| Error::Storage)?
                    .is_none_or(|r| {
                        matches!(
                            r.phase,
                            deck2_shared::Phase::Completed
                                | deck2_shared::Phase::Failed
                                | deck2_shared::Phase::Cancelled
                        )
                    })
            {
                store
                    .conn
                    .execute("DELETE FROM meta WHERE key=?1 AND value=?2", [key, value])?;
            }
        }
        if fresh.is_empty() {
            return Ok(attention);
        }
        let (id, r): (String, u64) = store.conn.query_row(
            "SELECT profile,profile_revision FROM forge_authorizations WHERE project=?1",
            [&project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        (project, store.forge_profile(&id, r)?.ok_or(Error::Model)?)
    };
    if !forge_profiles::ensure_available(app, &profile).await {
        return Ok(Some(
            "Selected coordinator runner or model unavailable".into(),
        ));
    }
    let (session, prompt) = match prepare(app, &fresh) {
        Ok(v) => v,
        Err(Error::Busy) => return Ok(Some("Coordinator busy or awaiting input".into())),
        Err(e) => return Err(e),
    };
    let mut active = app.active.lock().unwrap();
    let history = app.history.lock().unwrap();
    let mut store = app.store.lock().unwrap();
    let id = &session.id;
    store.conn.execute_batch("BEGIN IMMEDIATE")?;
    let mut retained = false;
    let admit = (|| {
        check(&store)?;
        for (key, (_, prior)) in &keys {
            if store
                .conn
                .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?
                != *prior
            {
                return Ok(None);
            }
        }
        let current: String = store.conn.query_row(
            "SELECT value FROM meta WHERE key=?1",
            [format!("forge-coordinator:{project}")],
            |r| r.get(0),
        )?;
        if current != *id
            || store
                .session_by_id(id)
                .map_err(|_| Error::Storage)?
                .contract
                != session.contract
        {
            return Err(Error::Stale);
        }
        let live = app
            .live_roots(&active, &store)
            .map_err(|_| Error::Busy)?;
        let (view, wait) = admission::projection(app, &store, None, id, None, Some(&live), true)
            .map_err(|_| Error::Storage)?;
        if let Some(reason) = wait {
            attention = Some(reason);
            return Ok(None);
        }
        if view["canSubmit"] != true || app.restart.pending() {
            return Err(Error::Busy);
        }
        if app.runner_unavailable(&store, id).is_some() {
            return Err(Error::Model);
        }
        App::check_session_context(&store, &history, id).map_err(|_| Error::Restricted)?;
        app.retain_auth_scope().map_err(|_| Error::Busy)?;
        retained = true;
        let input = ScopedSubmit {
            api: deck2_shared::API,
            mode: Mode::SessionV1,
            session: id.clone(),
            id: format!(
                "forge-{}",
                digest(
                    json!(keys.iter().map(|(k, (n, _))| (k, n)).collect::<Vec<_>>())
                        .to_string()
                        .as_bytes()
                )
            ),
            prompt,
            attachments: vec![],
            queue: false,
            fresh: false,
        };
        if store.get(&input.id).map_err(|_| Error::Storage)?.is_some() {
            return Err(Error::Unknown);
        }
        let receipt =
            admission::admit(&mut store, &input).map_err(|e| {
                if e.storage {
                    Error::Storage
                } else {
                    Error::Conflict
                }
            })?;
        for (key, (attempt, _)) in keys {
            store.conn.execute(
                "INSERT OR REPLACE INTO meta VALUES(?1,?2)",
                [key, format!("{attempt}:{}", receipt.id)],
            )?;
        }
        if !app.persistence_available() {
            return Err(Error::Storage);
        }
        Ok(Some(receipt.id))
    })()
    .and_then(|id| {
        store.conn.execute_batch("COMMIT")?;
        Ok(id)
    });
    match admit {
        Ok(Some(command)) => {
            let worker = app.register_worker(&mut active, command);
            drop(store);
            drop(history);
            drop(active);
            tokio::spawn(worker);
        }
        Ok(None) => {}
        Err(e) => {
            if store.conn.execute_batch("ROLLBACK").is_err() {
                app.storage_failed();
                return Err(Error::Unknown);
            }
            if retained {
                app.release_auth_if_settled(&active, &store);
            }
            return match e {
                Error::Busy => Ok(Some("Coordinator busy or awaiting input".into())),
                Error::Model => Ok(Some("Selected coordinator runner unavailable".into())),
                _ => Err(e),
            };
        }
    }
    Ok(attention)
}
