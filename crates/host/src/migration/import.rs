use super::journal::{self, Continuation, ItemUpdate, Job, sql};
use crate::{
    Store,
    history::{Reader, adoption::Database, migration_input as input},
};
use deck2_shared::{
    ImportedHistory, MemberAssignment, Mode, NativeContext, NativeRunner, ProjectBinding, Session,
    SessionContract,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const MAX_REPORT: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct Sources {
    pub state: PathBuf,
    pub config: Option<PathBuf>,
    pub data: Option<PathBuf>,
    pub cache: Option<PathBuf>,
    pub override_defaults: bool,
    pub artifact_store: Option<PathBuf>,
    pub native_codex: Option<NativeCodex>,
}

#[derive(Clone)]
pub struct NativeCodex {
    pub executable: PathBuf,
    pub storage: PathBuf,
}

struct Import<'a> {
    job: &'a str,
    sources: &'a Sources,
    reader: &'a Reader,
    configuration: crate::configuration::Configuration,
    roots: Vec<(&'a Path, File)>,
}

fn digest(bytes: &[u8]) -> String {
    crate::tasks::digest(bytes)
}

fn id_for(prefix: &str, job: &str, source: &str) -> String {
    format!(
        "{prefix}-{}",
        &digest(&serde_json::to_vec(&(job, source)).unwrap())[..40]
    )
}

fn committed(destination: Option<&str>, detail: Value) -> ItemUpdate<'_> {
    ItemUpdate {
        destination,
        status: "committed",
        issue: None,
        detail,
    }
}

fn failed(db: &Connection, job: &str, kind: &str, source: &str, issue: &str) -> Result<(), String> {
    journal::item(
        db,
        job,
        kind,
        source,
        ItemUpdate {
            destination: None,
            status: "staged",
            issue: Some(issue),
            detail: Value::Null,
        },
    )
}

fn present(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("Cannot inspect migration path".into()),
    }
}

pub(super) fn session_project<'a>(
    id: &str,
    metadata: &'a Value,
    summary: &Value,
) -> Result<&'a str, String> {
    let root = metadata["projectRoot"]
        .as_str()
        .ok_or("Missing Deck 1 project path")?;
    if !Path::new(root).is_absolute()
        || root.len() > 4096
        || root.chars().any(char::is_control)
        || metadata["v"] != 1
        || metadata["sessionId"] != id
        || !metadata["createdAt"].is_string()
        || summary["sessionId"] != id
        || summary["projectId"] != crate::projects::id(root)
    {
        return Err("Invalid Deck 1 session metadata".into());
    }
    Ok(root)
}

pub(super) fn read_event(raw: &[u8], id: &str, seq: usize) -> Result<Value, String> {
    let event: Value = serde_json::from_slice(raw).map_err(|_| "Invalid Deck 1 event JSON")?;
    if event["v"] != 1
        || event["sessionId"] != id
        || event["seq"].as_u64() != Some(seq as u64)
        || !event["ts"].is_string()
        || !event["source"].is_object()
        || !event["data"].is_object()
        || !event["kind"].is_string()
    {
        return Err("Invalid Deck 1 event envelope or sequence".into());
    }
    Ok(event)
}

/// Import accepted sources into an open Deck 2 store. Per-session transactions
/// publish the session, evidence and attachments together. The caller should
/// hold the host's normal Store serialization boundary for this operation.
pub fn import_deck1(store: &mut Store, sources: &Sources) -> Result<Job, String> {
    import_selected(store, sources, &BTreeSet::new())
}

pub(super) fn import_selected(
    store: &mut Store,
    sources: &Sources,
    skipped: &BTreeSet<String>,
) -> Result<Job, String> {
    let state_dir = store.state_directory()?;
    let state_dir = state_dir.as_path();
    input::private_root(state_dir)?;
    let job = digest(sources.state.as_os_str().as_bytes());
    journal::begin(&store.conn, &job)?;
    let reader = input::reader(sources.state.clone());
    let mut roots = Vec::new();
    for path in [&sources.state]
        .into_iter()
        .chain(sources.config.iter())
        .chain(sources.data.iter())
        .chain(sources.cache.iter())
    {
        if present(path)? {
            let root = input::source_root(path)?;
            if path == state_dir {
                return Err("Deck 1 inputs must be outside Deck 2 storage".into());
            }
            roots.push((path.as_path(), root));
        }
    }
    let import = Import {
        job: &job,
        sources,
        reader: &reader,
        configuration: store.configuration()?,
        roots,
    };
    let mut live = BTreeSet::new();
    if import.root(&sources.state).is_some() {
        live.extend(input::session_ids(&reader)?);
        let catalog = reader.catalog()?;
        if let Some(issues) = catalog["issues"].as_array() {
            for issue in issues {
                if issue["sessionId"]
                    .as_str()
                    .is_some_and(|id| skipped.contains(id))
                {
                    continue;
                }
                failed(
                    &store.conn,
                    &job,
                    "session",
                    issue["sessionId"].as_str().unwrap_or("catalog"),
                    issue["message"]
                        .as_str()
                        .unwrap_or("Invalid history catalog"),
                )?;
            }
        }
        let tx = store.conn.unchecked_transaction().map_err(sql)?;
        import.projects(&tx, &catalog)?;
        tx.commit().map_err(sql)?;
    }
    let adopted = input::adopted_db(state_dir)?;
    let adopted_ids: BTreeSet<_> = adopted
        .as_ref()
        .map(|db| input::adopted_ids(db, &job))
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .collect();
    if let Some(adopted) = &adopted
        && let Some(catalog) = adopted.optional_catalog()?
    {
        let tx = store.conn.unchecked_transaction().map_err(sql)?;
        import.projects(&tx, &catalog)?;
        tx.commit().map_err(sql)?;
    }
    // Deck 1 sidebar insertion order follows the session creation time; retain
    // explicit source order as metadata where available.
    let mut sessions = Vec::new();
    for source in live.union(&adopted_ids).filter(|id| !skipped.contains(*id)) {
        let created = if live.contains(source) {
            input::session_order(&reader, source)
        } else {
            input::SessionInput::adopted(adopted.as_ref().unwrap(), source).and_then(|source| {
                source
                    .head()
                    .map(|h| h.1["createdAt"].as_str().unwrap_or("").to_owned())
            })
        };
        match created {
            Ok(created) => sessions.push((created, source)),
            Err(issue) => failed(&store.conn, &job, "session", source, &issue)?,
        }
    }
    sessions.sort();
    for (_, source) in sessions {
        let result = (|| {
            let logs = live
                .contains(source)
                .then(|| input::SessionInput::logs(&reader, source))
                .transpose()?;
            let prior = adopted_ids
                .contains(source)
                .then(|| input::SessionInput::adopted(adopted.as_ref().unwrap(), source))
                .transpose()?;
            let prior_fp = prior
                .as_ref()
                .map(|p| p.head().map(|h| h.2.to_owned()))
                .transpose()?;
            let chosen = reconcile(logs, prior)?;
            import.session(store, source, &chosen, prior_fp.as_deref())
        })();
        if let Err(issue) = result {
            failed(&store.conn, &job, "session", source, &issue)?;
        }
    }
    import.navigation(store, skipped)?;
    import.settings(store, state_dir)?;
    let mut current = store.migration_job(&job)?;
    current.exclude_sessions(skipped);
    if !current.items.iter().any(|item| item.status == "staged") {
        journal::status_job(&store.conn, &job, "committed")?;
        current.status = "committed".into();
        current.revision += 1;
    }
    Ok(current)
}

