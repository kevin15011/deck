//! Persist confirmed work before touching any source. A restart can finish only
//! the exact reclamation set that passed both destination and runner verification.
use crate::platform::fs as platform;
use super::{
    fs::{self as safe, Stamp},
    import::{import_selected, verify_selected},
    journal::{self, sql},
    preview::{self, Deletion, Environment, Kind, Preview, Retained},
    runners,
};
use crate::Store;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    pub expected_revision: String,
    #[serde(default)]
    pub confirm_delete: bool,
    #[serde(default)]
    pub override_defaults: bool,
    #[serde(default)]
    pub skip_runner_edit_ids: BTreeSet<String>,
    #[serde(default)]
    pub skip_unreadable_sessions: bool,
    #[serde(default)]
    pub abandon_cleanup: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    pub imported: BTreeMap<String, usize>,
    pub runner_edits_applied: Vec<runners::Edit>,
    #[serde(default)]
    pub runner_edit_ids_skipped: BTreeSet<String>,
    #[serde(default)]
    pub skipped_unreadable_sessions: BTreeSet<String>,
    #[serde(default)]
    pub frontend_design_skills_removed: Vec<PathBuf>,
    pub reclaimed_bytes: u64,
    pub retained: Vec<Retained>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    pub id: String,
    pub revision: String,
    pub stage: String,
    pub progress: BTreeMap<String, u64>,
    pub report: Report,
    pub issue: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Plan {
    revision: String,
    state: PathBuf,
    destination: PathBuf,
    managed: PathBuf,
    #[serde(default)]
    legacy_roots: Vec<PathBuf>,
    #[serde(default)]
    runner_locations: Option<runners::Locations>,
    directories: BTreeMap<PathBuf, Stamp>,
    runner_records: Vec<runners::Record>,
    #[serde(default)]
    design_removals: Vec<crate::standalone_skills::DesignRemoval>,
    #[serde(default)]
    design_removal_attempted: BTreeSet<PathBuf>,
    import_id: Option<String>,
    #[serde(default)]
    skip_unreadable_sessions: bool,
    #[serde(default)]
    unreadable_session_ids: BTreeSet<String>,
}
impl Plan {
    fn acknowledged_skips(&self) -> Result<&BTreeSet<String>, String> {
        if !self.skip_unreadable_sessions && !self.unreadable_session_ids.is_empty() {
            return Err("Missing consent to skip unreadable Deck 1 sessions".into());
        }
        Ok(&self.unreadable_session_ids)
    }
}

struct Run {
    id: String,
    stage: String,
    plan: Plan,
    report: Report,
    issue: Option<String>,
}

pub(super) enum AdmissionError {
    Conflict(&'static str),
    Storage(String),
}
impl From<String> for AdmissionError {
    fn from(value: String) -> Self {
        Self::Storage(value)
    }
}

pub(super) fn init(store: &Store) -> Result<(), String> {
    store.conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS migration_runs (
            id TEXT PRIMARY KEY, version INTEGER NOT NULL, stage TEXT NOT NULL
            CHECK(stage IN ('importing','patching','cleanup','completed','failed')),
            plan TEXT NOT NULL CHECK(json_valid(plan)), report TEXT NOT NULL CHECK(json_valid(report)), issue TEXT
         );
         CREATE TABLE IF NOT EXISTS migration_reclamation (
            run TEXT NOT NULL REFERENCES migration_runs(id), path TEXT NOT NULL,
            body TEXT NOT NULL CHECK(json_valid(body)), status TEXT NOT NULL
            CHECK(status IN ('staged','committed','verified','removed','retained')),
            attempted INTEGER NOT NULL DEFAULT 0, bytes INTEGER NOT NULL DEFAULT 0, issue TEXT,
            PRIMARY KEY(run,path)
         );
         CREATE INDEX IF NOT EXISTS migration_reclamation_status ON migration_reclamation(run,status);"
    ).map_err(sql)
}

