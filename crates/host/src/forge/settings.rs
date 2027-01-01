//! One bridge reservation spans the full read/compare/write sequence. A grant
//! is inert until a read observes exactly the enabled snapshot we authorized.
use super::*;
use crate::{Store, session_contract, tasks::digest};
use deck2_shared::{MemberAssignment, ProjectBinding};
use rusqlite::{OptionalExtension, params};
use storage::Marker;

#[derive(serde::Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Action {
    Lookup {
        repository: String,
    },
    Enable {
        expected_revision: i64,
        repository: String,
        label: String,
        target: String,
        members: std::collections::BTreeMap<String, MemberAssignment>,
        approvals: String,
        instructions: String,
    },
    Disable {
        expected_revision: i64,
    },
    Reauthorize {
        host: String,
    },
}

pub(crate) async fn read(ProjectState(app): ProjectState<App>) -> Response {
    respond(app, None).await
}
pub(crate) async fn change(
    ProjectState(app): ProjectState<App>,
    Json(action): Json<Action>,
) -> Response {
    respond(app, Some(action)).await
}
async fn respond(app: App, action: Option<Action>) -> Response {
    if let Some(denied) = crate::web_identity::effect_denied() {
        return denied;
    }
    Json(match handle(&app, action).await {
        Ok(data) => json!({"status":"ok","data":data}),
        Err(error) => json!({"status":error}),
    })
    .into_response()
}

fn config(c: &Value) -> bool {
    c.is_object()
        && c.to_string().len() <= 65536
        && [
            "owner",
            "repository",
            "repositoryId",
            "ownerId",
            "label",
            "labelId",
            "target",
            "profileId",
        ]
        .iter()
        .all(|k| wire::id(&c[k]))
        && matches!(c["ownerType"].as_str(), Some("User" | "Organization"))
        && c["profileRevision"].as_i64().is_some_and(|r| r > 0)
        && ![
            "allowedUserIds",
            "reviewers",
            "expectedChecks",
            "allowNoChecks",
            "reviewTimeoutMinutes",
        ]
        .iter()
        .any(|key| c.get(*key).is_some())
}
pub(super) fn valid(op: &str, page: &Value, args: &Value) -> bool {
    let Some(r) = page["revision"].as_i64() else {
        return false;
    };
    // Compare the same integer on both sides of the browser boundary.
    if r > 9_007_199_254_740_991 {
        return false;
    }
    if !matches!(op, "config.get" | "host.rebind") && (r < 1 || args["expectedRevision"] != r - 1) {
        return false;
    }
    match op {
        "config.get" | "host.rebind" => {
            wire::object(page, &["revision", "enabled", "config"], &[])
                && page["enabled"].is_boolean()
                && (op == "config.get"
                    && r == 0
                    && page["enabled"] == false
                    && page["config"].is_null()
                    || r > 0 && config(&page["config"]))
        }
        "config.set" => {
            wire::object(page, &["revision", "config", "warnings"], &[])
                && config(&page["config"])
                && page["warnings"]
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_string))
                && args["config"]
                    .as_object()
                    .is_some_and(|fields| fields.iter().all(|(k, v)| page["config"][k] == *v))
        }
        "enabled.set" => {
            wire::object(page, &["revision", "enabled"], &[]) && page["enabled"] == args["enabled"]
        }
        _ => false,
    }
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

pub(super) fn table(store: &Store, name: &str) -> Result<bool> {
    Ok(store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )?)
}
pub(super) fn trusted(store: &Store, root: &str) -> Result<ProjectBinding> {
    let p = store
        .project_by_id(&projects::id(root))
        .map_err(|_| Error::Restricted)?;
    if p.root != root
        || !store.trusted_project(root).unwrap_or(false)
        || projects::validate(&p).is_err()
        || (table(store, "forge_sessions")?
            && store.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM forge_sessions WHERE execution=?1)",
                [&p.id],
                |r| r.get::<_, bool>(0),
            )?)
    {
        return Err(Error::Restricted);
    }
    Ok(p)
}