pub(super) fn reconcile<'a>(
    logs: Option<input::SessionInput<'a>>,
    prior: Option<input::SessionInput<'a>>,
) -> Result<input::SessionInput<'a>, String> {
    match (logs, prior) {
        (Some(logs), Some(prior)) => {
            let (meta, _, _, live, _) = logs.head()?;
            let (old_meta, _, _, saved, _) = prior.head()?;
            if meta["projectRoot"] != old_meta["projectRoot"]
                || meta["createdAt"] != old_meta["createdAt"]
            {
                return Err(
                    "Original logs and adopted history disagree on session identity".into(),
                );
            }
            for seq in 1..=live.min(saved) {
                if logs.raw(seq)? != prior.raw(seq)? {
                    return Err(format!(
                        "Original logs and adopted history diverge at event {seq}"
                    ));
                }
            }
            Ok(if live >= saved { logs } else { prior })
        }
        (Some(source), None) | (None, Some(source)) => Ok(source),
        _ => Err("Original session is unavailable".into()),
    }
}

impl Import<'_> {
    fn root(&self, path: &Path) -> Option<&File> {
        self.roots
            .iter()
            .find_map(|(root, dir)| (*root == path).then_some(dir))
    }

    fn projects(&self, db: &Connection, catalog: &Value) -> Result<(), String> {
        let projects = catalog["projects"]
            .as_array()
            .ok_or("Invalid Deck 1 project catalog")?;
        if projects.len() > 100_000 {
            return Err("Deck 1 project catalog exceeds bound".into());
        }
        for project in projects {
            let root = project["path"]
                .as_str()
                .ok_or("Invalid Deck 1 project path")?;
            let binding = project_ref(db, root, &self.configuration)?;
            if project["projectId"] != binding.id {
                return Err("Deck 1 project identity does not match its path".into());
            }
            journal::item(
                db,
                self.job,
                "project",
                &binding.id,
                committed(Some(&binding.id), project.clone()),
            )?;
        }
        Ok(())
    }

    fn session(
        &self,
        store: &mut Store,
        source: &str,
        input: &input::SessionInput<'_>,
        prior_fp: Option<&str>,
    ) -> Result<(), String> {
        let (metadata, mut summary, fp, count, tail) = input.head()?;
        let root = session_project(source, &metadata, &summary)?;
        let previous: Option<(String, String)> = store
            .conn
            .query_row(
                "SELECT destination,detail FROM migration_items WHERE job=?1 AND kind='session'
             AND source_id=?2 AND destination IS NOT NULL",
                params![self.job, source],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sql)?;
        let prior_detail: Value = match &previous {
            Some((_, body)) => {
                serde_json::from_str(body).map_err(|_| "Invalid prior migration evidence")?
            }
            None => Value::Null,
        };
        let source_row = store.session_by_id(source).ok();
        let matching_adoption = source_row.as_ref().is_some_and(|s| {
            s.project.root == root
                && s.original.as_ref().is_some_and(|o| {
                    o.fingerprint == fp || prior_fp == Some(o.fingerprint.as_str())
                })
        });
        let destination = previous.as_ref().map(|p| p.0.clone()).unwrap_or_else(|| {
            if source_row.is_some() && !matching_adoption {
                id_for("deck1", self.job, source)
            } else {
                source.to_owned()
            }
        });
        let existing = store.session_by_id(&destination).ok();
        if previous.is_none() && existing.is_some() && !matching_adoption {
            return Err("Migration destination session ID is already in use".into());
        }
        if existing.as_ref().is_some_and(|s| s.project.root != root) {
            return Err("Existing Deck 2 project binding disagrees with original history".into());
        }
        if existing.is_some() && active_work(&store.conn, &destination)? {
            return Err("Settle the current Deck 2 work before importing this session".into());
        }
        let tx = store.conn.transaction().map_err(sql)?;
        let db = &*tx;
        let project = project_ref(db, root, &self.configuration)?;
        let mut recovery = input::PassiveRecovery::default();
        let mut binding = Binding::default();
        let mut assets = BTreeMap::new();
        let mut answer_keys = BTreeMap::<String, BTreeSet<String>>::new();
        let mut chain = Sha256::new();
        let previous_count = prior_detail["events"].as_u64().unwrap_or(0);
        if previous_count > count as u64 {
            return Err("Imported source history was truncated".into());
        }
        for seq in 1..=count {
            let raw = input.raw(seq)?;
            chain.update(&raw);
            if seq as u64 == previous_count
                && prior_detail["sourceDigest"] != format!("{:x}", chain.clone().finalize())
            {
                return Err(format!(
                    "Source history changed before imported event {seq}"
                ));
            }
            let mut event = read_event(&raw, source, seq)?;
            let kind = event["kind"].as_str().unwrap().to_owned();
            binding.observe(&event);
            recovery.observe(&event)?;
            event.as_object_mut().unwrap().remove("raw");
            let data = &mut event["data"];
            if kind == "question.requested" {
                let key = data["questionId"].as_str().unwrap_or("").to_owned();
                let allowed = data["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|question| question["secret"] != true)
                    .filter_map(|question| question["id"].as_str().map(str::to_owned))
                    .collect();
                answer_keys.insert(key, allowed);
            }
            if kind == "question.resolved" {
                let allowed = answer_keys
                    .remove(data["questionId"].as_str().unwrap_or(""))
                    .unwrap_or_default();
                if let Some(answers) = data.get_mut("answers").and_then(Value::as_object_mut) {
                    answers.retain(|id, _| allowed.contains(id));
                }
            }
            self.rewrite_assets(db, source, &destination, &mut event, &mut assets, true)?;
            db.execute(
                "INSERT OR REPLACE INTO original_events VALUES (?1,?2,?3,?4,?5,?6)",
                params![
                    destination,
                    seq as i64,
                    event["source"]["taskId"].as_str(),
                    event["source"]["attempt"]
                        .as_i64()
                        .or(event["data"]["attempt"].as_i64()),
                    kind,
                    event.to_string().as_bytes()
                ],
            )
            .map_err(sql)?;
        }
        let recovery = recovery.finish();
        let lifecycle = if summary["removed"] == true {
            "removed"
        } else if summary["removing"] == true {
            "removing"
        } else if summary["released"] == true {
            "released"
        } else if recovery["guarded"] == true {
            "ended"
        } else {
            "retained"
        };
        let mut imported_history = ImportedHistory {
            hidden: summary["removed"] == true
                || summary["hidden"] == true
                || metadata["hidden"] == true,
            lifecycle: lifecycle.to_owned(),
            order: summary["sidebarOrder"]
                .as_i64()
                .or(metadata["sidebarOrder"].as_i64()),
        };
        let has_later_deck2_work = existing
            .as_ref()
            .and_then(|s| s.native.as_ref())
            .map(|native| {
                db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM receipts
                WHERE json_extract(body,'$.session')=?1 AND json_extract(body,'$.thread')=?2
                  AND json_type(body,'$.dispatch_ms')='integer')",
                    params![destination, native.thread],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(sql)
            })
            .transpose()?
            .unwrap_or(false);
        let (contract, mut native, mut continuation) =
            binding.continuation(self.sources, &summary, &project, &recovery)?;
        let new = existing.is_none();
        let mut session = existing.unwrap_or_else(|| Session {
            id: destination.clone(),
            title: summary["title"].as_str().unwrap_or(source).to_owned(),
            project: project.clone(),
            contract: Some(contract),
            native: native.take(),
            original: None,
            original_generation: None,
            imported_history: None,
        });
        if !new {
            // Preserve later Deck 2 contract/native changes. Remove the original
            // owner fence once its evidence has been copied locally.
            if let Some(original) = session.original.take() {
                let still_legacy = session
                    .native
                    .as_ref()
                    .is_some_and(|n| n.thread == original.thread);
                if still_legacy && !has_later_deck2_work {
                    session.native = native.take();
                }
                session.original_generation = None;
                if let Some(contract) = session.contract.as_mut() {
                    if contract.revision <= binding.revision.max(1) {
                        contract.approvals = "relay".into();
                        crate::session_contract::advance_grant_revocation(contract)?;
                    }
                }
            }
        }
        if continuation != Continuation::ReadOnlyMissingProject {
            continuation = if session.native.is_some() {
                Continuation::Native
            } else {
                Continuation::HistoryRecap
            };
        }
        if let Some(previous) = &session.imported_history {
            imported_history.hidden |= previous.hidden;
        }
        session.imported_history = Some(imported_history);
        db.execute(
            "INSERT INTO sessions VALUES (?1,?2) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![
                destination,
                serde_json::to_string(&session).map_err(|_| "Cannot encode imported session")?
            ],
        )
        .map_err(sql)?;
        summary["sessionId"] = json!(destination);
        db.execute(
            "INSERT OR REPLACE INTO original_sessions VALUES (?1,?2,?3,?4,?5,?6,?7,1)",
            params![
                destination,
                project.id,
                metadata["createdAt"].as_str(),
                fp,
                metadata.to_string(),
                summary.to_string(),
                summary["removed"] == true
            ],
        )
        .map_err(sql)?;
        db.execute(
            "INSERT OR REPLACE INTO original_recovery VALUES (?1,?2)",
            params![destination, recovery.to_string()],
        )
        .map_err(sql)?;
        db.execute(
            "DELETE FROM original_messages WHERE session=?1",
            [&destination],
        )
        .map_err(sql)?;
        let mut messages = 0;
        input.messages(|seq, task, lead, mut body| {
            self.rewrite_assets(db, source, &destination, &mut body, &mut assets, false)?;
            db.execute(
                "INSERT INTO original_messages VALUES (?1,?2,?3,?4,?5)",
                params![destination, seq as i64, task, lead, body.to_string()],
            )
            .map_err(sql)?;
            messages += 1;
            Ok(())
        })?;
        // Rebuild task views in the outer transaction, without a nested BEGIN.
        Database {
            conn: db,
            _snapshot_dir: None,
        }
        .rebuild_task_views(&destination)?;
        journal::item(
            db,
            self.job,
            "session",
            source,
            ItemUpdate {
                destination: Some(&destination),
                status: if tail.is_some() {
                    "staged"
                } else {
                    "committed"
                },
                issue: tail,
                detail: json!({"project":project.id,"fingerprint":fp,"events":count,"messages":messages,
                "sourceDigest":format!("{:x}",chain.finalize()),"continuation":continuation,
                "nativeBinding":binding.detail(&project), "lifecycle": lifecycle, "adoptedFingerprint":prior_fp.or_else(||prior_detail["adoptedFingerprint"].as_str())}),
            },
        )?;
        tx.commit().map_err(sql)
    }

    fn rewrite_assets(
        &self,
        db: &Connection,
        source: &str,
        destination: &str,
        value: &mut Value,
        assets: &mut BTreeMap<String, (Value, Option<Value>)>,
        allow_read: bool,
    ) -> Result<(), String> {
        let sequence = value["seq"].clone();
        let data = &mut value["data"];
        if let Some(references) = data.get_mut("attachments").and_then(Value::as_array_mut) {
            for reference in references {
                let legacy = reference["attachmentId"].as_str().unwrap_or("").to_owned();
                let key = format!("image:{legacy}");
                let original = reference.clone();
                if let Some((previous, _)) = assets.get(&key)
                    && previous != &original
                {
                    return Err(format!(
                        "Conflicting Deck 1 attachment metadata for {legacy}"
                    ));
                }
                if !assets.contains_key(&key) && allow_read {
                    let source_id = format!("{source}/{legacy}");
                    let identity =
                        Sha256::digest(serde_json::to_vec(&(self.job, &source_id)).unwrap());
                    let id = uuid::Builder::from_random_bytes(identity[..16].try_into().unwrap())
                        .into_uuid()
                        .to_string();
                    let copy = (|| {
                        let data = input::image(self.reader, source, &legacy, &original)?;
                        let mut metadata = crate::images::validate(&data)?;
                        metadata.id = id.clone();
                        db.execute(
                            "INSERT INTO images VALUES (?1,?2,?3,?4,?5)
                            ON CONFLICT(id) DO NOTHING",
                            params![
                                id,
                                destination,
                                id,
                                serde_json::to_string(&metadata).unwrap(),
                                data
                            ],
                        )
                        .map_err(sql)?;
                        Ok::<_, String>(metadata)
                    })();
                    let new = match copy {
                        Ok(metadata) => {
                            journal::item(
                                db,
                                self.job,
                                "image",
                                &source_id,
                                committed(
                                    Some(&id),
                                    json!({"session":destination,"digest":metadata.digest}),
                                ),
                            )?;
                            let mut value = original.clone();
                            value["attachmentId"] = json!(id);
                            Some(value)
                        }
                        Err(issue) => {
                            failed(db, self.job, "image", &source_id, &issue)?;
                            None
                        }
                    };
                    assets.insert(key.clone(), (original, new));
                }
                if let Some((_, Some(new))) = assets.get(&key) {
                    *reference = new.clone();
                }
            }
        }
        if !data["reportArtifact"].is_null() {
            let reference = data["reportArtifact"].clone();
            let identity = reference.to_string();
            let key = format!("report:{}", digest(identity.as_bytes()));
            if !assets.contains_key(&key) && allow_read {
                let source_id = format!("{source}/{key}");
                let id = id_for("report", self.job, &source_id);
                let copy = self.report(&reference, source);
                let new = match copy {
                    Ok((name, bytes)) => {
                        let digest = digest(&bytes);
                        db.execute(
                            "INSERT INTO imported_reports VALUES (?1,?2,?3,?4,?5)
                            ON CONFLICT(session,id) DO NOTHING",
                            params![destination, id, name, digest, bytes],
                        )
                        .map_err(sql)?;
                        journal::item(
                            db,
                            self.job,
                            "report",
                            &source_id,
                            committed(Some(&id), json!({"session":destination,"digest":digest})),
                        )?;
                        Some(json!({"name":name,"sha256":digest,"sizeBytes":bytes.len(),
                            "url":format!("/api/history/sessions/{destination}/reports/{id}")}))
                    }
                    Err(issue) => {
                        failed(db, self.job, "report", &source_id, &issue)?;
                        None
                    }
                };
                assets.insert(key.clone(), (reference, new));
            }
            if let Some((_, Some(new))) = assets.get(&key) {
                data["reportArtifact"] = new.clone();
            } else {
                data["reportArtifact"] = Value::Null;
                data["reportArtifactUnavailable"] = json!(true);
            }
        } else if allow_read
            && (data["reportArtifactUnavailable"] == true
                || data["reportArtifactUnavailable"].is_string())
        {
            let key = format!("{source}/event-{sequence}");
            failed(
                db,
                self.job,
                "report",
                &key,
                "Deck 1 reports this referenced artifact as unavailable",
            )?;
        }
        Ok(())
    }

    fn report(&self, reference: &Value, session: &str) -> Result<(String, Vec<u8>), String> {
        let (_, name, bytes) = read_report(&self.roots, &self.sources.state, reference, session)?;
        Ok((name, bytes))
    }
}