impl Store {
    pub(super) fn migration_connection(&self) -> Result<Self, String> {
        let path = self
            .conn
            .path()
            .filter(|p| !p.is_empty())
            .ok_or("Migration requires a durable Deck 2 store")?;
        let conn = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .map_err(sql)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(sql)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(sql)?;
        Ok(Self {
            conn,
            session: self.session.clone(),
            project: self.project.clone(),
            workspace_updates: self.workspace_updates.clone(),
            default_codex: self.default_codex.clone(),
            artifact_store: self.artifact_store.clone(),
        })
    }
}

fn encode(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|_| "Cannot encode migration run".into())
}

fn decode<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, String> {
    serde_json::from_str(value).map_err(|_| "Invalid persisted migration run".into())
}

fn latest(store: &Store) -> Result<Option<Run>, String> {
    let row = store.conn.query_row(
        "SELECT id,version,stage,plan,report,issue FROM migration_runs ORDER BY rowid DESC LIMIT 1",
        [], |row| Ok((
            row.get::<_, String>(0)?, row.get::<_, u32>(1)?,
            row.get::<_, String>(2)?, row.get::<_, String>(3)?,
            row.get::<_, String>(4)?, row.get::<_, Option<String>>(5)?,
        )),
    ).optional().map_err(sql)?;
    row.map(|(id, version, stage, plan, report, issue)| {
        if version != 1 {
            return Err("Unsupported migration run version".into());
        }
        Ok(Run {
            id,
            stage,
            plan: decode(&plan)?,
            report: decode(&report)?,
            issue,
        })
    })
    .transpose()
}

fn public_status(store: &Store, mut run: Run) -> Result<Status, String> {
    let mut stmt = store.conn.prepare(
        "SELECT status,count(*),sum(bytes) FROM migration_reclamation WHERE run=?1 GROUP BY status"
    ).map_err(sql)?;
    let mut rows = stmt.query([&run.id]).map_err(sql)?;
    let mut progress = BTreeMap::new();
    while let Some(row) = rows.next().map_err(sql)? {
        let state: String = row.get(0).map_err(sql)?;
        if state == "removed" {
            run.report.reclaimed_bytes = row.get(2).map_err(sql)?;
        }
        progress.insert(state, row.get(1).map_err(sql)?);
    }
    let mut stmt = store.conn.prepare(
        "SELECT path,issue FROM migration_reclamation WHERE run=?1 AND issue IS NOT NULL ORDER BY path"
    ).map_err(sql)?;
    let mut rows = stmt.query([&run.id]).map_err(sql)?;
    while let Some(row) = rows.next().map_err(sql)? {
        run.report.retained.push(Retained {
            path: row.get::<_, String>(0).map_err(sql)?.into(),
            reason: row.get(1).map_err(sql)?,
        });
    }
    Ok(Status {
        id: run.id,
        revision: run.plan.revision,
        stage: run.stage,
        progress,
        report: run.report,
        issue: run.issue,
    })
}

pub(super) fn status(store: &Store) -> Result<Option<Status>, String> {
    latest(store)?
        .map(|run| public_status(store, run))
        .transpose()
}

impl Run {
    fn persist(&self, db: &rusqlite::Connection) -> Result<(), String> {
        db.execute(
            "UPDATE migration_runs SET stage=?2,plan=?3,report=?4,issue=?5 WHERE id=?1",
            params![
                self.id,
                self.stage,
                encode(&self.plan)?,
                encode(&self.report)?,
                self.issue
            ],
        )
        .map_err(sql)?;
        Ok(())
    }

    fn backup(&self) -> PathBuf {
        self.plan
            .destination
            .join("migration-rollback")
            .join(&self.id)
    }

    fn make_backup(&self) -> Result<PathBuf, String> {
        let path = self.backup();
        let parent = path.parent().unwrap();
        let private = |dir: &Path| -> Result<(), String> {
            match fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err("Cannot create private runner backup directory".into()),
            }
            crate::history::migration_input::private_root(dir)?;
            safe::directory(dir.parent().unwrap())
                .and_then(|dir| dir.sync_all())
                .map_err(|_| "Cannot sync private runner backup directory")?;
            Ok(())
        };
        private(parent)?;
        private(&path)?;
        Ok(path)
    }
}

