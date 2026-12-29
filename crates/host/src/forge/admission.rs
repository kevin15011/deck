//! Forge supplies preconditions. The ordinary session path owns admission and recovery.
use super::{
    binding::Worktree,
    creation::{Reply, Scope},
    storage::Marker,
    wire,
};
use crate::{Store, projects, server::App, session_decisions, tasks::digest};
use deck2_shared::{API, Mode, Phase, ProjectBinding, Receipt, ScopedSubmit};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf, sync::atomic::Ordering};

#[derive(PartialEq)]
struct Binding {
    parent: ProjectBinding,
    execution: ProjectBinding,
    tree: Worktree,
    common: PathBuf,
    revision: i64,
    policy: i64,
    host: String,
    enabled: bool,
}

impl Store {
    fn bound_session(&self, id: &str) -> Reply<Option<Binding>> {
        if !self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='forge_sessions')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| "STORAGE")?
        {
            return Ok(None);
        }
        let row=self.conn.query_row("SELECT s.parent,s.parent_identity,s.execution,s.work,s.path,s.root_inode,s.common_inode,s.branch,s.base,s.common_path,s.revision,s.policy_revision,
            coalesce(a.host,''),coalesce(a.enabled AND a.allow_create AND a.identity=s.parent_identity AND a.revision=s.policy_revision
            AND a.common_path=s.common_path AND a.common_inode=s.common_inode AND a.profile=s.profile AND a.profile_revision=s.profile_revision,0)
            FROM forge_sessions s LEFT JOIN forge_authorizations a ON a.project=s.parent WHERE s.session=?1",[id],|r|Ok((
            r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
            Worktree{work_id:r.get(3)?,worktree_path:r.get(4)?,root_identity:r.get(5)?,common_identity:r.get(6)?,branch:r.get(7)?,base_oid:r.get(8)?},
            r.get::<_,String>(9)?,r.get(10)?,r.get(11)?,r.get(12)?,r.get::<_,bool>(13)?
        ))).optional().map_err(|_|"STORAGE")?;
        let Some((pid, identity, execution_id, tree, common, revision, policy, host, enabled)) =
            row
        else {
            return Ok(None);
        };
        let parent = self.project_by_id(&pid).map_err(|_| "UNSAFE")?;
        let execution = self.session_by_id(id).map_err(|_| "UNSAFE")?.project;
        if parent.identity.as_ref() != Some(&identity)
            || execution.id != execution_id
            || execution.root != tree.worktree_path
            || self.project_by_id(&execution_id).as_ref() != Ok(&execution)
        {
            return Err("UNSAFE");
        }
        let enabled = enabled && self.trusted_project(&parent.root).map_err(|_| "STORAGE")?;
        Ok(Some(Binding {
            parent,
            execution,
            tree,
            common: common.into(),
            revision,
            policy,
            host,
            enabled,
        }))
    }
}

impl Binding {
    async fn verify(&self, app: &App, initial: bool) -> Reply<()> {
        let state = &app.forge.development.get().ok_or("UNAUTHORIZED")?.state;
        projects::validate(&self.parent).map_err(|_| "UNSAFE")?;
        projects::validate(&self.execution).map_err(|_| "UNSAFE")?;
        self.tree
            .verify(state, self.parent.root.as_ref(), &self.common, initial)
            .await
    }
}

// Use the same receipt read for transport selection and binding verification.
// Only a bound session needs a second lock after the Git checks.
pub(crate) async fn startup_receipt(app: &App, id: &str) -> Result<Receipt, String> {
    let message = "Forge worktree binding changed or unavailable";
    let (r, binding) = {
        let store = crate::latency::locked_checked(&app.store).map_err(|_| "State lock failed")?;
        let r = store.get(id)?.ok_or("Unknown command identity")?;
        let Some(binding) = store.bound_session(&r.session).map_err(|_| message)? else {
            return Ok(r);
        };
        (r, binding)
    };
    binding.verify(app, false).await.map_err(|_| message)?;
    let store = app.store.lock().unwrap();
    let _snapshot = store.conn.unchecked_transaction().map_err(|_| message)?;
    if store
        .bound_session(&r.session)
        .map_err(|_| message)?
        .as_ref()
        != Some(&binding)
        || r.configuration.as_ref().map(|c| &c.project) != Some(&binding.execution)
    {
        return Err(message.into());
    }
    Ok(r)
}