pub(super) fn read_report(
    roots: &[(&Path, File)],
    state: &Path,
    reference: &Value,
    session: &str,
) -> Result<(PathBuf, String, Vec<u8>), String> {
    let raw = reference
        .as_str()
        .or_else(|| reference["path"].as_str())
        .or_else(|| reference["relativePath"].as_str())
        .ok_or("Invalid Deck 1 report reference")?;
    if raw.len() > 4096 || raw.chars().any(char::is_control) {
        return Err("Invalid Deck 1 report path".into());
    }
    let path = Path::new(raw);
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Invalid Deck 1 report name")?
        .to_owned();
    let mut candidates = Vec::new();
    if path.is_absolute() {
        for (base, dir) in roots {
            if let Ok(relative) = path.strip_prefix(base) {
                candidates.push((*base, dir, relative.to_path_buf()));
            }
        }
    } else if let Some((base, dir)) = roots.iter().find(|(base, _)| *base == state) {
        candidates.push((
            *base,
            dir,
            PathBuf::from("sessions").join(session).join(path),
        ));
        candidates.push((*base, dir, path.to_path_buf()));
    }
    let mut found = None;
    for (base, dir, path) in candidates {
        if let Ok(file) = input::source_file(dir, &path) {
            found = Some((base.join(path), file));
            break;
        }
    }
    let (path, file) = found.ok_or("Missing or unsafe Deck 1 report file")?;
    let bytes = input::bounded(file, MAX_REPORT)?;
    let expected = reference["sha256"]
        .as_str()
        .or_else(|| reference["digest"].as_str());
    if expected.is_some_and(|d| d != digest(&bytes))
        || reference["sizeBytes"]
            .as_u64()
            .or_else(|| reference["bytes"].as_u64())
            .is_some_and(|n| n != bytes.len() as u64)
    {
        return Err("Deck 1 report failed integrity validation".into());
    }
    Ok((path, name, bytes))
}

