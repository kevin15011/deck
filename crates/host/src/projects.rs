//! Durable workspace projects. Selection never participates in execution lookup.
use crate::Store;
use deck2_shared::ProjectBinding;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

pub fn id(root: &str) -> String {
    format!("project-{}", &crate::tasks::digest(root.as_bytes())[..24])
}
fn canonical(root: &str) -> Result<&Path, String> {
    let path = Path::new(root);
    let canonical = path
        .canonicalize()
        .map_err(|_| "Recorded project is unavailable")?;
    if canonical != path || !path.is_absolute() || !canonical.is_dir() {
        return Err("Recorded project root was replaced or is not canonical".into());
    }
    Ok(path)
}
pub(crate) fn identity(root: &str) -> Result<String, String> {
    crate::project_identity::of_path(canonical(root)?)
        .map_err(|_| "Project identity unavailable".into())
}
/// Whether the folder on disk is the one recorded in this binding.
pub(crate) fn is_current(p: &ProjectBinding) -> Result<bool, String> {
    Ok(crate::project_identity::matches_path(p.identity.as_deref(), canonical(&p.root)?))
}
pub(crate) const RECONNECT: &str =
    "To continue this conversation, choose Add project and select its original folder again.";
pub(crate) const STALE: &str = "The folder or conversations changed. Select the folder again.";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Decision {
    pub choice: Choice,
    pub challenge: String,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Choice {
    Reconnect,
    AddOnly,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Prompt {
    root: String,
    conversation_count: usize,
    challenge: String,
}

pub fn available(root: &str) -> Result<(), String> {
    identity(root).map(|_| ())
}
pub fn validate(p: &ProjectBinding) -> Result<(), String> {
    if p.id != id(&p.root) || !is_current(p)? {
        return Err("This folder has been replaced. Choose Add project and select it again to use the current folder.".into());
    }
    Ok(())
}
impl Store {
    pub(crate) fn init_projects(&mut self, schema: &str) -> Result<(), String> {
        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY, body TEXT NOT NULL, trusted INTEGER NOT NULL CHECK(trusted IN (0,1))); ").map_err(|_| "Cannot migrate projects")?;
        // Older writers update projects directly. REPLACE also fires the insert
        // trigger even when SQLite has recursive delete triggers disabled.
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS project_reconnections (
            project TEXT NOT NULL, root TEXT NOT NULL, legacy_identity TEXT NOT NULL,
            current_identity TEXT NOT NULL, confirmed_ms INTEGER NOT NULL,
            PRIMARY KEY(project, root, legacy_identity)) WITHOUT ROWID;
            CREATE TRIGGER IF NOT EXISTS reconnect_update AFTER UPDATE OF body,id ON projects
            WHEN OLD.body != NEW.body OR OLD.id != NEW.id BEGIN
                DELETE FROM project_reconnections WHERE project IN (OLD.id, NEW.id);
            END;
            CREATE TRIGGER IF NOT EXISTS reconnect_insert AFTER INSERT ON projects BEGIN
                DELETE FROM project_reconnections WHERE project=NEW.id;
            END;
            CREATE TRIGGER IF NOT EXISTS reconnect_delete AFTER DELETE ON projects BEGIN
                DELETE FROM project_reconnections WHERE project=OLD.id;
            END;",
            )
            .map_err(|_| "Cannot initialize project reconnections")?;
        if !self.project.is_empty() && !["15", "16", "17", "18"].contains(&schema) {
            let p = ProjectBinding {
                id: id(&self.project),
                root: self.project.clone(),
                identity: identity(&self.project).ok(),
            };
            let trust = self.trusted()?;
            self.conn
                .execute(
                    "INSERT INTO projects VALUES(?1,?2,?3)",
                    params![p.id, serde_json::to_string(&p).unwrap(), trust],
                )
                .map_err(|_| "Cannot bind recorded project")?;
            for mut session in self.sessions()? {
                if !session.project.id.is_empty() {
                    return Err("Unexpected legacy project binding".into());
                }
                session.project = p.clone();
                self.conn
                    .execute(
                        "UPDATE sessions SET body=?1 WHERE id=?2",
                        params![serde_json::to_string(&session).unwrap(), session.id],
                    )
                    .map_err(|_| "Cannot migrate session project")?;
            }
            for mut r in self.all()? {
                if let Some(s) = &mut r.configuration {
                    s.project = p.clone();
                }
                self.conn
                    .execute(
                        "UPDATE receipts SET body=?1 WHERE id=?2",
                        params![serde_json::to_string(&r).unwrap(), r.id],
                    )
                    .map_err(|_| "Cannot migrate admission project")?;
            }
            for mut t in self.tasks()? {
                for a in &mut t.attempts {
                    if let Some(s) = &mut a.configuration {
                        s.project = p.clone();
                    }
                }
                self.save_task(&t)?;
            }
            // Other durable snapshots also inherit the recorded origin, never startup selection.
            self.conn.execute("UPDATE session_selections SET body=json_set(body,'$.snapshot.project',json(?1))", [serde_json::to_string(&p).unwrap()]).map_err(|_| "Cannot migrate selections")?;
        }
        Ok(())
    }
    pub fn project_by_id(&self, id: &str) -> Result<ProjectBinding, String> {
        let body: String = self
            .conn
            .query_row("SELECT body FROM projects WHERE id=?1", [id], |r| r.get(0))
            .map_err(|_| "Unknown registered project")?;
        let p: ProjectBinding =
            serde_json::from_str(&body).map_err(|_| "Corrupt project binding")?;
        if p.id != id || p.id != crate::projects::id(&p.root) {
            return Err("Invalid project binding".into());
        }
        Ok(p)
    }
    pub fn projects(&self) -> Result<Vec<ProjectBinding>, String> {
        let mut q = self
            .conn
            .prepare("SELECT id FROM projects ORDER BY rowid")
            .map_err(|_| "Projects unavailable")?;
        q.query_map([], |r| r.get::<_, String>(0))
            .map_err(|_| "Projects unavailable")?
            .map(|r| self.project_by_id(&r.map_err(|_| "Project unavailable")?))
            .collect()
    }
    fn confirmed(&self, p: &ProjectBinding, current: &ProjectBinding) -> Result<bool, String> {
        let (Some(old), Some(live)) = (&p.identity, &current.identity) else {
            return Ok(false);
        };
        if !cfg!(target_os = "macos")
            || p.root != current.root
            || p.id != current.id
            || !crate::project_identity::eligible(old, live)
        {
            return Ok(false);
        }
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_reconnections
            WHERE project=?1 AND root=?2 AND legacy_identity=?3 AND current_identity=?4)",
                params![p.id, p.root, old, live],
                |r| r.get(0),
            )
            .map_err(|_| "Cannot check project reconnection".into())
    }

    fn superseded_device(&self, p: &ProjectBinding) -> Result<bool, String> {
        if !cfg!(target_os = "macos") || !crate::project_identity::legacy(p.identity.as_deref()) {
            return Ok(false);
        }
        // Older stores create the history table only on the first replacement.
        if !self
            .conn
            .table_exists(Some(c"main"), c"previous_project_bindings")
            .map_err(|_| "Cannot inspect previous registrations")?
        {
            return Ok(false);
        }
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM previous_project_bindings WHERE project=?1 AND body=?2)",
            params![p.id, serde_json::to_string(p).unwrap()], |r| r.get(0),
        ).map_err(|_| "Cannot read previous registrations".into())
    }

    pub(crate) fn authorized_binding(&self, p: &ProjectBinding) -> Result<ProjectBinding, String> {
        let current = self.project_by_id(&p.id)?;
        if (current != *p || self.superseded_device(p)?) && !self.confirmed(p, &current)? {
            return Err(RECONNECT.into());
        }
        if current != *p
            || cfg!(target_os = "macos") && crate::project_identity::legacy(p.identity.as_deref())
        {
            validate(&current).map_err(|_| RECONNECT)?;
        }
        Ok(current)
    }

    pub fn session_project(&self, session: &str) -> Result<ProjectBinding, String> {
        let p = self.session_by_id(session)?.project;
        self.authorized_binding(&p)?;
        Ok(p)
    }
    pub(crate) fn live_project(&self, session: &str) -> Result<ProjectBinding, String> {
        let current = self.authorized_binding(&self.session_by_id(session)?.project)?;
        validate(&current)?;
        Ok(current)
    }
    pub fn execution_project(&self, session: &str) -> Result<ProjectBinding, String> {
        let p = self.session_by_id(session)?.project;
        validate(&self.authorized_binding(&p)?)?;
        Ok(p)
    }
    /// Only an explicit project selection may adopt a replacement directory.
    /// History discovery keeps the previous binding until the user selects it.
    pub fn select_project_folder(&mut self, root: &str) -> Result<ProjectBinding, String> {
        self.select_project_folder_with_trust(root, false)
    }

    pub(crate) fn select_project_folder_with_trust(
        &mut self,
        root: &str,
        grant_trust: bool,
    ) -> Result<ProjectBinding, String> {
        self.select_with_decision(root, grant_trust, None)?
            .map_err(|_| RECONNECT.into())
    }

    pub(crate) fn select_with_decision(
        &mut self,
        root: &str,
        grant_trust: bool,
        decision: Option<Decision>,
    ) -> Result<Result<ProjectBinding, Prompt>, String> {
        use crate::project_identity as identity;
        let dir = crate::git_review::directory(canonical(root)?)?;
        let live = identity::of_file(&dir).map_err(|_| "Cannot identify project directory")?;
        if root.len() > 4096 || root.chars().any(char::is_control) {
            return Err("Invalid project path".into());
        }
        let key = id(root);
        let finish = |tx: rusqlite::Transaction<'_>, current: ProjectBinding| {
            if identity::legacy(Some(&live)) && self.superseded_device(&current)? {
                return Err("This folder reuses an older device identity. Deck needs a volume UUID to reconnect it safely.".into());
            }
            let mut navigation = self.navigation()?;
            if let Some(entry) = navigation.projects.get_mut(&current.id) {
                entry.hidden = false;
                self.save_navigation(&navigation)?;
            }
            if identity::of_file(&dir).ok().as_ref() != Some(&live)
                || identity(root).ok().as_ref() != Some(&live)
                || !identity::matches_file(current.identity.as_deref(), &dir)
            {
                return Err(STALE.into());
            }
            tx.commit().map_err(|_| "Cannot save replacement folder")?;
            Ok(Ok(current))
        };
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|_| "Cannot open project registration")?;
        let existing: Option<String> = tx
            .query_row("SELECT body FROM projects WHERE id=?1", [&key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|_| "Cannot read registered project")?;
        let Some(existing) = existing else {
            if decision.is_some() {
                return Err(STALE.into());
            }
            let current = ProjectBinding {
                id: key,
                root: root.into(),
                identity: Some(live.clone()),
            };
            insert_project(&tx, &current, grant_trust, self.configuration()?)?;
            return finish(tx, current);
        };
        let old: ProjectBinding =
            serde_json::from_str(&existing).map_err(|_| "Invalid registered project")?;
        if old.id != key || old.root != root {
            return Err("Invalid registered project".into());
        }
        let unchanged = identity::matches_file(old.identity.as_deref(), &dir)
            && !self.superseded_device(&old)?;
        let mut candidates = Vec::new();
        let mut exact = Vec::new();
        if cfg!(target_os = "macos") && live.starts_with("volume:") {
            for s in self.sessions()? {
                let p = &s.project;
                if p.id != key || p.root != root {
                    continue;
                }
                let Some(legacy) = &p.identity else { continue };
                if !identity::eligible(legacy, &live) {
                    continue;
                }
                if unchanged && p == &old {
                    exact.push((s.id, legacy.clone()));
                    continue;
                }
                if unchanged && self.confirmed(p, &old)? {
                    continue;
                }
                if p == &old || self.superseded_device(p)? {
                    candidates.push((s.id, legacy.clone()));
                }
            }
        }
        // Upgrading an exact device registration also changes the binding for
        // sessions still using that device. Disclose those before upgrading.
        if !candidates.is_empty() {
            candidates.extend(exact);
        }
        candidates.sort();
        let challenge = crate::tasks::digest(
            &serde_json::to_vec(&(
                &old,
                &live,
                &candidates,
                grant_trust,
                self.trusted_project(root)?,
            ))
            .unwrap(),
        );
        let reconnect = match decision {
            Some(d) if candidates.is_empty() || d.challenge != challenge => {
                return Err(STALE.into());
            }
            Some(d) => matches!(d.choice, Choice::Reconnect),
            None if !candidates.is_empty() => {
                return Ok(Err(Prompt {
                    root: root.into(),
                    conversation_count: candidates.len(),
                    challenge,
                }));
            }
            None => false,
        };
        let replace = !unchanged || reconnect && old.identity.as_ref() != Some(&live);
        let current = if replace {
            ProjectBinding {
                id: key,
                root: root.into(),
                identity: Some(live.clone()),
            }
        } else {
            old.clone()
        };
        if (replace || reconnect)
            && self.all()?.iter().any(|r| {
                r.phase.active()
                    && r.configuration
                        .as_ref()
                        .is_some_and(|c| c.project.id == old.id)
            })
        {
            return Err("Work is still running in the previous folder. Stop it or wait for it to finish, then add the folder again.".into());
        }
        if replace {
            let mut config = self.configuration_for(root)?;
            config.cbm = None;
            config.investigator = None;
            config.revision = self.next_configuration_revision()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS previous_project_bindings (
                project TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(project,body));",
            )
            .map_err(|_| "Cannot preserve previous project binding")?;
            tx.execute(
                "INSERT OR IGNORE INTO previous_project_bindings VALUES(?1,?2)",
                params![current.id, serde_json::to_string(&old).unwrap()],
            )
            .map_err(|_| "Cannot preserve previous project binding")?;
            if old.identity.is_none() {
                // Explicit folder selection reconnects imported chats recorded while
                // the path was missing. Sessions from actual replaced folders stay fenced.
                tx.execute(
                    "UPDATE sessions SET body=json_set(body,'$.project',json(?2))
                WHERE json_extract(body,'$.project.id')=?1
                  AND json_type(body,'$.project.identity')='null'
                  AND json_type(body,'$.imported_history')='object'",
                    params![current.id, serde_json::to_string(&current).unwrap()],
                )
                .map_err(|_| "Cannot reconnect imported conversations")?;
            }
            tx.execute(
                "UPDATE projects SET body=?2,trusted=?3 WHERE id=?1",
                params![
                    current.id,
                    serde_json::to_string(&current).unwrap(),
                    grant_trust
                ],
            )
            .map_err(|_| "Cannot register replacement folder")?;
            tx.execute(
                "INSERT INTO configurations VALUES(?1,?2)",
                params![config.revision, serde_json::to_string(&config).unwrap()],
            )
            .map_err(|_| "Cannot register replacement configuration")?;
        } else if grant_trust {
            tx.execute("UPDATE projects SET trusted=1 WHERE id=?1", [&current.id])
                .map_err(|_| "Cannot update trust")?;
        }
        if reconnect {
            for (_, legacy) in candidates {
                tx.execute(
                    "INSERT OR IGNORE INTO project_reconnections VALUES(?1,?2,?3,?4,?5)",
                    params![current.id, root, legacy, live, crate::now()],
                )
                .map_err(|_| "Cannot persist project reconnection")?;
            }
        }
        finish(tx, current)
    }

    pub fn register_project(&mut self, root: &str) -> Result<ProjectBinding, String> {
        if root.len() > 4096 || root.chars().any(char::is_control) {
            return Err("Invalid project path".into());
        }
        let p = ProjectBinding {
            id: id(root),
            root: root.into(),
            identity: Some(identity(root)?),
        };
        if let Ok(old) = self.project_by_id(&p.id) {
            if !is_current(&old)? {
                return Err("Recorded project identity changed".into());
            }
            return Ok(old);
        }
        let configuration = self.configuration()?;
        let tx = self
            .conn
            .transaction()
            .map_err(|_| "Cannot register project")?;
        insert_project(&tx, &p, false, configuration)?;
        tx.commit()
            .map_err(|_| "Cannot commit project registration")?;
        Ok(p)
    }
    pub(crate) fn next_configuration_revision(&self) -> Result<u64, String> {
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(revision),0)+1 FROM configurations",
                [],
                |r| r.get(0),
            )
            .map_err(|_| "Configuration revision unavailable".into())
    }
    pub fn trusted_project(&self, project: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT trusted FROM projects WHERE id=?1",
                [id(project)],
                |r| r.get(0),
            )
            .map_err(|_| "Project trust unavailable".into())
    }
}
pub(crate) fn insert_project(
    db: &Connection,
    project: &ProjectBinding,
    trusted: bool,
    mut configuration: crate::configuration::Configuration,
) -> Result<(),String> {
    configuration.project=project.root.clone();
    configuration.cbm=None;
    configuration.team_enabled=true;
    configuration.investigator=None;
    configuration.revision=db.query_row(
        "SELECT COALESCE(MAX(revision),0)+1 FROM configurations",[],|row|row.get(0),
    ).map_err(|_|"Configuration revision unavailable")?;
    db.execute("INSERT INTO projects VALUES(?1,?2,?3)",
        params![project.id,serde_json::to_string(project).unwrap(),trusted],
    ).map_err(|_|"Cannot register project")?;
    db.execute("INSERT INTO configurations VALUES(?1,?2)",
        params![configuration.revision,serde_json::to_string(&configuration).unwrap()],
    ).map_err(|_|"Cannot register project configuration")?;
    Ok(())
}