fn qualified(store: &Store, id: &str) -> bool {
    #[cfg(test)]
    return store
        .session_by_id(id)
        .ok()
        .and_then(|s| s.contract)
        .is_some_and(|c| {
            c.members.contains_key("lead")
                && c.members.values().all(|a| a.runner_id == "forge-fake")
        });
    #[cfg(not(test))]
    {
        let _ = (store, id);
        false
    }
}

fn phase(db: &Connection, r: &Receipt) -> Reply<&'static str> {
    // Settlement releases a slot by changing Uncertain to Failed. The event
    // ledger preserves the interruption even after the process is gone.
    if r.phase == Phase::Failed
        && db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_events WHERE session=?1 AND attempt=?2
          AND kind LIKE 'receipt:%' AND json_extract(body,'$.phase')='uncertain')",
                params![r.session, r.attempt],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|_| "STORAGE")?
    {
        return Ok("interrupted");
    }
    Ok(match r.phase {
        Phase::Queued => "queued",
        Phase::Uncertain => "interrupted",
        Phase::Failed => "failed",
        Phase::Completed => "completed",
        Phase::Cancelled => "cancelled",
        _ if r
            .decisions
            .iter()
            .any(|d| d.state == deck2_shared::DecisionState::Pending) =>
        {
            "waiting_approval"
        }
        _ => "running",
    })
}