fn project_ref(
    db: &Connection,
    root: &str,
    configuration: &crate::configuration::Configuration,
) -> Result<ProjectBinding, String> {
    if !Path::new(root).is_absolute() || root.len() > 4096 || root.chars().any(char::is_control) {
        return Err("Invalid recorded project path".into());
    }
    let id = crate::projects::id(root);
    let prior: Option<String> = db
        .query_row("SELECT body FROM projects WHERE id=?1", [&id], |r| r.get(0))
        .optional()
        .map_err(sql)?;
    if let Some(prior) = prior {
        let binding: ProjectBinding =
            serde_json::from_str(&prior).map_err(|_| "Invalid Deck 2 project")?;
        if binding.root != root || binding.id != id {
            return Err("Imported project ID conflicts with an existing project".into());
        }
        return Ok(binding);
    }
    let binding = ProjectBinding {
        id,
        root: root.into(),
        identity: crate::projects::identity(root).ok(),
    };
    crate::projects::insert_project(db, &binding, false, configuration.clone())?;
    Ok(binding)
}

fn active_work(db: &Connection, session: &str) -> Result<bool, String> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM receipts WHERE json_extract(body,'$.session')=?1
         AND json_extract(body,'$.phase') NOT IN ('completed','cancelled','failed'))
         OR EXISTS(SELECT 1 FROM tasks,json_each(tasks.body,'$.attempts') AS attempt
         WHERE json_extract(tasks.body,'$.session')=?1
         AND json_extract(attempt.value,'$.phase') NOT IN ('completed','cancelled','failed'))",
        [session],
        |r| r.get(0),
    )
    .map_err(sql)
}