struct Project<'a> {
    app: &'a App,
    binding: ProjectBinding,
    host: String,
    policy: i64,
    common: PathBuf,
    inode: String,
    permit: Arc<dyn Send + Sync>,
}
impl Project<'_> {
    fn check(&self, store: &Store) -> Result<()> {
        let marker = Marker::current(&store.conn).map_err(|_| Error::Storage)?;
        if marker.host != self.host
            || marker.uncertain
            || trusted(store, &self.app.project)?.identity != self.binding.identity
        {
            return Err(Error::Restricted);
        }
        binding::directory(&self.common, &self.inode).map_err(|_| Error::NotGit)
    }
    async fn call(&self, op: &str, mut args: Value) -> Result<Value> {
        self.check(&self.app.store.lock().unwrap())?;
        args["projectId"] = json!(self.binding.id);
        let work = op != "config.get";
        if work && args.get("key").is_none() {
            args["key"] = json!(uuid::Uuid::new_v4().to_string());
        }
        let scope = Scope {
            project: &self.binding.id,
            host: self.host.clone(),
            revision: self.policy,
            work,
        };
        rpc(self.app, scope, op, args, self.permit.clone()).await
    }
    fn pending(&self, key: &str) -> Result<bool> {
        Ok(self.app.store.lock().unwrap().conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1 AND value=?2)",
            params![key, self.host],
            |r| r.get(0),
        )?)
    }

    async fn rebind(&self, pending: &str) -> Result<Value> {
        let mut args = json!({"key":digest(format!("{}:{}",pending,self.host).as_bytes())});
        {
            let store = self.app.store.lock().unwrap();
            self.check(&store)?;
            let tx = store.conn.unchecked_transaction()?;
            let previous = tx
                .query_row(
                    "SELECT host FROM forge_authorizations WHERE project=?1 AND host<>?2",
                    params![self.binding.id, self.host],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            if let Some(previous) = previous {
                args["previousHostId"] = json!(previous);
            }
            tx.execute(
                "UPDATE forge_authorizations SET enabled=0,allow_create=0 WHERE project=?1",
                [&self.binding.id],
            )?;
            self.app.forge.timer.cancel(&self.binding.id)?;
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES(?1,?2)",
                params![pending, self.host],
            )?;
            tx.commit()?;
        }
        let reply = self.call("host.rebind", args).await?;
        if reply["enabled"] != false {
            return Err(Error::Stale);
        }
        self.app
            .store
            .lock()
            .unwrap()
            .conn
            .execute("DELETE FROM meta WHERE key=?1", [pending])?;
        Ok(reply)
    }

    fn meta_key(&self) -> String {
        format!("forge-settings:{}", self.binding.id)
    }

    fn stage(&self, saved: &Value, instructions: &str) -> Result<()> {
        let store = self.app.store.lock().unwrap();
        self.check(&store)?;
        let tx = store.conn.unchecked_transaction()?;
        // Disable can revoke during config.set even while we hold the permit.
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1)",
            [format!("forge-off:{}", self.binding.id)],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(Error::Stale);
        }
        let c = &saved["config"];
        let expected = saved["revision"]
            .as_i64()
            .unwrap()
            .checked_add(1)
            .ok_or(Error::Invalid)?;
        tx.execute(
            "INSERT OR REPLACE INTO forge_authorizations(
                project,identity,host,revision,enabled,profile,profile_revision,
                common_path,common_inode,config_digest,allow_create)
             VALUES(?1,?2,?3,?4,0,?5,?6,?7,?8,?9,1)",
            params![
                self.binding.id,
                self.binding.identity,
                self.host,
                self.policy,
                c["profileId"].as_str(),
                c["profileRevision"].as_i64(),
                self.common.to_str(),
                self.inode,
                digest(c.to_string().as_bytes())
            ],
        )?;
        let meta = json!({
            "revision":expected,"instructions":instructions
        });
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
            params![self.meta_key(), meta.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn reconcile(&self, snapshot: &Value) -> Result<Value> {
        let store = self.app.store.lock().unwrap();
        self.check(&store)?;
        let c = &snapshot["config"];
        let meta: Value = store
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key=?1",
                [self.meta_key()],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();
        // Protocol 1 stored handles alongside the immutable authorization digest.
        // Rebind only when reconstructing the exact old settings proves equality.
        if meta.get("people").is_some() || meta.get("ids").is_some() {
            let tx = store.conn.unchecked_transaction()?;
            if c.is_object() && table(&store, "forge_authorizations")? {
                let mut old = c.clone();
                old["allowedUserIds"] = meta["ids"].clone();
                old["reviewers"] = json!([]);
                old["expectedChecks"] = json!([]);
                old["allowNoChecks"] = json!(false);
                old["reviewTimeoutMinutes"] = json!(60);
                tx.execute("UPDATE forge_authorizations SET config_digest=?1 WHERE project=?2 AND config_digest=?3",
                    params![digest(c.to_string().as_bytes()),self.binding.id,digest(old.to_string().as_bytes())])?;
            }
            tx.execute(
                "UPDATE meta SET value=json_remove(value,'$.people','$.ids','$.reviewers','$.expectedChecks','$.allowNoChecks','$.allowedUserIds','$.reviewTimeoutMinutes') WHERE key=?1",
                [self.meta_key()],
            )?;
            tx.commit()?;
        }
        let mut enabled = false;
        if table(&store, "forge_authorizations")? {
            let matches = snapshot["enabled"] == true && meta["revision"] == snapshot["revision"];
            // A replacement or disable invalidates the pending grant. A
            // matching reply lost after enablement can safely finish it.
            let row: Option<(bool, bool, bool, bool)> = store
                .conn
                .query_row(
                    "SELECT enabled,allow_create,
                     ?2 AND host=?3 AND identity=?4 AND common_path=?5
                         AND common_inode=?6 AND config_digest=?7 AND allow_create,
                     allow_create AND ?2
                 FROM forge_authorizations WHERE project=?1",
                    params![
                        self.binding.id,
                        matches,
                        self.host,
                        self.binding.identity,
                        self.common.to_str(),
                        self.inode,
                        digest(c.to_string().as_bytes())
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            if let Some((old, old_create, new, create)) = row {
                // Any UPDATE advances every bound session's revision. Reading
                // unchanged settings must not make a prepared turn stale.
                if (old, old_create) != (new, create) {
                    store.conn.execute(
                        "UPDATE forge_authorizations SET enabled=?2,allow_create=?3
                         WHERE project=?1",
                        params![self.binding.id, new, create],
                    )?;
                }
                enabled = new;
            }
        }
        if enabled {
            self.app.forge.timer.changed.notify_one();
        }
        let profile = match (c["profileId"].as_str(), c["profileRevision"].as_u64()) {
            (Some(id), Some(r)) => store.forge_profile(id, r)?,
            _ => None,
        };
        let repository = if c.is_null() {
            String::new()
        } else {
            format!(
                "{}/{}",
                c["owner"].as_str().unwrap(),
                c["repository"].as_str().unwrap()
            )
        };
        let statuses = self.app.forge.timer.status.lock().unwrap();
        let status = statuses.get(&self.binding.id);
        Ok(json!({
            "revision":snapshot["revision"], "enabled":enabled,
            "leadLimit":store.lead_limit().map_err(|_| Error::Storage)?,
            "attention":status.and_then(|s| s.attention.as_ref()),
            "scan":status.filter(|s| enabled && s.error.is_none()).and_then(|s| s.scan.as_ref())
                .filter(|(policy, _)| *policy == self.policy).map(|(_, scan)| scan),
            "unmatched":snapshot["enabled"]==true&&!enabled, "repository":repository,
            "label":c["label"], "target":c["target"], "ownerType":c["ownerType"],
            "instructions":meta["instructions"],
            "members":profile.as_ref().map(|p| &p.members),
            "approvals":profile.as_ref().map(|p|&p.approvals)
        }))
    }
}

async fn lookup(launch: &Launch, repository: &str) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(15), github::lookup(launch, repository))
        .await
        .map_err(|_| Error::GithubUnavailable)?
}

