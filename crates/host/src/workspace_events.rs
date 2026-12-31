use crate::server::{App, project_workspace};
use axum::{
    body::{Body, Bytes},
    extract::{Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use deck2_shared::{Phase, Receipt, Session, Task};
use futures_util::{StreamExt, stream};
use rusqlite::{Connection, ffi};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    convert::Infallible,
    ffi::{CStr, c_char, c_int, c_void},
    io::Write,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

const COLLECTIONS: [&str; 3] = ["sessions", "receipts", "tasks"];
// Allow several seconds of small streaming deltas even at 10 ms per refresh.
pub(crate) const REPLAY_FRAMES: usize = 512;
const REPLAY_BYTES: usize = 4 * 1024 * 1024;
const BATCH_LIMIT: usize = 64;

#[derive(Default)]
enum Scope {
    #[default]
    Clean,
    Rows(HashSet<(&'static str, i64)>),
    Full,
}

impl Scope {
    fn merge(&mut self, other: Self) {
        match (&mut *self, other) {
            (_, Self::Clean) | (Self::Full, _) => {}
            (Self::Rows(rows), Self::Rows(more)) => {
                rows.extend(more);
                if rows.len() > BATCH_LIMIT {
                    *self = Self::Full;
                }
            }
            (_, other) => *self = other,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Updates(Arc<Runtime>);

struct Runtime {
    epoch: String,
    dirty: watch::Sender<u64>,
    changed: watch::Sender<Option<u64>>,
    snapshot: Mutex<Option<Snapshot>>,
    pending: Mutex<Scope>,
    state: Mutex<Projection>,
    #[cfg(test)]
    timings: Mutex<Vec<(u64, Duration, std::time::Instant)>>,
    started: AtomicBool,
    closed: AtomicBool,
    transaction: Mutex<Scope>,
    claude_timing: Option<Mutex<VecDeque<ClaudeAppend>>>,
}

struct ClaudeAppend {
    receipt: String,
    revision: u64,
    sdk_received_ms: u64,
    durable_append_ms: u64,
    start: usize,
    end: usize,
    text_digest: String,
}

#[derive(Default)]
struct Projection {
    revision: u64,
    frames: VecDeque<(u64, Bytes)>,
    bytes: usize,
}

impl Default for Updates {
    fn default() -> Self {
        Self(Arc::new(Runtime {
            epoch: uuid::Uuid::new_v4().simple().to_string(),
            dirty: watch::channel(0).0,
            changed: watch::channel(None).0,
            snapshot: Mutex::default(),
            pending: Mutex::default(),
            state: Mutex::default(),
            #[cfg(test)]
            timings: Mutex::default(),
            started: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            transaction: Mutex::default(),
            claude_timing: std::env::var_os("DECK2_CLAUDE_STREAM_TIMING")
                .is_some_and(|value| value == "1")
                .then(Mutex::default),
        }))
    }
}

impl Updates {
    pub(crate) fn notify(&self) {
        self.0.invalidate(Scope::Full);
    }

    pub(crate) fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
        self.0.changed.send_modify(|_| {});
    }

    pub(crate) fn record_claude_append(
        &self,
        receipt: &str,
        revision: u64,
        sdk_received_ms: u64,
        start: usize,
        text: &str,
    ) {
        let Some(samples) = &self.0.claude_timing else {
            return;
        };
        if text.is_empty() || self.0.changed.receiver_count() == 0 {
            return;
        }
        let mut samples = samples.lock().unwrap();
        if samples.len() >= 256 {
            samples.pop_front();
        }
        samples.push_back(ClaudeAppend {
            receipt: receipt.into(),
            revision,
            sdk_received_ms,
            durable_append_ms: crate::now(),
            start,
            end: start + text.len(),
            text_digest: crate::tasks::digest(text.as_bytes()),
        });
    }

    // Store retains this Updates instance until after the connection closes.
    pub(crate) fn observe(&self, conn: &Connection) {
        let context = Arc::as_ptr(&self.0).cast_mut().cast::<c_void>();
        unsafe {
            let db = conn.handle();
            ffi::sqlite3_update_hook(db, Some(updated), context);
            ffi::sqlite3_rollback_hook(db, Some(rolled_back), context);
            ffi::sqlite3_wal_hook(db, Some(committed), context);
        }
    }

    fn start(&self, app: &App) {
        if self.0.started.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut dirty = self.0.dirty.subscribe();
        let inner = Arc::downgrade(&app.inner);
        let project = app.project.clone();
        tokio::spawn(async move {
            while dirty.changed().await.is_ok() {
                // Bound work while output and multiple members are committing.
                tokio::time::sleep(Duration::from_millis(10)).await;
                let Some(inner) = Weak::upgrade(&inner) else {
                    break;
                };
                if inner.workspace_updates.0.changed.receiver_count() == 0 {
                    continue;
                }
                let app = App {
                    inner,
                    project: project.clone(),
                };
                let _ = tokio::task::spawn_blocking(move || {
                    app.workspace_updates.refresh(&app, false).ok();
                })
                .await;
            }
        });
    }

    fn refresh(
        &self,
        app: &App,
        bootstrap: bool,
    ) -> Result<Option<(Arc<Value>, String)>, Response> {
        let runtime = &self.0;
        let mut snapshot = runtime.snapshot.lock().unwrap();
        #[cfg(test)]
        let started = std::time::Instant::now();
        let update = if bootstrap {
            // Any later commit remains pending even if the full read also sees it.
            std::mem::take(&mut *runtime.pending.lock().unwrap());
            Update::Full
        } else {
            self.read_update(app, snapshot.as_ref())
        };
        let payload;
        #[cfg(test)]
        let projection;
        match update {
            Update::Clean => return Ok(None),
            Update::Scoped(patches, process_active) => {
                let value = Arc::make_mut(&mut snapshot.as_mut().unwrap().value);
                #[cfg(test)]
                {
                    projection = started.elapsed();
                }
                payload = patch_rows(value, patches, process_active);
            }
            Update::Full => {
                let next = match project_workspace(app) {
                    Ok(next) => Snapshot::new(Arc::new(next)),
                    Err(error) => {
                        *snapshot = None;
                        // Keep the invalidation for retry on the next bootstrap or commit.
                        *runtime.pending.lock().unwrap() = Scope::Full;
                        let mut state = runtime.state.lock().unwrap();
                        state.frames.clear();
                        state.bytes = 0;
                        state.revision += 1;
                        runtime.changed.send_replace(None);
                        return Err(error);
                    }
                };
                #[cfg(test)]
                {
                    projection = started.elapsed();
                }
                payload = snapshot
                    .as_ref()
                    .and_then(|previous| diff(&previous.value, &next.value));
                *snapshot = Some(next);
            }
        }
        let next = &snapshot.as_ref().unwrap().value;
        let published = payload.is_some();
        let revision = runtime.publish(payload);
        if published {
            #[cfg(test)]
            runtime
                .timings
                .lock()
                .unwrap()
                .push((revision, projection, std::time::Instant::now()));
            runtime.trace_claude_publication(next, revision);
        }
        Ok(bootstrap.then(|| (next.clone(), runtime.cursor(revision))))
    }

    fn read_update(&self, app: &App, snapshot: Option<&Snapshot>) -> Update {
        let mut trace = crate::latency::Trace::new("workspace_rows");
        let active = trace.lock(&app.active, crate::latency::Lock::Active);
        let store = trace.lock(&app.store, crate::latency::Lock::Store);
        let rows = match std::mem::take(&mut *self.0.pending.lock().unwrap()) {
            Scope::Clean => return Update::Clean,
            Scope::Rows(rows) => rows,
            Scope::Full => return Update::Full,
        };
        let Some(snapshot) = snapshot else {
            return Update::Full;
        };
        let process_active = active
            .keys()
            .any(|key| key != crate::quota::AGY_REFRESH_KEY);
        let raw = rows
            .into_iter()
            .map(|(table, row)| {
                // Only static table names from the hook enter this statement. Check
                // the predecessor as well so a rowid move cannot silently reorder a list.
                let sql = format!(
                    "SELECT id,body,(SELECT id FROM {table} WHERE rowid<?1 ORDER BY rowid DESC LIMIT 1)
                     FROM {table} WHERE rowid=?1"
                );
                let mut stmt = store.conn.prepare_cached(&sql).ok()?;
                let (id, body, prior): (String, String, Option<String>) = stmt
                    .query_row([row], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .ok()?;
                Some((table, id, body, prior))
            })
            .collect::<Option<Vec<_>>>();
        trace.release();
        drop(store);
        drop(active);

        let patches = raw.and_then(|rows| {
            rows.into_iter()
                .map(|(table, id, body, prior)| {
                    let index = *snapshot.positions.get(table)?.get(&id)?;
                    let items = snapshot.value[table].as_array()?;
                    if prior.as_deref()
                        != index
                            .checked_sub(1)
                            .map(|i| items[i]["id"].as_str().unwrap())
                    {
                        return None;
                    }
                    let next = snapshot.project(table, &items[index], &body)?;
                    (next["id"] == id).then_some((table, index, next))
                })
                .collect()
        });
        match patches {
            Some(patches) => Update::Scoped(patches, process_active),
            None => Update::Full,
        }
    }
}

type Patch = (&'static str, usize, Value);

enum Update {
    Clean,
    Scoped(Vec<Patch>, bool),
    Full,
}

// Scoped changes never insert, remove or reorder items. Build the lookup once
// per canonical snapshot, including the sessions needed for observation scope.
struct Snapshot {
    value: Arc<Value>,
    positions: HashMap<&'static str, HashMap<String, usize>>,
}

impl Snapshot {
    fn new(value: Arc<Value>) -> Self {
        let positions = COLLECTIONS
            .into_iter()
            .map(|key| {
                let positions = value[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .enumerate()
                    .map(|(i, item)| (item["id"].as_str().unwrap().to_owned(), i))
                    .collect();
                (key, positions)
            })
            .collect();
        Self { value, positions }
    }

    fn project(&self, table: &str, old: &Value, body: &str) -> Option<Value> {
        if table == "sessions" {
            let session: Session = serde_json::from_str(body).ok()?;
            let next = serde_json::to_value(session).ok()?;
            // Title is the only change independent of other projections.
            let mut allowed = old.clone();
            allowed["title"] = next["title"].clone();
            return (allowed == next).then_some(next);
        }
        // The whole batch is discarded on a non-title session change, so the
        // previous session is authoritative even in a mixed transaction.
        let index = *self
            .positions
            .get("sessions")?
            .get(old["session"].as_str()?)?;
        let session: Session =
            serde_json::from_value(self.value["sessions"][index].clone()).ok()?;
        if table == "receipts" {
            let mut receipt: Receipt = serde_json::from_str(body).ok()?;
            if receipt.phase != Phase::Running || receipt.session != session.id {
                return None;
            }
            crate::observations::project(std::slice::from_mut(&mut receipt), &mut [], &[session]);
            let mut next = serde_json::to_value(&receipt).ok()?;
            crate::execution_view::project_receipt(&receipt, &mut next);
            // Notification occurrences are immutable for a decision revision.
            for (i, decision) in next["decisions"].as_array_mut()?.iter_mut().enumerate() {
                if let Some(seq) = old["decisions"][i].get("notificationSeq") {
                    decision["notificationSeq"] = seq.clone();
                }
            }
            // Steering eligibility, approvals and task blockers depend on
            // these inputs. Running turns cannot carry execution issues.
            for key in [
                "phase",
                "attempt",
                "generation",
                "mode",
                "configuration",
                "can_steer",
                "steering",
                "cancel_requested",
                "decisions",
            ] {
                if next[key] != old[key] {
                    return None;
                }
            }
            // Image shares and skill deliveries independently invalidate Full.
            next["leadImages"] = old["leadImages"].clone();
            if let Some(skills) = old.get("skillsLoaded") {
                next["skillsLoaded"] = skills.clone();
            }
            return Some(next);
        }
        let mut task: Task = serde_json::from_str(body).ok()?;
        if task.session != session.id
            || task
                .attempts
                .last()
                .is_some_and(|a| a.phase == Phase::Failed)
        {
            return None;
        }
        crate::observations::project(&mut [], std::slice::from_mut(&mut task), &[session]);
        let mut next = serde_json::to_value(task).ok()?;
        let attempts = next["attempts"].as_array_mut()?;
        let recorded = old["attempts"].as_array()?;
        if attempts.len() != recorded.len() {
            return None;
        }
        for (attempt, previous) in attempts.iter_mut().zip(recorded) {
            if attempt["id"] != previous["id"]
                || attempt["phase"] != previous["phase"]
                || attempt["settled_ms"] != previous["settled_ms"]
            {
                return None;
            }
            for key in ["skillsLoaded", "executionIssue"] {
                if let Some(value) = previous.get(key) {
                    attempt[key] = value.clone();
                }
            }
        }
        Some(next)
    }
}

fn patch_rows(
    snapshot: &mut Value,
    mut patches: Vec<Patch>,
    process_active: bool,
) -> Option<String> {
    let mut fields = Map::new();
    if snapshot["process_active"] != process_active {
        snapshot["process_active"] = json!(process_active);
        fields.insert("process_active".into(), json!(process_active));
    }
    let mut collections = Map::new();
    patches.sort_unstable_by_key(|&(table, index, _)| (table, index));
    for (table, index, next) in patches {
        let previous = &mut snapshot[table][index];
        if *previous != next {
            *previous = next;
            let patch = collections
                .entry(table)
                .or_insert_with(|| json!({"changed": [], "removed": []}));
            patch["changed"]
                .as_array_mut()
                .unwrap()
                .push(previous.clone());
        }
    }
    if fields.is_empty() && collections.is_empty() {
        return None;
    }
    Some(json!({ "fields": fields, "removed": [], "collections": collections }).to_string())
}

impl Runtime {
    fn invalidate(&self, scope: Scope) {
        if matches!(scope, Scope::Clean) {
            return;
        }
        let mut pending = self.pending.lock().unwrap();
        pending.merge(scope);
        self.dirty
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    fn publish(&self, payload: Option<String>) -> u64 {
        let mut state = self.state.lock().unwrap();
        if let Some(payload) = payload {
            state.revision += 1;
            let revision = state.revision;
            let cursor = self.cursor(revision);
            let frame = Bytes::from(format!("id: {cursor}\nevent: delta\ndata: {payload}\n\n"));
            state.bytes += frame.len();
            state.frames.push_back((revision, frame));
            while state.frames.len() > REPLAY_FRAMES || state.bytes > REPLAY_BYTES {
                state.bytes -= state.frames.pop_front().unwrap().1.len();
            }
        }
        let revision = Some(state.revision);
        self.changed.send_if_modified(|published| {
            if *published == revision {
                return false;
            }
            *published = revision;
            true
        });
        state.revision
    }

    fn trace_claude_publication(&self, snapshot: &Value, workspace_revision: u64) {
        let Some(samples) = &self.claude_timing else {
            return;
        };
        let sse_published_ms = crate::now();
        let published = snapshot["receipts"].as_array().unwrap();
        let mut samples = samples.lock().unwrap();
        if samples.is_empty() {
            return;
        }
        let by_id = by_id(published);
        let mut ready = Vec::new();
        samples.retain(|sample| {
            let Some(receipt) = by_id.get(sample.receipt.as_str()).filter(|receipt| {
                receipt["revision"]
                    .as_u64()
                    .is_some_and(|revision| revision >= sample.revision)
            }) else {
                return true;
            };
            // A terminal result can supersede text before the coalescer publishes
            // it. Only measure deltas that are part of the published snapshot.
            if receipt["text"]
                .as_str()
                .and_then(|text| text.get(sample.start..sample.end))
                .is_some_and(|text| crate::tasks::digest(text.as_bytes()) == sample.text_digest)
            {
                ready.push(json!({
                    "receipt": sample.receipt,
                    "receipt_revision": sample.revision,
                    "workspace_revision": workspace_revision,
                    "sdk_received_ms": sample.sdk_received_ms,
                    "durable_append_ms": sample.durable_append_ms,
                    "sse_published_ms": sse_published_ms,
                }));
            }
            false
        });
        drop(samples);
        for sample in ready {
            let _ = writeln!(std::io::stderr(), "Claude Lead stream {sample}");
        }
    }

    fn cursor(&self, revision: u64) -> String {
        format!("{}:{revision}", self.epoch)
    }

    fn parse_cursor(&self, value: &str) -> Option<u64> {
        let (epoch, revision) = value.split_once(':')?;
        (epoch == self.epoch).then_some(())?;
        revision.parse().ok()
    }
}

unsafe extern "C" fn updated(
    context: *mut c_void,
    action: c_int,
    _: *const c_char,
    table: *const c_char,
    row: i64,
) {
    let table = unsafe { CStr::from_ptr(table) }.to_bytes();
    let mut transaction = unsafe { &*context.cast::<Runtime>() }
        .transaction
        .lock()
        .unwrap();
    let table = match table {
        b"tasks" => "tasks",
        b"receipts" => "receipts",
        b"sessions" => "sessions",
        b"activity_steps" | b"diagnostics" | b"read_snapshots" | b"snapshot_views"
        | b"snapshot_accesses" | b"storage_pending" | b"storage_categories"
        | b"storage_sessions" | b"storage_projects" => return,
        _ => {
            *transaction = Scope::Full;
            return;
        }
    };
    if action != ffi::SQLITE_UPDATE {
        *transaction = Scope::Full;
        return;
    }
    match &mut *transaction {
        Scope::Clean => *transaction = Scope::Rows(HashSet::from([(table, row)])),
        Scope::Rows(rows) => {
            rows.insert((table, row));
            if rows.len() > BATCH_LIMIT {
                *transaction = Scope::Full;
            }
        }
        Scope::Full => {}
    }
}

unsafe extern "C" fn rolled_back(context: *mut c_void) {
    let runtime = unsafe { &*context.cast::<Runtime>() };
    *runtime.transaction.lock().unwrap() = Scope::Clean;
}

unsafe extern "C" fn committed(
    context: *mut c_void,
    db: *mut ffi::sqlite3,
    name: *const c_char,
    pages: c_int,
) -> c_int {
    let runtime = unsafe { &*context.cast::<Runtime>() };
    let scope = std::mem::take(&mut *runtime.transaction.lock().unwrap());
    runtime.invalidate(scope);
    // Registering the WAL hook replaces SQLite's default passive checkpoint.
    if pages >= 1000 {
        unsafe { ffi::sqlite3_wal_checkpoint(db, name) };
    }
    ffi::SQLITE_OK
}

fn by_id(items: &[Value]) -> HashMap<&str, &Value> {
    items
        .iter()
        .filter_map(|item| Some((item["id"].as_str()?, item)))
        .collect()
}

fn diff(before: &Value, after: &Value) -> Option<String> {
    let before = before.as_object().unwrap();
    let after = after.as_object().unwrap();
    let mut fields = Map::new();
    let mut collections = Map::new();
    for (key, next) in after {
        if before.get(key) == Some(next) {
            continue;
        }
        if COLLECTIONS.contains(&key.as_str()) {
            let old = before[key].as_array().unwrap();
            let next = next.as_array().unwrap();
            let by_old = by_id(old);
            let by_next = by_id(next);
            let changed: Vec<_> = next
                .iter()
                .filter(|item| by_old.get(item["id"].as_str().unwrap()).copied() != Some(*item))
                .collect();
            let removed: Vec<_> = old
                .iter()
                .map(|item| item["id"].as_str().unwrap())
                .filter(|id| !by_next.contains_key(id))
                .collect();
            let old_ids = old.iter().map(|item| &item["id"]);
            let next_ids = || next.iter().map(|item| &item["id"]);
            let mut delta = json!({ "changed": changed, "removed": removed });
            if !old_ids.eq(next_ids()) {
                delta["order"] = json!(next_ids().collect::<Vec<_>>());
            }
            collections.insert(key.clone(), delta);
        } else {
            fields.insert(key.clone(), next.clone());
        }
    }
    let removed: Vec<_> = before
        .keys()
        .filter(|key| !after.contains_key(*key))
        .collect();
    if fields.is_empty() && collections.is_empty() && removed.is_empty() {
        return None;
    }
    Some(json!({ "fields": fields, "removed": removed, "collections": collections }).to_string())
}

pub(crate) async fn bootstrap(app: App) -> Response {
    app.workspace_updates.start(&app);
    match tokio::task::spawn_blocking(move || {
        app.workspace_updates
            .refresh(&app, true)
            .map(|snapshot| snapshot.map(|(value, cursor)| (value.to_string(), cursor)))
    })
    .await
    {
        Ok(Ok(Some((snapshot, cursor)))) => (
            [("x-deck-workspace-cursor", cursor)],
            ([("content-type", "application/json")], snapshot),
        )
            .into_response(),
        Ok(Err(error)) => error,
        _ => axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct Cursor {
    after: Option<String>,
}

pub(crate) async fn events(
    State(app): State<App>,
    Query(cursor): Query<Cursor>,
    headers: HeaderMap,
) -> impl IntoResponse {
    app.workspace_updates.start(&app);
    let runtime = app.workspace_updates.0.clone();
    let cursor = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .or(cursor.after.as_deref())
        .and_then(|value| runtime.parse_cursor(value));
    let changed = runtime.changed.subscribe();
    // A commit can land after bootstrap and before any SSE receiver exists.
    runtime.dirty.send_modify(|_| {});
    let first = stream::once(async { Ok::<_, Infallible>(Bytes::from_static(b": ready\n\n")) });
    let heartbeat = || Bytes::from_static(b"event: heartbeat\ndata: {}\n\n");
    let events = stream::unfold(
        (Some(cursor), changed, runtime, true),
        move |(cursor, mut changed, runtime, announce)| async move {
            let cursor = cursor?;
            loop {
                let published = *changed.borrow_and_update();
                if runtime.closed.load(Ordering::Acquire) {
                    return None;
                }
                let event = match (cursor, published) {
                    (Some(cursor), Some(latest)) if cursor == latest => {
                        announce.then(|| (Some(Some(cursor)), heartbeat()))
                    }
                    (Some(cursor), Some(latest)) if cursor < latest => runtime
                        .state
                        .lock()
                        .unwrap()
                        .frames
                        .iter()
                        .find(|frame| frame.0 == cursor + 1)
                        .map(|(revision, frame)| (Some(Some(*revision)), frame.clone()))
                        .or_else(|| Some(resync())),
                    _ => Some(resync()),
                };
                if let Some((next, frame)) = event {
                    let announce = announce && cursor != next.flatten();
                    // Announce once after the replay reaches the head.
                    return Some((
                        Ok::<_, Infallible>(frame),
                        (next, changed, runtime, announce),
                    ));
                }
                match tokio::time::timeout(Duration::from_secs(10), changed.changed()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => return None,
                    Err(_) => {
                        return Some((Ok(heartbeat()), (Some(cursor), changed, runtime, false)));
                    }
                }
            }
        },
    );
    (
        [
            ("x-accel-buffering", "no"),
            ("content-type", "text/event-stream"),
        ],
        Body::from_stream(first.chain(events)),
    )
}

fn resync() -> (Option<Option<u64>>, Bytes) {
    (None, Bytes::from_static(b"event: resync\ndata: {}\n\n"))
}

#[cfg(test)]
thread_local! {
    pub(crate) static RECEIPT_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "workspace_bench.rs"]
mod bench;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scoped_replay_survives_64_updates_then_resyncs_after_eviction() {
        let dir = tempfile::tempdir().unwrap();
        let mut store =
            crate::Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
        let mut session = bench::seed(&mut store, 1).remove(0).session;
        let app = App::new(
            store,
            "127.0.0.1:1234".into(),
            "/missing".into(),
            None,
            "admin".into(),
            "recover".into(),
        );
        let updates = &app.workspace_updates;
        let (_, cursor) = updates.refresh(&app, true).unwrap().unwrap();
        let start = updates.0.parse_cursor(&cursor).unwrap();
        let rename = |session: &mut Session, revision| {
            session.title = format!("Title {revision}");
            app.store.lock().unwrap().save_session(session).unwrap();
            updates.refresh(&app, false).unwrap();
        };
        for revision in 1..=64 {
            rename(&mut session, revision);
        }
        let mut replay = bench::subscribe(&app, &cursor).await;
        for revision in 1..=64 {
            let frame = replay.next().await.unwrap().unwrap();
            let id = updates.0.cursor(start + revision);
            assert!(frame.starts_with(format!("id: {id}\nevent: delta\n").as_bytes()));
        }
        for revision in 65..=REPLAY_FRAMES as u64 + 1 {
            rename(&mut session, revision);
        }
        let mut expired = bench::subscribe(&app, &cursor).await;
        assert!(
            expired
                .next()
                .await
                .unwrap()
                .unwrap()
                .starts_with(b"event: resync")
        );
    }

    #[test]
    fn scoped_updates_match_canonical_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let mut store =
            crate::Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
        let mut writer = bench::seed(&mut store, 2).remove(0);
        let app = App::new(
            store,
            "127.0.0.1:1234".into(),
            "/missing".into(),
            None,
            "admin".into(),
            "recover".into(),
        );
        let updates = &app.workspace_updates;
        updates.refresh(&app, true).unwrap();
        let check = |full: bool| {
            let before = updates
                .0
                .snapshot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .value
                .clone();
            let revision = updates.0.state.lock().unwrap().revision;
            crate::sessions::SESSION_SCANS.set(0);
            RECEIPT_SCANS.set(0);
            updates.refresh(&app, false).unwrap();
            let scans = (crate::sessions::SESSION_SCANS.get(), RECEIPT_SCANS.get());
            let canonical = project_workspace(&app).unwrap();
            assert_eq!(
                updates
                    .0
                    .snapshot
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|s| s.value.as_ref()),
                Some(&canonical)
            );
            assert_eq!((scans.0 > 0, scans.1 > 0), (full, full));
            let state = updates.0.state.lock().unwrap();
            if let Some(delta) = diff(&before, &canonical) {
                assert_eq!(state.revision, revision + 1);
                let frame = std::str::from_utf8(&state.frames.back().unwrap().1).unwrap();
                assert_eq!(frame.split_once("data: ").unwrap().1.trim(), delta);
            } else {
                assert_eq!(state.revision, revision);
            }
        };
        writer.receipt.text.push_str("more");
        app.store.lock().unwrap().save(&mut writer.receipt).unwrap();
        check(false);
        writer.task.revision += 1;
        app.store.lock().unwrap().save_task(&writer.task).unwrap();
        check(false);
        writer.session.title.push_str(" renamed");
        app.store
            .lock()
            .unwrap()
            .save_session(&writer.session)
            .unwrap();
        check(false);
        {
            let mut store = app.store.lock().unwrap();
            writer.session.title.push('!');
            writer.receipt.text.push('!');
            writer.task.revision += 1;
            store.save_session(&writer.session).unwrap();
            store.save(&mut writer.receipt).unwrap();
            store.save_task(&writer.task).unwrap();
        }
        check(false);
        {
            let store = app.store.lock().unwrap();
            store
                .conn
                .execute_batch("BEGIN; UPDATE receipts SET body='{}'; ROLLBACK;")
                .unwrap();
        }
        assert!(matches!(*updates.0.pending.lock().unwrap(), Scope::Clean));
        check(false);
        writer.receipt.can_steer = true;
        app.store.lock().unwrap().save(&mut writer.receipt).unwrap();
        check(true);
        writer.session.native = Some(deck2_shared::NativeContext {
            thread: writer.receipt.thread.clone().unwrap(),
            mode: writer.receipt.mode.clone(),
            runner: None,
            provenance: None,
        });
        app.store
            .lock()
            .unwrap()
            .save_session(&writer.session)
            .unwrap();
        check(true);
        writer.session.original_generation = Some(42);
        app.store
            .lock()
            .unwrap()
            .save_session(&writer.session)
            .unwrap();
        check(true);
        writer.receipt.phase = Phase::Completed;
        app.store.lock().unwrap().save(&mut writer.receipt).unwrap();
        check(true);
        writer.receipt.id.push_str("-new");
        app.store.lock().unwrap().save(&mut writer.receipt).unwrap();
        check(true);

        // A missing row cannot acknowledge the batch. A corrupt row also
        // fails the full read and must leave a retry and a replay gap.
        updates
            .0
            .invalidate(Scope::Rows(HashSet::from([("tasks", -1)])));
        check(true);
        app.store
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE receipts SET body='{}' WHERE id=?1",
                [&writer.receipt.id],
            )
            .unwrap();
        assert!(updates.refresh(&app, false).is_err());
        assert!(matches!(*updates.0.pending.lock().unwrap(), Scope::Full));
        assert!(updates.0.state.lock().unwrap().frames.is_empty());
        assert!(updates.0.changed.borrow().is_none());
        app.store.lock().unwrap().save(&mut writer.receipt).unwrap();
        let (recovered, _) = updates.refresh(&app, true).unwrap().unwrap();
        assert_eq!(*recovered, project_workspace(&app).unwrap());
    }

    #[test]
    fn scope_limit_counts_distinct_rows_across_tables_and_commits() {
        let dir = tempfile::tempdir().unwrap();
        let updates = Updates::default();
        let conn = Connection::open(dir.path().join("state.db")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE receipts(id INTEGER PRIMARY KEY, body TEXT);
             CREATE TABLE sessions(body TEXT);
             CREATE TABLE tasks(body TEXT);
             INSERT INTO sessions VALUES ('a');
             INSERT INTO tasks VALUES ('a');
             WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<65)
             INSERT INTO receipts SELECT i,'a' FROM n;",
        )
        .unwrap();
        updates.observe(&conn);
        conn.execute_batch(
            "BEGIN;
             UPDATE receipts SET body='b' WHERE id<=62;
             UPDATE receipts SET body='c' WHERE id<=62;
             UPDATE sessions SET body='b';
             COMMIT;
             UPDATE tasks SET body='b';",
        )
        .unwrap();
        assert!(matches!(&*updates.0.pending.lock().unwrap(), Scope::Rows(rows) if rows.len()==64));
        conn.execute_batch("UPDATE receipts SET body='d' WHERE id=63")
            .unwrap();
        assert!(matches!(
            std::mem::take(&mut *updates.0.pending.lock().unwrap()),
            Scope::Full
        ));
        conn.execute_batch("UPDATE receipts SET body='e'").unwrap();
        assert!(matches!(*updates.0.pending.lock().unwrap(), Scope::Full));
    }

    #[test]
    fn workspace_commit_signal_follows_the_wal_commit() {
        let dir = tempfile::tempdir().unwrap();
        let updates = Updates::default();
        let conn = Connection::open(dir.path().join("state.db")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
            CREATE TABLE receipts(id TEXT PRIMARY KEY);
            CREATE TABLE diagnostics(id TEXT PRIMARY KEY);
            CREATE TABLE tasks(id TEXT PRIMARY KEY, body TEXT);
            INSERT INTO tasks VALUES ('first', '{}'), ('second', '{}');",
        )
        .unwrap();
        let mut dirty = updates.0.dirty.subscribe();
        updates.observe(&conn);

        conn.execute_batch("BEGIN; INSERT INTO receipts VALUES ('rolled-back');")
            .unwrap();
        assert!(!dirty.has_changed().unwrap());
        conn.execute_batch("ROLLBACK; INSERT INTO diagnostics VALUES ('unrelated');")
            .unwrap();
        assert!(!dirty.has_changed().unwrap());

        conn.execute_batch("BEGIN; INSERT INTO receipts VALUES ('committed');")
            .unwrap();
        assert!(!dirty.has_changed().unwrap());
        conn.execute_batch("COMMIT;").unwrap();
        assert_eq!(*dirty.borrow_and_update(), 1);
        let observed = Connection::open(dir.path().join("state.db")).unwrap();
        assert_eq!(
            observed
                .query_row("SELECT id FROM receipts", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "committed"
        );
        assert!(matches!(
            std::mem::take(&mut *updates.0.pending.lock().unwrap()),
            Scope::Full
        ));

        conn.execute_batch(
            "BEGIN;
            UPDATE tasks SET body='changed';
            COMMIT;",
        )
        .unwrap();
        assert_eq!(*dirty.borrow_and_update(), 2);
        let scope = std::mem::take(&mut *updates.0.pending.lock().unwrap());
        assert!(
            matches!(scope, Scope::Rows(rows) if rows == HashSet::from([("tasks",1), ("tasks",2)]))
        );

        conn.execute_batch(
            "BEGIN;
            UPDATE tasks SET body='mixed';
            INSERT INTO receipts VALUES ('cross-session');
            COMMIT;",
        )
        .unwrap();
        assert_eq!(*dirty.borrow_and_update(), 3);
        assert!(matches!(
            std::mem::take(&mut *updates.0.pending.lock().unwrap()),
            Scope::Full
        ));
    }

    #[test]
    fn task_patches_match_full_projection_delta() {
        let old = json!({
            "process_active": true,
            "receipts": [{"id": "long-history"}],
            "tasks": [{"id": "first", "revision": 1}, {"id": "second", "revision": 1}],
        });
        let mut patched = old.clone();
        let a = json!({"id": "first", "revision": 2});
        let b = json!({"id": "second", "revision": 2});
        let mut expected = old.clone();
        expected["tasks"] = json!([a, b]);
        expected["process_active"] = json!(false);
        assert_eq!(
            patch_rows(
                &mut patched,
                vec![("tasks", 1, b.clone()), ("tasks", 0, a)],
                false
            ),
            diff(&old, &expected)
        );
        assert_eq!(patched, expected);
        assert_eq!(patch_rows(&mut patched, vec![("tasks", 1, b)], false), None);
    }

    #[test]
    fn workspace_delta_preserves_order_and_omits_settled_history() {
        let old = json!({"sessions": [{"id": "a"}, {"id": "b"}],
            "tasks": [{"id": "t", "revision": 1}], "receipts": [{"id": "settled"}, {"id": "r", "revision": 1}]});
        let next = json!({"sessions": [{"id": "c"}, {"id": "b"}],
            "tasks": [{"id": "t", "revision": 2}], "receipts": [{"id": "settled"}, {"id": "r", "revision": 2}]});
        assert!(diff(&old, &old).is_none());
        let patch: Value = serde_json::from_str(&diff(&old, &next).unwrap()).unwrap();
        assert_eq!(patch["collections"]["sessions"]["order"], json!(["c", "b"]));
        assert_eq!(patch["collections"]["sessions"]["removed"], json!(["a"]));
        assert_eq!(
            patch["collections"]["receipts"]["changed"],
            json!([{"id": "r", "revision": 2}])
        );
        assert_eq!(
            patch["collections"]["tasks"]["changed"],
            json!([{"id": "t", "revision": 2}])
        );
    }
}