#[derive(Default)]
pub(super) struct Binding {
    task: Option<String>,
    attempt: u64,
    runner: Option<String>,
    model: Option<String>,
    thread: Option<String>,
    storage: Option<String>,
    revision: u64,
    generation: u64,
}
impl Binding {
    pub(super) fn observe(&mut self, event: &Value) {
        let data = &event["data"];
        let source = &event["source"];
        let kind = event["kind"].as_str().unwrap();
        if kind == "session.assignment" {
            self.revision = data["revision"]
                .as_u64()
                .unwrap_or(self.revision)
                .max(self.revision);
            self.generation = data["generation"]
                .as_u64()
                .unwrap_or(self.generation)
                .max(self.generation);
        }
        let task = data["taskId"].as_str().or(source["taskId"].as_str());
        if kind == "task.created"
            && task.is_some()
            && data["memberId"].as_str().or(source["memberId"].as_str()) == Some("lead")
        {
            self.task = task.map(str::to_owned);
            self.attempt = 1;
            self.runner = data["runnerId"]
                .as_str()
                .or(source["runnerId"].as_str())
                .map(str::to_owned);
            self.model = data["modelId"]
                .as_str()
                .or(source["modelId"].as_str())
                .map(str::to_owned);
            self.thread = None;
            self.storage = None;
        }
        if task.is_some() && task == self.task.as_deref() {
            if kind == "task.continued" {
                self.attempt = data["attempt"]
                    .as_u64()
                    .unwrap_or(self.attempt.saturating_add(1));
                self.thread = None;
                self.storage = None;
            }
            if let Some(thread) = data["nativeSessionId"]
                .as_str()
                .or(source["nativeSessionId"].as_str())
            {
                self.thread = Some(thread.into());
            }
            if let Some(storage) = data["storageNamespace"]
                .as_str()
                .or(source["storageNamespace"].as_str())
            {
                self.storage = Some(storage.into());
            }
        }
    }