pub(super) async fn handle(app: &App, action: Option<Action>) -> Result<Value> {
    let launch = app.forge.development.get().ok_or(Error::Unavailable)?;
    if !app.persistence_available() {
        return Err(Error::Storage);
    }
    let root = Path::new(&app.project);
    // A slow label lookup must never reserve the bridge needed to disable.
    let lock = |ms| {
        tokio::time::timeout(
            Duration::from_millis(ms),
            app.forge.settings.clone().lock_owned(),
        )
    };
    let mut permit = match action {
        Some(Action::Lookup { .. } | Action::Disable { .. }) => None,
        _ => Some(Arc::new(lock(1500).await.map_err(|_| Error::Busy)?)),
    };
    let mut revoked = None;
    let (binding, host, policy, rotated) = {
        let store = app.store.lock().unwrap();
        let binding = trusted(&store, &app.project)?;
        let _ = launch.command(root, &binding.id)?;
        if !launch
            .binary
            .metadata()
            .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        {
            return Err(Error::Unavailable);
        }
        let mut marker = Marker::current(&store.conn).map_err(|_| Error::Storage)?;
        let rotated = marker.uncertain;
        if let Some(Action::Reauthorize { host }) = &action {
            if *host != marker.host {
                return Err(Error::Stale);
            }
            if marker.uncertain {
                let tx = store.conn.unchecked_transaction()?;
                if table(&store, "forge_authorizations")? {
                    tx.execute(
                        "UPDATE forge_authorizations SET enabled=0,allow_create=0",
                        [],
                    )?;
                }
                marker.reauthorize(&tx).map_err(|_| Error::Storage)?;
                tx.commit()?;
                marker = Marker::current(&store.conn).map_err(|_| Error::Storage)?;
            }
        }
        if marker.uncertain {
            return Ok(json!({"uncertain":true,"host":marker.host}));
        }
        if let Some(Action::Disable { expected_revision }) = &action {
            let tx = store.conn.unchecked_transaction()?;
            let revision = tx
                .query_row(
                    "SELECT json_extract(value,'$.revision') FROM meta WHERE key=?1",
                    [format!("forge-settings:{}", binding.id)],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?;
            if revision == Some(*expected_revision) {
                tx.execute(
                    "UPDATE forge_authorizations SET enabled=0,allow_create=0 WHERE project=?1",
                    [&binding.id],
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO meta VALUES(?1,?2)",
                    params![format!("forge-off:{}", binding.id), marker.host],
                )?;
                let running = app.forge.timer.cancel(&binding.id)?;
                tx.commit()?;
                app.forge.timer.prompt(&binding.id);
                revoked = Some((
                    running,
                    expected_revision.checked_add(1).ok_or(Error::Invalid)?,
                ));
            } else if revision.is_some() {
                return Err(Error::Stale);
            }
        }
        let policy = if table(&store, "forge_authorizations")? {
            store
                .conn
                .query_row(
                    "SELECT revision FROM forge_authorizations WHERE project=?1",
                    [&binding.id],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
        } else {
            None
        };
        (binding, marker.host, policy.unwrap_or(0), rotated)
    };
    if let Some(Action::Lookup { repository }) = action {
        return lookup(launch, &repository).await;
    }
    if matches!(action, Some(Action::Disable { .. })) {
        if !matches!(revoked, Some((true, _))) {
            permit = lock(250).await.ok().map(Arc::new);
        }
        if permit.is_none() {
            let (_, revision) = revoked.ok_or(Error::Busy)?;
            // The loop will converge enabled.set(false) against the live snapshot.
            return Ok(json!({"disabled":true,"enabled":false,"revision":revision}));
        }
    }
    let permit = permit.ok_or(Error::Invalid)?;
    let common = binding::git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await
    .map_err(|_| Error::NotGit)?;
    let common = Path::new(common.trim_end())
        .canonicalize()
        .map_err(|_| Error::NotGit)?;
    let inode = common
        .metadata()
        .map_err(|_| Error::NotGit)?
        .ino()
        .to_string();
    let mut project = Project {
        app,
        binding,
        host,
        policy: policy.max(1),
        common,
        inode,
        permit,
    };
    let off = format!("forge-off:{}", project.binding.id);
    let reauthorize = matches!(action, Some(Action::Reauthorize { .. }));
    let pending = format!("forge-rebind:{}", project.binding.id);
    let retry = project.pending(&pending)?;
    let snapshot = match project.call("config.get", json!({})).await {
        Err(Error::HostChanged) if !reauthorize && !retry => {
            let store = app.store.lock().unwrap();
            let tx = store.conn.unchecked_transaction()?;
            tx.execute(
                "UPDATE forge_authorizations SET enabled=0,allow_create=0 WHERE project=?1",
                [&project.binding.id],
            )?;
            app.forge.timer.cancel(&project.binding.id)?;
            tx.commit()?;
            return Ok(json!({"uncertain":true,"host":project.host,"changed":true}));
        }
        Err(Error::HostChanged) => project.rebind(&pending).await?,
        Ok(_) if retry => project.rebind(&pending).await?,
        Ok(_) if reauthorize && !rotated => return Err(Error::Stale),
        other => other?,
    };
    if reauthorize {
        return Ok(json!({"reauthorized":true,"revision":snapshot["revision"]}));
    }
    let mut snapshot = snapshot;
    let mut converged = false;
    if project.pending(&off)? {
        let revision = snapshot["revision"].clone();
        if snapshot["enabled"] == true {
            let disabled = project
                .call(
                    "enabled.set",
                    json!({"enabled":false,"expectedRevision":revision}),
                )
                .await?;
            snapshot["enabled"] = json!(false);
            snapshot["revision"] = disabled["revision"].clone();
        }
        app.store
            .lock()
            .unwrap()
            .conn
            .execute("DELETE FROM meta WHERE key=?1", [off])?;
        converged = true;
    }
    let mut data = project.reconcile(&snapshot)?;
    // A settings read that held the permit may already have converged our revocation.
    if (converged && matches!(action, Some(Action::Disable { .. })))
        || revoked.is_some_and(|(_, revision)| {
            snapshot["revision"] == revision && snapshot["enabled"] == false
        })
    {
        return Ok(data);
    }
    let (next_revision, next_enabled) = match action {
        None => {
            if snapshot["config"].is_null()
                && let Ok(url) = binding::git(root, &["remote", "get-url", "origin"]).await
            {
                data["repository"] = json!(github::origin(&url));
            }
            return Ok(data);
        }
        Some(Action::Disable { expected_revision }) => {
            if snapshot["revision"] != expected_revision {
                return Err(Error::Stale);
            }
            let change = project
                .call(
                    "enabled.set",
                    json!({"enabled":false,"expectedRevision":expected_revision}),
                )
                .await?;
            (change["revision"].clone(), false)
        }
        Some(Action::Enable {
            expected_revision,
            repository,
            label,
            target,
            mut members,
            approvals,
            instructions,
        }) => {
            if snapshot["revision"] != expected_revision {
                return Err(Error::Stale);
            }
            if instructions.len() > 4096
                || instructions.contains('\0')
                || !wire::id(&json!(target))
                || !wire::id(&json!(label))
            {
                return Err(Error::Invalid);
            }
            let mut fields = lookup(launch, &repository).await?;
            fields.as_object_mut().unwrap().remove("viewerLogin");
            let id = fields["labels"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["name"] == label && wire::id(&v["id"]))
                .ok_or(Error::Label)?["id"]
                .clone();
            fields.as_object_mut().unwrap().remove("labels");
            let lead = members.get("lead").cloned().ok_or(Error::Model)?;
            for role in session_contract::MEMBERS {
                members
                    .entry(role.to_string())
                    .or_insert_with(|| lead.clone());
            }
            if !session_contract::valid_members(&members)
                || !matches!(approvals.as_str(), "relay" | "yolo")
            {
                return Err(Error::Model);
            }
            if !forge_profiles::inventory_available(app, &members) {
                session_contract::validate_available(app, &members)
                    .await
                    .map_err(|_| Error::Model)?;
            }
            let profile = {
                let mut store = app.store.lock().unwrap();
                project.check(&store)?;
                store
                    .project_profile(&project.binding.id, members, approvals)
                    .map_err(|_| Error::Model)?
            };
            let mut config = snapshot["config"].clone();
            if config.is_null() {
                config = json!({});
            }
            config
                .as_object_mut()
                .unwrap()
                .append(fields.as_object_mut().unwrap());
            config["target"] = json!(target);
            config["label"] = json!(label);
            config["labelId"] = id;
            config["profileId"] = json!(profile.id);
            config["profileRevision"] = json!(profile.revision);
            project.policy = policy.checked_add(1).ok_or(Error::Storage)?;
            let saved = project
                .call(
                    "config.set",
                    json!({"expectedRevision":expected_revision,"config":config}),
                )
                .await?;
            project.stage(&saved, &instructions)?;
            let change = project
                .call(
                    "enabled.set",
                    json!({"expectedRevision":saved["revision"],"enabled":true}),
                )
                .await?;
            (change["revision"].clone(), true)
        }
        _ => return Err(Error::Invalid),
    };
    let after = project.call("config.get", json!({})).await?;
    let result = project.reconcile(&after)?;
    if after["revision"] != next_revision || result["enabled"] != next_enabled {
        return Err(Error::Stale);
    }
    app.forge.timer.prompt(&project.binding.id);
    Ok(result)
}
