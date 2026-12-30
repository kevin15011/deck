use super::{storage::Marker, wire};
use crate::{Store, forge_profiles, projects, server::App, tasks::digest};
use deck2_shared::{API, ProjectBinding, SessionCommand};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) type Reply<T> = Result<T, &'static str>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Create {
    key: String,
    project_id: String,
    pub work_id: String,
    pub worktree_path: String,
    pub root_identity: String,
    pub common_identity: String,
    pub branch: String,
    pub base_oid: String,
    title: String,
    profile_id: String,
    profile_revision: i64,
}

fn parse(args: &Value) -> Reply<Create> {
    let c: Create = serde_json::from_value(args.clone()).map_err(|_| "INVALID")?;
    if !["key", "projectId", "workId", "profileId"]
        .iter()
        .all(|k| wire::id(&args[*k]))
        || c.profile_revision < 1
        || c.title.trim().is_empty()
        || c.title.len() > 512
        || c.title.chars().any(char::is_control)
        || c.branch.chars().any(char::is_control)
        || !matches!(c.base_oid.len(), 40 | 64)
        || !c
            .base_oid
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || [&c.root_identity, &c.common_identity]
            .into_iter()
            .any(|s| !s.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == *s))
    {
        return Err("INVALID");
    }
    Ok(c)
}

pub(super) struct Scope<'a> {
    pub project: &'a str,
    pub host: String,
    pub revision: i64,
    pub work: bool,
}

impl Store {
    pub(crate) fn forge_contract_revision(&self, session: &str) -> Reply<u64> {
        self.conn
            .query_row(
                "SELECT revision FROM forge_sessions WHERE session=?1",
                [session],
                |row| row.get(0),
            )
            .map_err(|_| "STORAGE")
    }
}