    fn detail(&self, project: &ProjectBinding) -> Value {
        json!({"runner":self.runner,"model":self.model,"thread":self.thread,
            "task":self.task,"attempt":self.attempt,"project":project.id,"storage":self.storage})
    }

    pub(super) fn continuation(
        &mut self,
        sources: &Sources,
        summary: &Value,
        project: &ProjectBinding,
        recovery: &Value,
    ) -> Result<(SessionContract, Option<NativeContext>, Continuation), String> {
        let members = summary["members"]
            .as_object()
            .ok_or("Missing Deck 1 member assignments")?;
        let mut assignments: BTreeMap<String, MemberAssignment> = BTreeMap::new();
        for (id, member) in members {
            let assignment = serde_json::from_value(member.clone());
            if let Ok(assignment) = assignment {
                let single = BTreeMap::from([(id.clone(), assignment)]);
                if crate::session_contract::valid_members(&single) {
                    assignments.extend(single);
                }
            }
        }
        // An unsupported historical assignment remains visible. The normal
        // assignment dialog explicitly selects a supported runner/model.
        assignments
            .entry("lead".into())
            .or_insert(MemberAssignment {
                runner_id: self.runner.clone().unwrap_or_else(|| "legacy".into()),
                model_id: self.model.clone().unwrap_or_else(|| "unavailable".into()),
                thinking: None,
            });
        let contract = SessionContract {
            version: 1,
            revision: self.revision.max(1),
            generation: self.generation.max(1),
            members: assignments,
            approvals: "relay".into(),
            grants_revoked_at: crate::now(),
            lead_task: self
                .task
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        };
        crate::session_contract::validate(&contract)?;
        if crate::projects::validate(project).is_err() {
            return Ok((contract, None, Continuation::ReadOnlyMissingProject));
        }
        let native = (|| {
            let codex = sources.native_codex.as_ref()?;
            let thread = self.thread.as_deref()?;
            let task = self.task.as_deref()?;
            let lead = &contract.members["lead"];
            if self.runner.as_deref() != Some("codex")
                || lead.runner_id != "codex"
                || self.model.as_deref() != Some(lead.model_id.as_str())
                || recovery["guarded"] == true
                || !matches!(
                    recovery["tasks"][task]["state"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                )
            {
                return None;
            }
            input::private_root(&codex.storage).ok()?;
            let provenance = crate::native::provenance(&codex.executable, &Mode::SessionV1).ok()?;
            if Path::new(&provenance.storage) != codex.storage
                || self
                    .storage
                    .as_deref()
                    .is_some_and(|s| s != provenance.storage)
            {
                return None;
            }
            crate::history::adoption::verify_rollout(&codex.storage, thread, &project.root).ok()?;
            self.storage = Some(provenance.storage.clone());
            Some(NativeContext {
                runner: Some(NativeRunner::Codex),
                mode: Mode::SessionV1,
                thread: thread.into(),
                provenance: Some(provenance),
            })
        })();
        let continuation = if native.is_some() {
            Continuation::Native
        } else {
            Continuation::HistoryRecap
        };
        Ok((contract, native, continuation))
    }
}

impl Import<'_> {
    fn navigation(&self, store: &Store, skipped: &BTreeSet<String>) -> Result<(), String> {
        let mut navigation = store.navigation()?;
        let mut order = BTreeMap::<String, Vec<(Option<i64>, String)>>::new();
        let mut updated = false;
        let tx = store.conn.unchecked_transaction().map_err(sql)?;
        let mut job = store.migration_job(self.job)?;
        job.exclude_sessions(skipped);
        for item in job.items {
            let Some(destination) = item.destination.filter(|_| item.kind == "session") else {
                continue;
            };
            let mut session = store.session_by_id(&destination)?;
            let Some(imported) = session.imported_history.as_mut() else {
                continue;
            };
            let project = session.project.id.clone();
            let mut changed_session = false;
            let local = json!(["local", project, destination]).to_string();
            let mut aliases =
                vec![json!(["history", self.job, project, item.source_id]).to_string()];
            if let Some(fingerprint) = item.detail["adoptedFingerprint"].as_str() {
                aliases.push(json!(["adopted", fingerprint, project, item.source_id]).to_string());
            }
            for alias in aliases {
                if let Some(legacy) = navigation.sessions.remove(&alias) {
                    if let Some(title) = legacy.title {
                        session.title = title;
                    }
                    imported.hidden |= legacy.hidden;
                    changed_session = true;
                    updated = true;
                }
                if let Some(keys) = navigation.session_order.get_mut(&project)
                    && let Some(index) = keys.iter().position(|key| key == &alias)
                {
                    if keys.contains(&local) {
                        keys.remove(index);
                    } else {
                        keys[index] = local.clone();
                    }
                    updated = true;
                }
            }
            if imported.order.is_some() {
                order
                    .entry(project)
                    .or_default()
                    .push((imported.order, local));
            }
            if changed_session {
                tx.execute(
                    "UPDATE sessions SET body=?2 WHERE id=?1",
                    params![destination, serde_json::to_string(&session).unwrap()],
                )
                .map_err(sql)?;
            }
        }
        for (project, mut incoming) in order {
            incoming.sort();
            let keys = navigation.session_order.entry(project).or_default();
            for (_, key) in incoming {
                if !keys.contains(&key) {
                    keys.push(key);
                    updated = true;
                }
            }
        }
        if updated {
            navigation.order_revision = navigation
                .order_revision
                .checked_add(1)
                .ok_or("Sidebar revision exhausted")?;
            store.save_navigation(&navigation)?;
        }
        tx.commit().map_err(sql)
    }