pub(super) enum Work {
    New {
        id: String,
        environment: Box<Environment>,
        preview: Box<Preview>,
        request: Request,
    },
    Resume,
}

pub(super) fn admit(
    store: &mut Store,
    request: Request,
    discover: impl FnOnce() -> Result<Environment, String>,
) -> Result<(Status, Option<Work>), AdmissionError> {
    let previous = latest(store)?;
    if request.abandon_cleanup {
        let mut run = previous
            .filter(|run| run.stage == "cleanup" && run.plan.revision == request.expected_revision)
            .ok_or(AdmissionError::Conflict("migration-stale"))?;
        let tx = store.conn.transaction().map_err(sql)?;
        tx.execute(
            "UPDATE migration_reclamation SET status='retained',issue='Cleanup stopped by the user'
             WHERE run=?1 AND status='verified'",
            [&run.id],
        )
        .map_err(sql)?;
        run.issue = Some("Cleanup stopped. Remaining Deck 1 files were retained.".into());
        run.stage = "completed".into();
        run.persist(&tx)?;
        tx.commit().map_err(sql)?;
        return Ok((public_status(store, run)?, None));
    }
    if !request.confirm_delete {
        return Err(AdmissionError::Conflict("migration-confirmation-required"));
    }
    if let Some(mut run) = previous
        && matches!(run.stage.as_str(), "importing" | "patching" | "cleanup")
    {
        if run.plan.revision != request.expected_revision {
            return Err(AdmissionError::Conflict("migration-stale"));
        }
        if run.issue.take().is_some() {
            run.persist(&store.conn)?;
        }
        return Ok((public_status(store, run)?, Some(Work::Resume)));
    }
    let env = discover()?;
    let preview = preview::scan(&env, preview::protected_from_store(store)?)?;
    if preview.revision != request.expected_revision {
        return Err(AdmissionError::Conflict("migration-stale"));
    }
    if !preview.detected || !preview.blockers.is_empty() {
        return Err(AdmissionError::Conflict("migration-blocked"));
    }
    if !preview.unreadable_sessions.is_empty() && !request.skip_unreadable_sessions {
        return Err(AdmissionError::Conflict(
            "migration-skip-unreadable-required",
        ));
    }
    let ids = preview
        .runner_edits
        .iter()
        .map(|edit| &edit.id)
        .collect::<BTreeSet<_>>();
    if request
        .skip_runner_edit_ids
        .iter()
        .any(|id| !ids.contains(id))
    {
        return Err(AdmissionError::Conflict("migration-unknown-runner-edit"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let plan = Plan {
        revision: preview.revision.clone(),
        state: env.sources.state.clone(),
        destination: env.destination.clone(),
        managed: env.managed.clone(),
        legacy_roots: env.roots(),
        runner_locations: Some(env.runners.clone()),
        directories: preview.directories.clone(),
        runner_records: vec![],
        design_removals: preview.design_removals.clone(),
        design_removal_attempted: BTreeSet::new(),
        import_id: None,
        skip_unreadable_sessions: request.skip_unreadable_sessions,
        unreadable_session_ids: preview
            .unreadable_sessions
            .iter()
            .map(|session| session.id.clone())
            .collect(),
    };
    let report = Report {
        runner_edit_ids_skipped: request.skip_runner_edit_ids.clone(),
        retained: preview.retained.clone(),
        ..Default::default()
    };
    let tx = store.conn.transaction().map_err(sql)?;
    tx.execute(
        "INSERT INTO migration_runs VALUES (?1,1,'importing',?2,?3,NULL)",
        params![id, encode(&plan)?, encode(&report)?],
    )
    .map_err(sql)?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO migration_reclamation(run,path,body,status) VALUES (?1,?2,?3,'staged')"
        ).map_err(sql)?;
        for deletion in &preview.deletions {
            insert
                .execute(params![id, deletion.path.to_str(), encode(deletion)?])
                .map_err(sql)?;
        }
    }
    tx.commit().map_err(sql)?;
    let state = public_status(
        store,
        Run {
            id: id.clone(),
            plan,
            report,
            stage: "importing".into(),
            issue: None,
        },
    )?;
    Ok((
        state,
        Some(Work::New {
            id,
            environment: Box::new(env),
            preview: Box::new(preview),
            request,
        }),
    ))
}

pub(super) fn execute(store: &mut Store, work: Work) -> Result<(), String> {
    let Some(mut run) = latest(store)? else {
        return Ok(());
    };
    let result = match work {
        Work::New {
            id,
            environment,
            preview,
            request,
        } if id == run.id && run.stage == "importing" => {
            let result = import_and_patch(store, &mut run, *environment, *preview, request);
            if let Err(why) = result {
                return fail(store, &mut run, why);
            }
            finish_cleanup(store, &mut run)
        }
        Work::Resume if run.stage == "cleanup" => {
            if run.issue.take().is_some() {
                run.persist(&store.conn)?;
            }
            finish_cleanup(store, &mut run)
        }
        Work::Resume if run.stage == "patching" || run.stage == "importing" => {
            return fail(
                store,
                &mut run,
                "Deck 2 restarted before migration verification completed".into(),
            );
        }
        _ => return Ok(()),
    };
    if let Err(why) = result {
        // The verified set remains eligible for resumption. Source safety
        // checks run again, including the current Deck 1 daemon and projects.
        run.issue = Some(why);
        run.persist(&store.conn)?;
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn prepare_verified_for_restart(store: &mut Store, work: Work) -> Result<(), String> {
    let Work::New {
        id,
        environment,
        preview,
        request,
    } = work
    else {
        unreachable!()
    };
    let mut run = latest(store)?.unwrap();
    assert_eq!(run.id, id);
    import_and_patch(store, &mut run, *environment, *preview, request)
}

fn fail(store: &Store, run: &mut Run, why: String) -> Result<(), String> {
    run.issue = Some(if run.stage == "patching" {
        match runners::rollback(&run.plan.runner_records, &run.backup()) {
            Ok(()) => why,
            Err(rollback) => format!("{why}\n{rollback}"),
        }
    } else {
        why
    });
    run.report.runner_edits_applied.clear();
    run.stage = "failed".into();
    run.persist(&store.conn)
}

fn import_and_patch(
    store: &mut Store,
    run: &mut Run,
    env: Environment,
    preview: Preview,
    request: Request,
) -> Result<(), String> {
    if preview::active(&run.plan.state) {
        return Err("Deck 1 is running".into());
    }
    let mut sources = env.sources.clone();
    sources.override_defaults = request.override_defaults;
    let skipped = run.plan.acknowledged_skips()?;
    let imported = import_selected(store, &sources, skipped)
        .map_err(|_| "Deck 1 import failed; all source files were retained")?;
    let verified = verify_selected(
        store,
        &imported.id,
        sources.artifact_store.as_deref(),
        skipped,
    )
    .map_err(|_| "Deck 2 could not verify the import; all source files were retained")?;
    run.report.skipped_unreadable_sessions = skipped.clone();
    run.plan.import_id = Some(verified.id);
    for item in &verified.items {
        if item.kind == "dictation" && item.detail["disposition"] == "skipped" {
            continue;
        }
        if item.destination.is_some() || !item.detail.is_null() {
            *run.report.imported.entry(item.kind.clone()).or_default() += 1;
        }
    }
    let tx = store.conn.transaction().map_err(sql)?;
    tx.execute(
        "UPDATE migration_reclamation SET status='committed' WHERE run=?1",
        [&run.id],
    )
    .map_err(sql)?;
    run.persist(&tx)?;
    tx.commit().map_err(sql)?;

    check_sources(&run.plan, &preview.deletions)?;
    let backup = run.make_backup()?;
    let patches = runners::prepare(&preview.runners, &request.skip_runner_edit_ids, &backup)?;
    run.plan.runner_records = patches.iter().map(|patch| patch.record.clone()).collect();
    run.stage = "patching".into();
    run.persist(&store.conn)?;
    runners::apply(&patches)?;
    for record in &run.plan.runner_records {
        runners::verify(record)?;
    }
    check_sources(&run.plan, &preview.deletions)?;
    let applied = run
        .plan
        .runner_records
        .iter()
        .flat_map(|record| &record.ids)
        .collect::<BTreeSet<_>>();
    run.report.runner_edits_applied = preview
        .runner_edits
        .into_iter()
        .filter(|edit| applied.contains(&edit.id))
        .collect();
    run.stage = "cleanup".into();
    let transition = (|| {
        let tx = store.conn.transaction().map_err(sql)?;
        tx.execute(
            "UPDATE migration_reclamation SET status='verified' WHERE run=?1",
            [&run.id],
        )
        .map_err(sql)?;
        run.persist(&tx)?;
        tx.commit().map_err(sql)
    })();
    if let Err(error) = transition {
        run.stage = "patching".into();
        return Err(error);
    }
    store.workspace_updates.notify();
    Ok(())
}

fn check_sources(plan: &Plan, deletions: &[Deletion]) -> Result<(), String> {
    if preview::active(&plan.state) {
        return Err("Deck 1 may be running; source files retained".into());
    }
    for (path, expected) in &plan.directories {
        let current = safe::probe(path);
        if !current.is_ok_and(|m| Stamp::of_entry(&m) == *expected) {
            return Err("A Deck 1 directory changed after preview; source files retained".into());
        }
    }
    for item in deletions.iter().filter(|item| item.kind != Kind::Directory) {
        let current = safe::probe(&item.path);
        if !current.is_ok_and(|m| Stamp::of_entry(&m) == item.stamp) {
            return Err("A Deck 1 file changed after preview; source files retained".into());
        }
    }
    for name in preview::ADOPTED {
        let path = plan.destination.join(name);
        let existed = deletions.iter().any(|item| item.path == path);
        match safe::probe(&path) {
            Ok(_) if existed => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && !existed => {}
            _ => return Err("Adopted history sidecars changed after preview".into()),
        }
    }
    Ok(())
}

struct Pending {
    deletion: Deletion,
    attempted: bool,
}
fn pending(store: &Store, run: &str) -> Result<Vec<Pending>, String> {
    let mut stmt = store
        .conn
        .prepare(
            "SELECT body,attempted FROM migration_reclamation WHERE run=?1 AND status='verified'",
        )
        .map_err(sql)?;
    let mut rows = stmt.query([run]).map_err(sql)?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(sql)? {
        items.push(Pending {
            deletion: decode(&row.get::<_, String>(0).map_err(sql)?)?,
            attempted: row.get(1).map_err(sql)?,
        });
    }
    items.sort_by_key(|item: &Pending| {
        (
            item.deletion.kind == Kind::Directory,
            std::cmp::Reverse(item.deletion.path.components().count()),
            // Keep the SQLite main file through deletions of its sidecars.
            item.deletion
                .path
                .file_name()
                .is_some_and(|name| name == preview::ADOPTED[0]),
            item.deletion.path.clone(),
        )
    });
    Ok(items)
}

fn open_parent(plan: &Plan, item: &Deletion) -> Result<File, String> {
    let parent = item.path.parent().ok_or("Invalid deletion parent")?;
    if item.root == plan.destination {
        if parent != plan.destination
            || item.kind != Kind::File
            || !item
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| preview::ADOPTED.contains(&name))
        {
            return Err("Deck 2 storage is protected".into());
        }
        return crate::history::migration_input::private_root(parent);
    }
    if !plan.legacy_roots.contains(&item.root) || !item.path.starts_with(&item.root) {
        return Err("Path is outside the confirmed Deck 1 roots".into());
    }
    if item.path == item.root {
        return safe::directory(parent)
            .map_err(|_| "Legacy root parent is unsafe or unavailable".into());
    }
    let relative = parent
        .strip_prefix(&item.root)
        .map_err(|_| "Deletion escapes its Deck 1 root")?;
    let mut path = item.root.clone();
    let mut dir = safe::entry(&path, libc::O_RDONLY | libc::O_DIRECTORY)
        .map_err(|_| "Legacy root is unsafe or unavailable")?;
    let verify = |path: &Path, dir: &File| -> Result<(), String> {
        let meta = dir
            .metadata()
            .map_err(|_| "Legacy directory is unavailable")?;
        if !plan
            .directories
            .get(path)
            .is_some_and(|expected| expected.matches_deletion(&Stamp::of(&meta), true))
        {
            return Err("Legacy directory changed after verification".into());
        }
        let exists = |name| {
            platform::child_path(dir, name)
                .and_then(fs::symlink_metadata)
                .is_ok()
        };
        if exists(".git")
            || (exists("HEAD")
                && exists("objects"))
        {
            return Err("Git project directory is protected".into());
        }
        Ok(())
    };
    crate::history::migration_input::validate_source_root(&dir)?;
    verify(&path, &dir)?;
    for part in relative.iter() {
        dir = safe::open(&dir, part, libc::O_RDONLY | libc::O_DIRECTORY, true)
            .map_err(|_| "Legacy directory is unsafe, mounted or unavailable")?;
        path.push(part);
        verify(&path, &dir)?;
    }
    Ok(dir)
}

enum Outcome {
    Removed(u64),
    Retained(String),
}
fn delete_one(
    item: &Pending,
    plan: &Plan,
    protected: &[PathBuf],
    references: &BTreeSet<PathBuf>,
    before_unlink: impl FnOnce() -> Result<(), String>,
) -> Result<Outcome, String> {
    let deletion = &item.deletion;
    if deletion
        .path
        .ancestors()
        .any(|path| references.contains(path))
        || (deletion.kind == Kind::Directory
            && references
                .range(deletion.path.clone()..)
                .next()
                .is_some_and(|path| path.starts_with(&deletion.path)))
    {
        return Ok(Outcome::Retained(
            "Still referenced by runner configuration".into(),
        ));
    }
    if deletion.path.starts_with(&plan.managed)
        || protected.iter().any(|target| {
            deletion.path.starts_with(target)
                || (deletion.kind == Kind::Directory && target.starts_with(&deletion.path))
        })
    {
        return Ok(Outcome::Retained(
            "Protected project or Deck 2 artifact path".into(),
        ));
    }
    let parent = match open_parent(plan, deletion) {
        Ok(dir) => dir,
        Err(reason) => return Ok(Outcome::Retained(reason)),
    };
    let name = deletion
        .path
        .file_name()
        .ok_or("Deletion has no file name")?;
    let inspect = || -> io::Result<Stamp> {
        platform::probe_entry(&parent, name, true)
            .map(|meta| Stamp::of_entry(&meta))
    };
    let before = match inspect() {
        Err(error) if error.kind() == io::ErrorKind::NotFound && item.attempted => {
            return Ok(Outcome::Removed(0));
        }
        Err(_) => {
            return Ok(Outcome::Retained(
                "Entry is missing, mounted or unsafe".into(),
            ));
        }
        Ok(stamp)
            if deletion
                .stamp
                .matches_deletion(&stamp, deletion.kind == Kind::Directory) =>
        {
            stamp
        }
        Ok(_) => return Ok(Outcome::Retained("Entry changed after verification".into())),
    };
    before_unlink()?;
    let current_parent = open_parent(plan, deletion).and_then(|file| {
        file.metadata()
            .map_err(|_| "Legacy parent disappeared".into())
    });
    if !current_parent.is_ok_and(|meta| {
        parent
            .metadata()
            .is_ok_and(|original| meta.ino() == original.ino() && meta.dev() == original.dev())
    }) || !inspect().is_ok_and(|stamp| stamp == before)
    {
        return Ok(Outcome::Retained(
            "Entry or parent changed immediately before reclamation".into(),
        ));
    }
    match safe::unlink(&parent, name, deletion.kind == Kind::Directory) {
        Ok(()) => Ok(Outcome::Removed(
            if deletion.kind == Kind::File && before.links == 1 {
                before.bytes
            } else {
                0
            },
        )),
        Err(_) => Ok(Outcome::Retained(
            "Entry could not be unlinked or directory contains retained files".into(),
        )),
    }
}

fn finish_cleanup(store: &mut Store, run: &mut Run) -> Result<(), String> {
    let import_id = run
        .plan
        .import_id
        .as_deref()
        .ok_or("Missing verified import")?;
    journal::require_verified(store, import_id, run.plan.acknowledged_skips()?)?;
    let items = pending(store, &run.id)?;
    let (protected, references) = if items.is_empty() && run.plan.design_removals.is_empty() {
        (Vec::new(), BTreeSet::new())
    } else {
        let locations = run.plan.runner_locations.as_ref()
            .ok_or("This cleanup plan predates runner reference checks. Stop cleanup and review a new preview.")?;
        if preview::active(&run.plan.state) {
            return Err("Deck 1 appears to be running; reclamation paused".into());
        }
        let protected = preview::protected_from_store(store)?;
        let mut reference_roots = run.plan.legacy_roots.clone();
        reference_roots.extend(
            run.plan
                .design_removals
                .iter()
                .map(|item| item.path.clone()),
        );
        let references = runners::references(locations, &reference_roots)
            .map_err(|error| format!("Could not check runner references: {error}"))?;
        (protected, references)
    };
    for (index, item) in items.into_iter().enumerate() {
        if index % 32 == 0 && preview::active(&run.plan.state) {
            return Err("Deck 1 appears to be running; reclamation paused".into());
        }
        let path = item
            .deletion
            .path
            .to_str()
            .ok_or("Invalid persisted deletion path")?;
        let outcome = delete_one(&item, &run.plan, &protected, &references, || {
            store.conn.execute(
                "UPDATE migration_reclamation SET attempted=1 WHERE run=?1 AND path=?2 AND status='verified'",
                params![run.id, path],
            ).map_err(sql)?;
            Ok(())
        })?;
        let (status, bytes, issue) = match outcome {
            Outcome::Removed(bytes) => ("removed", bytes, None),
            Outcome::Retained(reason) => ("retained", 0, Some(reason)),
        };
        store.conn.execute(
            "UPDATE migration_reclamation SET status=?3,bytes=?4,issue=?5 WHERE run=?1 AND path=?2",
            params![run.id, path, status, bytes, issue],
        ).map_err(sql)?;
    }
    for candidate in &run.plan.design_removals {
        if preview::active(&run.plan.state) {
            return Err("Deck 1 appears to be running; skill cleanup paused".into());
        }
        let path = &candidate.path;
        if run.report.frontend_design_skills_removed.contains(path)
            || run.report.retained.iter().any(|entry| &entry.path == path)
        {
            continue;
        }
        let blocked = protected
            .iter()
            .chain(references.iter())
            .any(|protected| path.starts_with(protected) || protected.starts_with(path));
        let result = if blocked {
            Err("Protected project or runner configuration reference".into())
        } else {
            let attempted = !run.plan.design_removal_attempted.insert(path.clone());
            run.persist(&store.conn)?;
            crate::standalone_skills::remove_design(candidate, &run.id, attempted)
        };
        match result {
            Ok(()) => run.report.frontend_design_skills_removed.push(path.clone()),
            Err(reason) => run.report.retained.push(Retained {
                path: path.clone(),
                reason,
            }),
        }
        run.persist(&store.conn)?;
    }
    runners::prune_backups(&run.plan.runner_records, &run.backup())?;
    run.issue = None;
    run.stage = "completed".into();
    run.persist(&store.conn)
}