impl Scope<'_> {
    pub fn work_revision(store: &Store, parent: &ProjectBinding, host: &str) -> Reply<i64> {
        let (revision, common, inode) = store
            .conn
            .query_row(
                "SELECT revision,common_path,common_inode FROM forge_authorizations
             WHERE project=?1 AND host=?2 AND identity=?3 AND enabled=1 AND allow_create=1",
                params![parent.id, host, parent.identity],
                |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )
            .map_err(|_| "UNAUTHORIZED")?;
        super::binding::directory(Path::new(&common), &inode)?;
        Ok(revision)
    }

    pub(super) fn lookup(
        &self,
        db: &Connection,
        key: &str,
        operation: &str,
        payload: Option<&str>,
    ) -> Reply<Value> {
        let row = db
            .query_row(
                "SELECT operation,digest,receipt,o.session,removed OR s.id IS NULL
             FROM forge_operations o LEFT JOIN sessions s ON s.id=o.session
             WHERE project=?1 AND key=?2",
                params![self.project, key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, bool>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|_| "STORAGE")?;
        let unknown = json!({"operation":operation,"state":"unknown"});
        if let Some((op, hash, receipt, id, removed)) = row {
            if operation != op || payload.is_some_and(|h| h != hash) {
                return Err("CONFLICT");
            }
            let (Some(receipt), Some(id)) = (receipt, id) else {
                return Ok(unknown);
            };
            if removed {
                return Ok(unknown);
            }
            let result: Value = serde_json::from_str(&receipt).map_err(|_| "STORAGE")?;
            if result["sessionId"] != id {
                return Ok(unknown);
            }
            if operation == "session.send" {
                return super::admission::operation(db, &id, result);
            }
            return Ok(
                json!({"operation":operation,"state":"completed","sessionId":id,"result":result}),
            );
        }
        if !Marker::current(db).is_ok_and(|m| m.host == self.host && !m.uncertain) {
            return Ok(unknown);
        }
        Ok(json!({"operation":operation,"state":"absent"}))
    }

    pub async fn dispatch(&self, app: &App, op: &str, args: &Value) -> Reply<Value> {
        if op == "operation.get" {
            let operation = match args["operation"].as_str() {
                Some("session.send") if !self.work => return Err("UNSUPPORTED"),
                Some(operation @ ("session.send" | "session.create")) => operation,
                _ => return Err("INVALID"),
            };
            if !wire::object(args, &["key", "operation"], &[]) || !wire::id(&args["key"]) {
                return Err("INVALID");
            }
            let store = app.store.lock().unwrap();
            if operation == "session.send" && !app.persistence_available() {
                return Ok(json!({"operation":operation,"state":"unknown"}));
            }
            let tx = store.conn.unchecked_transaction().map_err(|_| "STORAGE")?;
            return self.lookup(&tx, args["key"].as_str().unwrap(), operation, None);
        }
        if self.work && matches!(op, "session.send" | "session.get") {
            return self.turn(app, op, args).await;
        }
        if op != "session.create" {
            return Err("UNSUPPORTED");
        }
        if !self.work {
            return Err(if parse(args).is_err() {
                "UNSUPPORTED"
            } else {
                "UNAUTHORIZED"
            });
        }
        let c = parse(args)?;
        if c.project_id != self.project {
            return Err("UNAUTHORIZED");
        }
        let hash = digest(&serde_json::to_vec(&c).map_err(|_| "INVALID")?);
        let state = &app.forge.development.get().ok_or("UNAUTHORIZED")?.state;
        let (common, profile) = {
            let store = app.store.lock().unwrap();
            if let Some(result) = self.replay(&store.conn, &c, &hash)? {
                return Ok(result);
            }
            let common = self.check(&store, app, &c)?.1;
            let profile = store
                .forge_profile(&c.profile_id, c.profile_revision as u64)
                .map_err(|_| "STORAGE")?
                .ok_or("PROFILE_UNAVAILABLE")?;
            (common, profile)
        };
        // Runner discovery can outlast the ten-second callback. Leave
        // enough time to verify the worktree, or explicitly defer and do
        // slow discovery outside the next reconciliation's RPC deadline.
        match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            forge_profiles::ensure_available(app, &profile),
        )
        .await
        {
            Ok(true) => {}
            Ok(false) => return Err("PROFILE_UNAVAILABLE"),
            Err(_) => {
                app.forge
                    .timer
                    .warm
                    .lock()
                    .unwrap()
                    .insert(self.project.to_owned(), (self.revision, profile));
                return Err("BUSY");
            }
        }
        c.worktree()
            .verify(state, Path::new(&app.project), &common, true)
            .await?;
        self.commit(app, c, hash, state, common, profile)
    }

    // Git runs before taking SQLite's writer lock. Recheck the key, policy and
    // both ends of the worktree link inside the transaction.
    fn commit(
        &self,
        app: &App,
        c: Create,
        hash: String,
        state: &Path,
        common: PathBuf,
        checked: forge_profiles::Profile,
    ) -> Reply<Value> {
        let store = app.store.lock().unwrap();
        let tx = Transaction::new_unchecked(&store.conn, TransactionBehavior::Immediate).map_err(
            |e| {
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) {
                    "BUSY"
                } else {
                    "STORAGE"
                }
            },
        )?;
        if let Some(result) = self.replay(&tx, &c, &hash)? {
            return Ok(result);
        }
        if !app.persistence_available() {
            return Err("STORAGE");
        }
        let (parent, current) = self.check(&store, app, &c)?;
        if current != common {
            return Err("UNSAFE");
        }
        c.worktree().links(state, &common)?;
        let marker = Marker::current(&tx)?;
        if marker.uncertain || marker.host != self.host {
            return Err("UNKNOWN_OUTCOME");
        }
        let profile = store
            .forge_profile(&c.profile_id, c.profile_revision as u64)
            .map_err(|_| "STORAGE")?
            .ok_or("PROFILE_UNAVAILABLE")?;
        if profile.members != checked.members || profile.approvals != checked.approvals {
            return Err("PROFILE_UNAVAILABLE");
        }
        let project = ProjectBinding {
            id: projects::id(&c.worktree_path),
            root: c.worktree_path.clone(),
            identity: Some(projects::identity(&c.worktree_path).map_err(|_| "UNSAFE")?),
        };
        tx.execute_batch(include_str!("sessions.sql"))
            .map_err(|_| "STORAGE")?;
        let bound=tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM forge_sessions WHERE (parent=?1 AND work=?2) OR execution=?3)",
            params![parent.id,c.work_id,project.id],
            |r|r.get::<_,bool>(0),
        ).map_err(|_|"STORAGE")?;
        if bound {
            return Err("CONFLICT");
        }
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [&project.id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| "STORAGE")?
        {
            if store.project_by_id(&project.id).ok().as_ref() != Some(&project) {
                return Err("UNSAFE");
            }
            tx.execute("UPDATE projects SET trusted=1 WHERE id=?1", [&project.id])
                .map_err(|_| "STORAGE")?;
        } else {
            projects::insert_project(
                &tx,
                &project,
                true,
                store
                    .configuration_for(&parent.root)
                    .map_err(|_| "STORAGE")?,
            )
            .map_err(|_| "STORAGE")?;
        }
        // Deck's ordinary title limit is 160 UTF-8 bytes. Keep the full wire title in the digest only.
        let title = c.title.trim();
        let title = title[..title.floor_char_boundary(160)].to_owned();
        let session = store
            .create_session_in_store(&SessionCommand {
                api: API,
                id: uuid::Uuid::new_v4().to_string(),
                project_id: Some(project.id.clone()),
                title,
                members: Some(profile.members),
                approvals: Some(profile.approvals),
            })
            .map_err(|_| "STORAGE")?;
        tx.execute(
            "INSERT INTO forge_sessions(session,parent,parent_identity,work,execution,
                profile,profile_revision,policy_revision,path,root_inode,common_path,
                common_inode,branch,base) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                session.id,
                parent.id,
                parent.identity,
                c.work_id,
                project.id,
                c.profile_id,
                c.profile_revision,
                self.revision,
                project.root,
                c.root_identity,
                common.to_str(),
                c.common_identity,
                c.branch,
                c.base_oid
            ],
        )
        .map_err(|_| "STORAGE")?;
        let receipt = json!({"sessionId":session.id,"executionProjectId":project.id,
            "contractRevision":store.forge_contract_revision(&session.id)?,"created":true});
        tx.execute(
            "INSERT INTO forge_operations(project,key,operation,digest,session,receipt)
             VALUES(?,?,?,?,?,?)",
            params![
                parent.id,
                c.key,
                "session.create",
                hash,
                session.id,
                receipt.to_string()
            ],
        )
        .map_err(|_| "STORAGE")?;
        marker.advance(&tx, self.project, &c.key, &hash, false)?;
        tx.commit().map_err(|_| "UNKNOWN_OUTCOME")?;
        Ok(receipt)
    }

    fn replay(&self, db: &Connection, c: &Create, hash: &str) -> Reply<Option<Value>> {
        let mut entry = self.lookup(db, &c.key, "session.create", Some(hash))?;
        match entry["state"].as_str() {
            Some("completed") => Ok(Some(entry["result"].take())),
            Some("absent") => Ok(None),
            _ => Err("UNKNOWN_OUTCOME"),
        }
    }

    fn check(&self, store: &Store, app: &App, c: &Create) -> Reply<(ProjectBinding, PathBuf)> {
        let parent = store
            .project_by_id(self.project)
            .map_err(|_| "UNAUTHORIZED")?;
        if parent.root != app.project
            || !store.trusted_project(&parent.root).unwrap_or(false)
            || projects::validate(&parent).is_err()
        {
            return Err("UNAUTHORIZED");
        }
        let (common,inode,profile,revision): (String,String,String,i64)=store.conn.query_row(
            "SELECT common_path,common_inode,profile,profile_revision FROM forge_authorizations
             WHERE project=?1 AND host=?2 AND revision=?3 AND identity=?4 AND enabled=1 AND allow_create=1",
            params![self.project,self.host,self.revision,parent.identity],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).optional().map_err(|_|"STORAGE")?.ok_or("UNAUTHORIZED")?;
        if profile != c.profile_id || revision != c.profile_revision {
            return Err("PROFILE_UNAVAILABLE");
        }
        if inode != c.common_identity {
            return Err("UNSAFE");
        }
        if c.worktree_path.len() > 4096 || c.worktree_path.chars().any(char::is_control) {
            return Err("UNSAFE");
        }
        Ok((parent, common.into()))
    }
}