    fn settings(&self, store: &Store, destination: &Path) -> Result<(), String> {
        for (kind, result) in [
            ("defaults", self.defaults(store)),
            ("dictation", self.dictation()),
            ("notifications", self.notifications(destination)),
            ("devices", self.devices()),
        ] {
            match result {
                Ok(detail) => {
                    journal::item(&store.conn, self.job, kind, kind, committed(None, detail))?
                }
                Err(issue) => failed(&store.conn, self.job, kind, kind, &issue)?,
            }
        }
        Ok(())
    }

    fn defaults(&self, store: &Store) -> Result<Value, String> {
        let mut current = store.host_team_defaults()?;
        if let Some(dir) = self
            .sources
            .config
            .as_deref()
            .and_then(|path| self.root(path))
            && input::optional_entry(dir, "config.json")?
        {
            let config = crate::web_identity::value(dir, "config.json")?;
            if !config.is_object() {
                return Err("Invalid Deck 1 configuration object".into());
            }
            let cross = &config["crossRunner"];
            if !cross.is_null() && !cross.is_object() {
                return Err("Invalid Deck 1 crossRunner configuration".into());
            }
            let selected: serde_json::Map<String, Value> =
                ["members", "executionBudget", "maxConcurrentTasks"]
                    .into_iter()
                    .filter_map(|key| cross.get(key).map(|value| (key.to_owned(), value.clone())))
                    .collect();
            let from: crate::host_team_defaults::HostTeamDefaults =
                serde_json::from_value(Value::Object(selected))
                    .map_err(|_| "Invalid typed Deck 1 team defaults")?;
            let override_defaults = self.sources.override_defaults;
            for (id, member) in from.members {
                if override_defaults {
                    current.members.insert(id, member);
                } else {
                    current.members.entry(id).or_insert(member);
                }
            }
            if (override_defaults || current.execution_budget.is_none())
                && from.execution_budget.is_some()
            {
                current.execution_budget = from.execution_budget;
            }
            if (override_defaults || current.max_concurrent_tasks.is_none())
                && from.max_concurrent_tasks.is_some()
            {
                current.max_concurrent_tasks = from.max_concurrent_tasks;
            }
            store.set_host_team_defaults(&current)?;
        }
        serde_json::to_value(&current).map_err(|_| "Cannot encode imported defaults".into())
    }

    fn dictation(&self) -> Result<Value, String> {
        let source = self.sources.state.join("dictation");
        if !present(&source)? {
            return Ok(Value::Null);
        }
        let root = match &self.sources.artifact_store {
            Some(root) => root.clone(),
            None => crate::managed_tools::default_root()?,
        };
        let path = root.join("dictation");
        if path == source {
            return Err("Dictation destination must be Deck 2-owned".into());
        }
        crate::dictation::legacy::import_deck1(&source, &path).map_err(str::to_owned)
    }

    fn notifications(&self, destination: &Path) -> Result<Value, String> {
        let Some(dir) = self.root(&self.sources.state) else {
            return Ok(Value::Null);
        };
        if !input::optional_entry(dir, "web")? {
            return Ok(Value::Null);
        }
        crate::notification_store::Storage::import_deck1_for_migration(
            &self.sources.state,
            &destination.join("notifications"),
            self.job,
            crate::now(),
        )
    }

    fn devices(&self) -> Result<Value, String> {
        let Some(dir) = self.root(&self.sources.state) else {
            return Ok(json!([]));
        };
        if !input::optional_entry(dir, "web")? {
            return Ok(json!([]));
        }
        let web = crate::web_identity::open_at(dir, "web", true)?;
        if !input::optional_entry(&web, "devices.json")? {
            return Ok(json!([]));
        }
        Ok(crate::web_identity::migration_repair_devices(&web)?)
    }
}

impl Store {
    pub(crate) fn state_directory(&self) -> Result<PathBuf, String> {
        let path = self
            .conn
            .path()
            .filter(|path| !path.is_empty())
            .ok_or("Migration requires a durable Deck 2 store")?;
        Path::new(path)
            .parent()
            .map(Path::to_path_buf)
            .ok_or("Missing Deck 2 state directory".into())
    }

    pub fn imported_session_id(
        &self,
        job: &str,
        source_id: &str,
    ) -> Result<Option<String>, String> {
        journal::mapping(&self.conn, job, "session", source_id)
    }

    pub(crate) fn imported_native_model(
        &self,
        session: &str,
        thread: &str,
    ) -> Result<Option<String>, String> {
        self.conn.query_row(
            "SELECT json_extract(detail,'$.nativeBinding.model') FROM migration_items
             WHERE kind='session' AND destination=?1 AND json_extract(detail,'$.nativeBinding.thread')=?2
               AND json_extract(detail,'$.continuation')='native' LIMIT 1",
            params![session,thread], |r|r.get(0),
        ).optional().map_err(sql).map(Option::flatten)
    }