pub(super) fn operation(db: &Connection, id: &str, result: Value) -> Reply<Value> {
    let unknown = json!({"operation":"session.send","state":"unknown"});
    let Some(command) = result["commandId"].as_str() else {
        return Ok(unknown);
    };
    let body = db
        .query_row("SELECT body FROM receipts WHERE id=?1", [command], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(|_| "STORAGE")?;
    let Some(r) = body.and_then(|s| serde_json::from_str::<Receipt>(&s).ok()) else {
        return Ok(unknown);
    };
    if r.id != command || r.session != id {
        return Ok(unknown);
    }
    let state = match phase(db, &r)? {
        "interrupted" => "interrupted",
        "completed" | "failed" | "cancelled" => "completed",
        _ => "accepted",
    };
    Ok(
        json!({"operation":"session.send","state":state,"sessionId":id,"commandId":command,"result":result}),
    )
}

fn projection(
    app: &App,
    store: &Store,
    b: &Binding,
    id: &str,
    requested: Option<&str>,
    live: Option<&HashSet<String>>,
    authorized: bool,
) -> Reply<Value> {
    let db = &store.conn;
    // Admission order survives clock jumps and updates to older receipts.
    let last_id = |include_queue: bool| {
        db.query_row(
            "SELECT id FROM receipts WHERE json_extract(body,'$.session')=?1
         AND (?2 OR json_extract(body,'$.phase')!='queued') ORDER BY rowid DESC LIMIT 1",
            params![id, include_queue],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|_| "STORAGE")
    };
    let last = last_id(true)?;
    let receipt = |key: &str| {
        store
            .get(key)
            .map_err(|_| "STORAGE")?
            .filter(|r| r.session == id)
            .ok_or("NOT_FOUND")
    };
    let latest = last.as_deref().map(receipt).transpose()?;
    let command = requested
        .map(receipt)
        .transpose()?
        .or_else(|| latest.clone());
    let pending = store.pending_receipts().map_err(|_| "STORAGE")?;
    let mut rows = pending.iter().filter(|r| r.session == id);
    let queued = rows.clone().any(|r| r.phase == Phase::Queued);
    let active = rows.find(|r| r.phase != Phase::Queued);
    let prior = active.or_else(|| latest.as_ref().filter(|r| r.phase != Phase::Queued));
    let prior = if prior.is_none() && queued {
        last_id(false)?.as_deref().map(receipt).transpose()?
    } else {
        prior.cloned()
    };
    let decision = session_decisions::has_unresolved(store, id).map_err(|_| "STORAGE")?
        || prior.as_ref().is_some_and(|r| {
            r.decisions.iter().any(|d| {
                matches!(
                    d.state,
                    deck2_shared::DecisionState::Pending
                        | deck2_shared::DecisionState::Responded
                        | deck2_shared::DecisionState::Dispatching
                        | deck2_shared::DecisionState::Uncertain
                )
            })
        });
    let stopped = active.is_none()
        && live.is_some_and(|l| prior.as_ref().is_none_or(|r| !l.contains(&r.id)))
        && !store
            .member_blocks_root(&Mode::SessionV1, id)
            .map_err(|_| "STORAGE")?;
    let status = if decision {
        "waiting_approval"
    } else if let Some(r) = active.or(latest.as_ref()) {
        phase(db, r)?
    } else {
        "completed"
    };
    let steering = prior.as_ref().is_some_and(|r| {
        r.steering
            .iter()
            .any(|s| s.state != deck2_shared::SteeringState::Rejected)
    });
    let attention = decision
        || steering
        || matches!(status, "interrupted" | "failed" | "cancelled")
        || !authorized;
    let capacity = live.is_some_and(|live| {
        store
            .lead_limit()
            .and_then(|cap| store.root_available(&Mode::SessionV1, id, live, cap))
            .unwrap_or(false)
    });
    let can = authorized
        && qualified(store, id)
        && !attention
        && stopped
        && !queued
        && !store.runner_busy().map_err(|_| "STORAGE")?
        && !app
            .session_must_queue(store, id, capacity)
            .map_err(|_| "STORAGE")?
        && !app.shutdown_requested.load(Ordering::SeqCst);
    let command = command
        .map(|r| -> Reply<Value> {
            let p = phase(db, &r)?;
            let outcome = match p {
                "completed" => "applied",
                "failed" | "cancelled" if r.dispatch_ms.is_none() => "not_applied",
                _ => "unknown",
            };
            Ok(json!({"id":r.id,"attemptId":r.attempt,"phase":p,"outcome":outcome}))
        })
        .transpose()?;
    Ok(
        json!({"sessionId":id,"workId":b.tree.work_id,"contractRevision":b.revision,"lastCommandId":last,"phase":status,"pendingInput":queued,
        "command":command,"activeAttempt":prior.map(|_|json!({"stopped":stopped})),"needsAttention":attention,"canSubmit":can}),
    )
}

impl Scope<'_> {
    fn sent(&self, db: &Connection, key: &str, hash: &str) -> Reply<Option<Value>> {
        let mut entry = self.lookup(db, key, "session.send", Some(hash))?;
        match entry["state"].as_str() {
            Some("absent") => Ok(None),
            Some("accepted" | "completed" | "interrupted") => Ok(Some(entry["result"].take())),
            _ => Err("UNKNOWN_OUTCOME"),
        }
    }

    pub(super) async fn turn(&self, app: &App, op: &str, args: &Value) -> Reply<Value> {
        let send = op == "session.send";
        if !app.persistence_available() {
            return Err("STORAGE");
        }
        let id = args["sessionId"].as_str().unwrap_or_default();
        let key = args["key"].as_str().unwrap_or_default();
        let hash = digest(&serde_json::to_vec(args).map_err(|_| "INVALID")?);
        let initial = args["kind"] == "initial";
        let before = {
            let store = app.store.lock().unwrap();
            if send {
                if !wire::id(&args["key"]) {
                    return Err("INVALID");
                }
                if let Some(value) = self.sent(&store.conn, key, &hash)? {
                    return Ok(value);
                }
                if !wire::object(
                    args,
                    &[
                        "sessionId",
                        "workId",
                        "key",
                        "kind",
                        "instructions",
                        "expectedLastCommandId",
                        "expectedContractRevision",
                    ],
                    &[],
                ) || !wire::id(&args["workId"])
                    || !args["instructions"].as_str().is_some_and(|s| {
                        !s.trim().is_empty()
                            && !s.contains('\0')
                            && s.len() <= crate::MAX_USER_MESSAGE_BYTES
                    })
                    || !args["expectedContractRevision"]
                        .as_i64()
                        .is_some_and(|n| n > 0)
                    || !(initial && args["expectedLastCommandId"].is_null()
                        || args["kind"] == "followup" && wire::id(&args["expectedLastCommandId"]))
                {
                    return Err("INVALID");
                }
            } else if !wire::object(args, &["sessionId"], &["commandId"])
                || args.get("commandId").is_some_and(|v| !wire::id(v))
            {
                return Err("INVALID");
            }
            if !wire::id(&args["sessionId"]) {
                return Err("INVALID");
            }
            let b = store.bound_session(id)?.ok_or("NOT_FOUND")?;
            if b.parent.id != self.project
                || b.parent.root != app.project
                || send && args["workId"] != b.tree.work_id
            {
                return Err("UNAUTHORIZED");
            }
            b
        };
        before.verify(app, send && initial).await?;
        #[allow(unused_mut)]
        let mut active = app.active.lock().unwrap();
        #[cfg(test)]
        let mut start = None;
        #[cfg(test)]
        app.forge.admitting.notify_one();
        let mut store = app.store.lock().unwrap();
        if !app.persistence_available() {
            return Err("STORAGE");
        }
        store
            .conn
            .execute_batch(if send { "BEGIN IMMEDIATE" } else { "BEGIN" })
            .map_err(|_| "STORAGE")?;
        let result = (|| {
            if send && let Some(value) = self.sent(&store.conn, key, &hash)? {
                return Ok(value);
            }
            let b = store.bound_session(id)?.ok_or("NOT_FOUND")?;
            if b != before {
                return Err("STALE");
            }
            let marker = Marker::current(&store.conn)?;
            let authorized = b.enabled
                && b.policy == self.revision
                && b.host == self.host
                && marker.host == self.host
                && !marker.uncertain;
            let live = app.live_roots(&active, &store, id).ok();
            let view = projection(
                app,
                &store,
                &b,
                id,
                args["commandId"].as_str(),
                live.as_ref(),
                authorized,
            )?;
            if !send {
                return Ok(view);
            }
            if !authorized {
                return Err("UNAUTHORIZED");
            }
            if !qualified(&store, id) {
                return Err("APPROVAL_REQUIRED");
            }
            if view["contractRevision"] != args["expectedContractRevision"]
                || view["lastCommandId"] != args["expectedLastCommandId"]
            {
                return Err("STALE");
            }
            if view["canSubmit"] != true {
                return Err("BUSY");
            }
            let input = ScopedSubmit {
                api: API,
                mode: Mode::SessionV1,
                session: id.into(),
                id: uuid::Uuid::new_v4().to_string(),
                prompt: args["instructions"].as_str().unwrap().into(),
                attachments: vec![],
                queue: false,
                fresh: false,
            };
            let r = session_decisions::admit(&mut store, &input, &Default::default())
                .map_err(|e| if e.storage { "STORAGE" } else { "CONFLICT" })?;
            if !app.persistence_available() {
                return Err("STORAGE");
            }
            let turn = json!({"sessionId":id,"commandId":r.id,"phase":"queued","duplicate":false,"acceptedAt":r.accepted_ms});
            store.conn.execute("INSERT INTO forge_operations(project,key,operation,digest,session,receipt) VALUES(?,?,'session.send',?,?,?)",params![self.project,key,hash,id,turn.to_string()]).map_err(|_|"STORAGE")?;
            marker.advance(&store.conn, self.project, key, &hash, true)?;
            #[cfg(test)]
            {
                start = Some(r.id);
            }
            Ok(turn)
        })();
        if result.is_ok() && store.conn.execute_batch("COMMIT").is_ok() {
            drop(store);
            // The only qualified transport in this slice is the test worker.
            #[cfg(test)]
            if let Some(id) = start
                && app.forge.fake.get().is_some()
            {
                let (sender, receiver) = tokio::sync::watch::channel(false);
                active.insert(id.clone(), sender);
                tokio::spawn(crate::native::run(
                    app.clone(),
                    id,
                    app.binary.clone(),
                    receiver,
                ));
            }
            return result;
        }
        if store.conn.execute_batch("ROLLBACK").is_err() {
            app.storage_failed()
        }
        result.and(Err("UNKNOWN_OUTCOME"))
    }
}