pub(crate) fn inspect(conn: &Connection) -> Result<(), String> {
    let read = |id: &str| -> Result<ProjectBinding, String> {
        let b: String = conn
            .query_row("SELECT body FROM projects WHERE id=?1", [id], |r| r.get(0))
            .map_err(|_| "Missing project binding")?;
        serde_json::from_str(&b).map_err(|_| "Corrupt project binding".into())
    };
    let mut q = conn
        .prepare("SELECT body FROM sessions")
        .map_err(|_| "Sessions unavailable")?;
    let mut sessions = std::collections::HashMap::new();
    for b in q
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| "Sessions unavailable")?
    {
        let s: deck2_shared::Session = serde_json::from_str(&b.map_err(|_| "Session unavailable")?)
            .map_err(|_| "Invalid session")?;
        let current = read(&s.project.id)?;
        let recorded = current == s.project || conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM previous_project_bindings WHERE project=?1 AND body=?2)",
            params![s.project.id, serde_json::to_string(&s.project).unwrap()], |r| r.get::<_,bool>(0),
        ).unwrap_or(false);
        if s.project.id != id(&s.project.root) || !recorded {
            return Err("Invalid immutable session project".into());
        }
        sessions.insert(s.id, s.project);
    }
    let mut q = conn
        .prepare("SELECT body FROM receipts")
        .map_err(|_| "Receipts unavailable")?;
    for b in q
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| "Receipts unavailable")?
    {
        let r: deck2_shared::Receipt = serde_json::from_str(&b.map_err(|_| "Receipt unavailable")?)
            .map_err(|_| "Invalid receipt")?;
        if r.configuration
            .as_ref()
            .is_some_and(|c| Some(&c.project) != sessions.get(&r.session))
        {
            return Err("Admission project differs from session".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck2_shared::{API, Mode, ScopedSubmit, SessionCommand};
    fn create(s: &mut Store, p: &ProjectBinding, id: &str) -> deck2_shared::Session {
        s.create_session(&SessionCommand {
            project_id: Some(p.id.clone()),
            members: None,
            approvals: None,
            api: API,
            id: id.into(),
            title: id.into(),
        })
        .unwrap()
    }
    fn command(session: &str, id: &str) -> ScopedSubmit {
        ScopedSubmit {
            attachments: vec![],
            api: API,
            id: id.into(),
            prompt: "Fresh fixture input".into(),
            mode: Mode::ReadOnly,
            session: session.into(),
            queue: true,
            fresh: true,
        }
    }
    // Oracle: project compatibility 01/03. A root is part of durable identity,
    // independent of the next startup argument and of the selected project.
    #[test]
    fn host_without_startup_project_preserves_registered_session_on_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut store = Store::open(&db, "").unwrap();
        assert!(store.projects().unwrap().is_empty());
        assert!(store.sessions().unwrap().is_empty());
        let binding = store.register_project(dir.path().to_str().unwrap()).unwrap();
        let session = create(&mut store, &binding, "first-session");
        drop(store);
        let store = Store::open(&db, "").unwrap();
        assert_eq!(store.projects().unwrap(), vec![binding.clone()]);
        assert_eq!(store.execution_project(&session.id).unwrap(), binding);
    }

    #[test]
    fn project73_bindings_configuration_trust_and_restart() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let a = a.to_str().unwrap();
        let b = b.to_str().unwrap();
        let db = d.path().join("state.db");
        let mut s = Store::open(&db, a).unwrap();
        let pa = s.project_by_id(&id(a)).unwrap();
        let pb = s.register_project(b).unwrap();
        let sa = create(&mut s, &pa, "session-a");
        let sb = create(&mut s, &pb, "session-b");
        s.set_trust(a, true).unwrap();
        assert!(s.trusted_project(a).unwrap());
        assert!(!s.trusted_project(b).unwrap());
        let ca = s.configuration_for(a).unwrap();
        s.register_assignment_for(
            b,
            crate::configuration::Assignment {
                runner: "fixture".into(),
                model: "B".into(),
                executable: "fixture".into(),
                content: "fixture".into(),
            },
        )
        .unwrap();
        assert!(s.configuration_for(a).unwrap().investigator.is_none());
        assert_eq!(
            s.configuration_for(b).unwrap().investigator.unwrap().model,
            "B"
        );
        let mut cb = s.configuration_for(b).unwrap();
        cb.team_enabled = false;
        cb.revision = s.next_configuration_revision().unwrap();
        s.save_configuration(&cb).unwrap();
        assert_eq!(s.configuration_for(a).unwrap(), ca);
        let ra = s.admit(&command(&sa.id, "command-a")).unwrap();
        let rb = s.admit(&command(&sb.id, "command-b")).unwrap();
        assert_eq!(ra.configuration.as_ref().unwrap().project, pa);
        assert_eq!(rb.configuration.as_ref().unwrap().project, pb);
        assert_eq!(rb.configuration.as_ref().unwrap().revision, cb.revision);
        let mut foreign = sb.clone();
        foreign.project = pa.clone();
        assert!(s.save_session(&foreign).is_err());
        let mut foreign = rb.clone();
        foreign.configuration.as_mut().unwrap().project = pa.clone();
        assert!(s.save(&mut foreign).is_err());
        // Identical relative paths cannot acquire authority from the other project.
        std::fs::write(Path::new(a).join("same.txt"), "A").unwrap();
        std::fs::write(Path::new(b).join("same.txt"), "B").unwrap();
        assert!(
            crate::decisions::text_file(a, Path::new(b).join("same.txt").to_str().unwrap())
                .is_err()
        );
        s.set_trust(b, false).unwrap();
        assert!(s.trusted_project(a).unwrap());
        drop(s);
        let s = Store::open(&db, b).unwrap();
        assert_eq!(s.project, a);
        assert_eq!(s.session_project(&sb.id).unwrap(), pb);
        assert_eq!(s.session_project(&sa.id).unwrap(), pa);
        assert_eq!(s.all().unwrap().len(), 2);
        assert!(
            s.all()
                .unwrap()
                .iter()
                .all(|r| r.phase == deck2_shared::Phase::Queued)
        );
    }
    // Oracle: transactional legacy migration must use meta.project, never startup B.
    #[test]
    fn project73_legacy_migration_uses_recorded_origin() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let db = d.path().join("state.db");
        let mut s = Store::open(&db, a.to_str().unwrap()).unwrap();
        let sid = s.session.clone();
        s.admit(&command(&sid, "legacy-command")).unwrap();
        crate::persistence_tests::remove_lead_image_extension_for_legacy_fixture(&s);
        drop(s);
        let c = Connection::open(&db).unwrap();
        c.execute_batch("UPDATE meta SET value='14' WHERE key='schema'; UPDATE sessions SET body=json_remove(body,'$.project'); UPDATE receipts SET body=json_remove(body,'$.configuration.project'); DROP TABLE projects;").unwrap();
        drop(c);
        let s = Store::open(&db, b.to_str().unwrap()).unwrap();
        let p = s.session_project(&sid).unwrap();
        assert_eq!(p.root, a.to_str().unwrap());
        assert_eq!(
            s.all().unwrap()[0].configuration.as_ref().unwrap().project,
            p
        );
        assert!(s.project_by_id(&id(b.to_str().unwrap())).is_err());
        drop(s);
        // Inspect rejects forged project ownership read-only, before schema writes.
        let c = Connection::open(&db).unwrap();
        c.execute(
            "UPDATE sessions SET body=json_set(body,'$.project.root',?1)",
            [b.to_str().unwrap()],
        )
        .unwrap();
        drop(c);
        let before = std::fs::read(&db).unwrap();
        assert!(Store::open(&db, b.to_str().unwrap()).is_err());
        assert_eq!(std::fs::read(&db).unwrap(), before);
    }
    #[test]
    fn explicit_add_after_reclone_keeps_history_and_allows_new_work_after_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let db = temp.path().join("state.db");
        let root = root.to_str().unwrap();
        let mut store = Store::open(&db, root).unwrap();
        let old_session = store.session.clone();
        let old = store.execution_project(&old_session).unwrap();
        let mut receipt = store.admit(&command(&old_session, "previous-command")).unwrap();
        receipt.phase = deck2_shared::Phase::Completed;
        store.save(&mut receipt).unwrap();
        store.set_trust(root, true).unwrap();
        std::fs::rename(root, temp.path().join("moved")).unwrap();
        std::fs::create_dir(root).unwrap();
        assert!(store.register_project(root).is_err());
        let current = store.select_project_folder(root).unwrap();
        assert_ne!(current, old);
        assert!(!store.trusted_project(root).unwrap());
        let new_session = create(&mut store, &current, "new-session");
        assert_eq!(store.select_project_folder(root).unwrap(), current);
        drop(store);
        let store = Store::open(&db, root).unwrap();
        assert_eq!(store.get(&receipt.id).unwrap().unwrap().configuration.unwrap().project, old);
        assert_eq!(store.session_by_id(&old_session).unwrap().project, old);
        assert!(store.execution_project(&old_session).is_err());
        assert_eq!(store.execution_project(&new_session.id).unwrap(), current);
    }

    /// Rewrite every stored copy of a binding, as an earlier boot recorded it.
    #[cfg(target_os = "macos")]
    fn record_identity(store: &Store, from: &ProjectBinding, identity: &str) -> ProjectBinding {
        let old = serde_json::to_string(from).unwrap();
        let recorded = ProjectBinding { identity: Some(identity.into()), ..from.clone() };
        let new = serde_json::to_string(&recorded).unwrap();
        for table in ["projects", "sessions", "receipts"] {
            store.conn.execute(
                &format!("UPDATE {table} SET body=replace(body,?1,?2)"), [&old, &new],
            ).unwrap();
        }
        recorded
    }

    #[cfg(target_os = "macos")]
    fn decide(store: &mut Store, root: &str, choice: Choice) -> ProjectBinding {
        let prompt = store
            .select_with_decision(root, false, None)
            .unwrap()
            .unwrap_err();
        assert_eq!(prompt.conversation_count, 1);
        let decision = Decision {
            challenge: prompt.challenge,
            choice,
        };
        store
            .select_with_decision(root, false, Some(decision))
            .unwrap()
            .unwrap()
    }

    // Protects: a UUID-less registration reusing a superseded device and inode cannot revive history.
    #[cfg(target_os = "macos")]
    #[test]
    fn issue45_superseded_device_cannot_regain_exact_authority() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_str().unwrap();
        let mut store = Store::open_memory(root).unwrap();
        let original = store.execution_project(&store.session).unwrap();
        let meta = temp.path().metadata().unwrap();
        let device = format!("{}:{}", meta.dev(), meta.ino());
        let legacy = record_identity(&store, &original, &device);
        assert_eq!(store.execution_project(&store.session).unwrap(), legacy);
        // Registration moved away, then a UUID-less disk returned the exact fallback.
        store
            .conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS previous_project_bindings (
            project TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(project,body))",
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO previous_project_bindings VALUES(?1,?2)",
                params![legacy.id, serde_json::to_string(&legacy).unwrap()],
            )
            .unwrap();
        let other = format!("{}:{}", meta.dev() + 1, meta.ino());
        store
            .conn
            .execute(
                "UPDATE projects SET body=json_set(body,'$.identity',?1)",
                [other],
            )
            .unwrap();
        assert!(store.execution_project(&store.session).is_err());
        store
            .conn
            .execute(
                "UPDATE projects SET body=json_set(body,'$.identity',?1)",
                [device],
            )
            .unwrap();
        assert!(store.execution_project(&store.session).is_err());
        assert_eq!(decide(&mut store, root, Choice::AddOnly), original);
        assert!(store.execution_project(&store.session).is_err());
        assert_eq!(decide(&mut store, root, Choice::Reconnect), original);
        assert_eq!(store.execution_project(&store.session).unwrap(), legacy);
    }

    // Protects: older writers replacing A with B and back cannot revive A's confirmation.
    #[cfg(target_os = "macos")]
    #[test]
    fn issue45_downgrade_invalidates_reconnections() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_str().unwrap();
        let db = temp.path().join("state.db");
        let mut store = Store::open(&db, root).unwrap();
        let session = store.session.clone();
        let a = store.execution_project(&session).unwrap();
        let inode = temp.path().metadata().unwrap().ino();
        record_identity(&store, &a, &format!("1:{inode}"));
        let b = ProjectBinding {
            identity: Some(format!("volume:{}:{inode}", "bb".repeat(16))),
            ..a.clone()
        };
        for sql in [
            // 2a1cfb06 select_project_folder_with_trust
            "UPDATE projects SET body=?2,trusted=?3 WHERE id=?1",
            "INSERT OR REPLACE INTO projects VALUES(?1,?2,?3)",
            "INSERT INTO projects VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
        ] {
            assert_eq!(decide(&mut store, root, Choice::Reconnect), a);
            store.set_trust(root, true).unwrap();
            store.execution_project(&session).unwrap();
            drop(store);
            let old = Connection::open(&db).unwrap();
            for binding in [&b, &a] {
                old.execute(
                    sql,
                    params![a.id, serde_json::to_string(binding).unwrap(), false],
                )
                .unwrap();
            }
            drop(old);
            store = Store::open(&db, root).unwrap();
            assert!(store.execution_project(&session).is_err(), "{sql}");
        }
    }

    // Protects: schema migration must preserve disconnected history without execution authority.
    #[cfg(target_os = "macos")]
    #[test]
    fn issue45_schema16_opens_before_reconnection() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_str().unwrap();
        let db = temp.path().join("state.db");
        let store = Store::open(&db, root).unwrap();
        let session = store.session.clone();
        let original = store.session_project(&session).unwrap();
        let inode = temp.path().metadata().unwrap().ino();
        let old = record_identity(&store, &original, &format!("1:{inode}"));
        crate::persistence_tests::remove_lead_image_extension_for_legacy_fixture(&store);
        store
            .conn
            .execute_batch("UPDATE meta SET value='16' WHERE key='schema'")
            .unwrap();
        drop(store);
        let store = Store::open(&db, root).unwrap();
        assert_eq!(store.session_by_id(&session).unwrap().project, old);
        assert!(store.execution_project(&session).is_err());
    }

    // Protects: stale sessions and failed writes cannot commit trust or revive old authority.
    #[cfg(target_os = "macos")]
    #[test]
    fn issue45_reconnection_is_atomic_and_invalidated_on_replacement() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("repo");
        std::fs::create_dir(&path).unwrap();
        let inode = path.metadata().unwrap().ino();
        let root = path.to_str().unwrap();
        let mut store = Store::open_memory(root).unwrap();
        let session = store.session.clone();
        let original = store.session_project(&session).unwrap();
        let old = record_identity(&store, &original, &format!("1:{inode}"));
        let prompt = store
            .select_with_decision(root, true, None)
            .unwrap()
            .unwrap_err();
        let decision = || {
            Some(Decision {
                choice: Choice::Reconnect,
                challenge: prompt.challenge.clone(),
            })
        };
        store.conn.execute_batch("CREATE TEMP TRIGGER refuse BEFORE INSERT ON project_reconnections BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        assert!(store.select_with_decision(root, true, decision()).is_err());
        assert_eq!(store.project_by_id(&old.id).unwrap(), old);
        assert!(!store.trusted_project(root).unwrap());
        store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
        store.conn.execute("INSERT INTO sessions SELECT 'another-session',json_set(body,'$.id','another-session') FROM sessions WHERE id=?1", [&session]).unwrap();
        assert_eq!(
            store
                .select_with_decision(root, true, decision())
                .unwrap_err(),
            STALE
        );
        assert!(!store.trusted_project(root).unwrap());
        let updated = store
            .select_with_decision(root, false, None)
            .unwrap()
            .unwrap_err();
        assert_eq!(updated.conversation_count, 2);
        let accept = Decision {
            choice: Choice::Reconnect,
            challenge: updated.challenge,
        };
        store
            .select_with_decision(root, false, Some(accept))
            .unwrap()
            .unwrap();
        assert_eq!(store.execution_project(&session).unwrap(), old);
        let file = std::fs::File::open(root).unwrap();
        assert!(crate::project_identity::matches_file(
            store.live_project(&session).unwrap().identity.as_deref(),
            &file
        ));
        let moved = temp.path().join("original");
        std::fs::rename(root, &moved).unwrap();
        std::fs::create_dir(root).unwrap();
        store.select_project_folder(root).unwrap();
        std::fs::remove_dir(root).unwrap();
        std::fs::rename(moved, root).unwrap();
        assert!(store.execution_project(&session).is_err());
        let again = store
            .select_with_decision(root, false, None)
            .unwrap()
            .unwrap_err();
        let decline = Decision {
            choice: Choice::AddOnly,
            challenge: again.challenge,
        };
        store
            .select_with_decision(root, false, Some(decline))
            .unwrap()
            .unwrap();
        assert!(store.execution_project(&session).is_err());
    }

    // Protects: re-registering the original directory restores only its own legacy session.
    #[cfg(target_os = "macos")]
    #[test]
    fn issue45_volume_registration_keeps_legacy_session() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        let inode = root.metadata().unwrap().ino();
        let root = root.to_str().unwrap();
        let db = temp.path().join("state.db");
        let mut store = Store::open(&db, root).unwrap();
        let session = store.session.clone();
        let volume = store.session_project(&session).unwrap();
        let legacy = record_identity(&store, &volume, &format!("1:{inode}"));
        let original = temp.path().join("original");
        std::fs::rename(root, &original).unwrap();
        std::fs::create_dir(root).unwrap();
        assert_ne!(store.select_project_folder(root).unwrap(), volume);
        assert!(store.execution_project(&session).is_err());
        std::fs::rename(root, temp.path().join("replacement")).unwrap();
        std::fs::rename(original, root).unwrap();
        assert_eq!(decide(&mut store, root, Choice::AddOnly), volume);
        assert!(store.execution_project(&session).is_err());
        let mut saved = store.session_by_id(&session).unwrap();
        assert!(store.save_session(&saved).is_err());
        assert!(store.admit(&command(&session, "blocked-command")).is_err());
        assert_eq!(decide(&mut store, root, Choice::Reconnect), volume);
        assert_eq!(store.live_project(&session).unwrap(), volume);
        assert!(!store.trusted_project(root).unwrap());
        saved.title = "Recovered conversation".into();
        store.save_session(&saved).unwrap();
        saved.project = volume.clone();
        assert!(store.save_session(&saved).is_err());
        let receipt = store.admit(&command(&session, "mixed-command")).unwrap();
        let snapshot = receipt.configuration.unwrap();
        assert_eq!(snapshot.project, legacy);
        store.validate_snapshot(&snapshot).unwrap();
        drop(store);
        let mut store = Store::open(&db, root).unwrap();
        store.pause_queue(false).unwrap();
        assert_eq!(store.claim_next().unwrap().unwrap().id, "mixed-command");
        assert!(store.claim_next().unwrap().is_none());
        assert_eq!(store.execution_project(&session).unwrap(), legacy);
        assert_eq!(store.session_by_id(&session).unwrap().title, saved.title);
        let wrong = ProjectBinding {
            identity: Some(format!("volume:wrong:{inode}")),
            ..volume
        };
        store
            .conn
            .execute(
                "UPDATE projects SET body=?1",
                [serde_json::to_string(&wrong).unwrap()],
            )
            .unwrap();
        assert!(store.execution_project(&session).is_err());
        assert!(
            store
                .save_session(&store.session_by_id(&session).unwrap())
                .is_err()
        );
        assert!(store.validate_snapshot(&snapshot).is_err());
    }

    // Protects: device renumbering and historical registrations require a decision before queue release.
    #[cfg(target_os = "macos")]
    #[test]
    fn issue45_projects_survive_device_renumbering() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let inode = std::fs::metadata(&root).unwrap().ino();
        let root = root.to_str().unwrap();
        let db = temp.path().join("state.db");
        let mut store = Store::open(&db, root).unwrap();
        let session = store.session.clone();
        store.set_trust(root, true).unwrap();
        store.admit(&command(&session, "queued-command")).unwrap();
        let original = store.session_project(&session).unwrap();
        let device = std::fs::metadata(root).unwrap().dev();
        let exact = record_identity(&store, &original, &format!("{device}:{inode}"));
        assert_eq!(store.select_project_folder(root).unwrap(), exact);
        let first = record_identity(&store, &exact, &format!("1:{inode}"));
        assert!(store.execution_project(&session).is_err());
        assert!(store.select_project_folder(root).is_err());
        assert!(store.register_project(root).is_err());
        assert!(store.trusted_project(root).unwrap());

        // Earlier releases recorded a second device number when re-adding it.
        let second = ProjectBinding { identity: Some(format!("2:{inode}")), ..first.clone() };
        store.conn.execute_batch("CREATE TABLE IF NOT EXISTS previous_project_bindings (project TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(project,body))").unwrap();
        store.conn.execute("INSERT INTO previous_project_bindings VALUES(?1,?2)", params![first.id, serde_json::to_string(&first).unwrap()]).unwrap();
        store.conn.execute("UPDATE projects SET body=?1", [serde_json::to_string(&second).unwrap()]).unwrap();
        drop(store);
        let mut store = Store::open(&db, root).unwrap();
        assert!(store.execution_project(&session).is_err());
        store.pause_queue(false).unwrap();
        assert!(store.claim_next().unwrap().is_none());
        assert_eq!(
            store.get("queued-command").unwrap().unwrap().detail,
            RECONNECT
        );
        decide(&mut store, root, Choice::Reconnect);
        assert_eq!(store.execution_project(&session).unwrap(), first);
        assert_eq!(store.claim_next().unwrap().unwrap().id, "queued-command");
        assert!(store.claim_next().unwrap().is_none());

        // The same path with another inode is still a different folder.
        std::fs::rename(root, temp.path().join("moved")).unwrap();
        std::fs::create_dir(root).unwrap();
        assert!(store.execution_project(&session).is_err());
    }

    // A claim error marks persistence as failed and blocks every project, so a
    // message queued before its folder was replaced must not produce one.
    #[test]
    fn issue45_message_queued_before_replacement_does_not_fail_the_queue() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let root = root.to_str().unwrap();
        let mut store = Store::open(&temp.path().join("state.db"), root).unwrap();
        let session = store.session.clone();
        store.admit(&command(&session, "queued-command")).unwrap();
        std::fs::rename(root, temp.path().join("moved")).unwrap();
        std::fs::create_dir(root).unwrap();
        store.select_project_folder(root).unwrap();
        store.pause_queue(false).unwrap();
        assert!(store.claim_next().unwrap().is_none());
        let other = store
            .register_project(temp.path().to_str().unwrap())
            .unwrap();
        let other_session = create(&mut store, &other, "other-session");
        store
            .admit(&command(&other_session.id, "other-command"))
            .unwrap();
        assert_eq!(store.claim_next().unwrap().unwrap().id, "other-command");
        assert_eq!(
            store.get("queued-command").unwrap().unwrap().phase,
            deck2_shared::Phase::Queued
        );
        // Execution still refuses the replacement before any native dispatch.
        assert!(store.execution_project(&session).is_err());
    }

    #[test]
    fn project73_root_disappearance_and_replacement_do_not_rebind() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        std::fs::create_dir(&a).unwrap();
        let db = d.path().join("state.db");
        let mut s = Store::open(&db, a.to_str().unwrap()).unwrap();
        let sid = s.session.clone();
        let binding = s.session_project(&sid).unwrap();
        std::fs::rename(&a, d.path().join("old")).unwrap();
        assert!(s.execution_project(&sid).is_err());
        assert_eq!(s.session_project(&sid).unwrap(), binding);
        std::fs::create_dir(&a).unwrap();
        assert!(s.execution_project(&sid).is_err());
        assert!(s.register_project(a.to_str().unwrap()).is_err());
        std::fs::remove_dir(&a).unwrap();
        std::os::unix::fs::symlink(d.path().join("old"), &a).unwrap();
        assert!(s.execution_project(&sid).is_err());
        drop(s);
        let s = Store::open(&db, a.to_str().unwrap()).unwrap();
        assert_eq!(s.session_project(&sid).unwrap(), binding);
        assert!(s.execution_project(&sid).is_err());
    }
}