    pub fn imported_report(&self, session: &str, id: &str) -> Result<(String, Vec<u8>), String> {
        self.session_by_id(session)?;
        let (name,expected,bytes): (String,String,Vec<u8>)= self.conn.query_row(
            "SELECT name,digest,bytes FROM imported_reports WHERE session=?1 AND id=?2 AND length(bytes)<=?3",
            params![session,id,MAX_REPORT], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).map_err(|_|"Unknown imported report")?;
        if expected != digest(&bytes) {
            return Err("Stored report integrity failed".into());
        }
        Ok((name, bytes))
    }
}

/// Verify committed output with a fresh, read-only connection to state.db.
/// The journal's destination paths and the selected Deck 2 artifact store are
/// sufficient, even when all original source roots have been removed.
pub fn verify_import(
    store: &mut Store,
    job: &str,
    artifact_store: Option<&Path>,
) -> Result<Job, String> {
    verify_selected(store, job, artifact_store, &BTreeSet::new())
}

pub(super) fn verify_selected(
    store: &mut Store,
    job: &str,
    artifact_store: Option<&Path>,
    skipped: &BTreeSet<String>,
) -> Result<Job, String> {
    let dir = store.state_directory()?;
    let mut current = store.migration_job(job)?;
    let omitted: Vec<_> = current
        .items
        .extract_if(.., |item| item.belongs_to_sessions(skipped))
        .collect();
    current.items.retain(|item| item.status != "removed");
    if !matches!(current.status.as_str(), "committed" | "verified")
        || current
            .items
            .iter()
            .any(|item| item.status == "staged" || item.issue.is_some())
    {
        return Err("Migration has unresolved issues; preserve the source".into());
    }
    let db = Connection::open_with_flags(
        store.conn.path().ok_or("Missing Deck 2 database")?,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(sql)?;
    let status: String = db
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(sql)?;
    if status != "ok" {
        return Err("Deck 2 state integrity failed".into());
    }
    for item in &current.items {
        let destination = item.destination.as_deref().unwrap_or_default();
        match item.kind.as_str() {
            "session" => {
                let body: String = db
                    .query_row(
                        "SELECT body FROM sessions WHERE id=?1",
                        [destination],
                        |r| r.get(0),
                    )
                    .map_err(sql)?;
                let session: Session =
                    serde_json::from_str(&body).map_err(|_| "Cannot reopen imported session")?;
                if session.imported_history.is_none() || session.original.is_some() {
                    return Err("Session is missing standalone history".into());
                }
                let counts: (u64, u64) = db
                    .query_row(
                        "SELECT (SELECT count(*) FROM original_events WHERE session=?1),
                     (SELECT count(*) FROM original_messages WHERE session=?1)",
                        [destination],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(sql)?;
                if item.detail["events"] != counts.0 || item.detail["messages"] != counts.1 {
                    return Err("Imported transcript boundary verification failed".into());
                }
                crate::history::verify_imported_projection(&db, &session)?;
            }
            "project" => {
                store.project_by_id(destination)?;
            }
            "image" => {
                let session = item.detail["session"]
                    .as_str()
                    .ok_or("Missing imported image owner")?;
                let (metadata, bytes) = store.image(session, destination)?;
                let parsed = crate::images::validate(&bytes)?;
                if item.detail["digest"] != metadata.digest
                    || parsed.digest != metadata.digest
                    || parsed.width != metadata.width
                    || parsed.height != metadata.height
                    || parsed.mime != metadata.mime
                {
                    return Err("Imported image integrity failed".into());
                }
            }
            "report" => {
                let session = item.detail["session"]
                    .as_str()
                    .ok_or("Missing imported report owner")?;
                let (_, bytes) = store.imported_report(session, destination)?;
                if item.detail["digest"] != digest(&bytes) {
                    return Err("Imported report integrity failed".into());
                }
            }
            "defaults" => {
                if item.detail
                    != serde_json::to_value(store.host_team_defaults()?)
                        .map_err(|_| "Invalid local defaults")?
                {
                    return Err("Imported host defaults changed before verification".into());
                }
            }
            "dictation" if !item.detail.is_null() => {
                let root = artifact_store
                    .map(Path::to_path_buf)
                    .map(Ok)
                    .unwrap_or_else(crate::managed_tools::default_root)?;
                if crate::dictation::legacy::verify_migrated(&root.join("dictation"), &item.detail)?
                    != item.detail
                {
                    return Err(
                        "Imported dictation settings or model changed before verification".into(),
                    );
                }
            }
            "notifications" if !item.detail.is_null() => {
                crate::notification_store::Storage::verify_migration(
                    &dir.join("notifications"),
                    job,
                    &item.detail,
                )?;
            }
            _ => {}
        }
    }
    let tx = store.conn.transaction().map_err(sql)?;
    {
        let mut verify = tx
            .prepare(
                "UPDATE migration_items SET status='verified' WHERE job=?1 AND kind=?2
             AND source_id=?3 AND status='committed'",
            )
            .map_err(sql)?;
        for item in &current.items {
            verify
                .execute(params![job, item.kind, item.source_id])
                .map_err(sql)?;
        }
    }
    // Keep earlier import evidence and destination mappings, while removing
    // acknowledged omissions from this receipt and future verification passes.
    {
        let mut omit = tx.prepare(
            "UPDATE migration_items SET status='removed' WHERE job=?1 AND kind=?2 AND source_id=?3",
        ).map_err(sql)?;
        for item in omitted {
            omit.execute(params![job, item.kind, item.source_id])
                .map_err(sql)?;
        }
    }
    journal::status_job(&tx, job, "verified")?;
    tx.commit().map_err(sql)?;
    let mut verified = store.migration_job(job)?;
    verified.exclude_sessions(skipped);
    Ok(verified)
}
