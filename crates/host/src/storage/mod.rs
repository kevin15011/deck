pub(crate) mod counters;
mod footprint;
mod http;
mod logs;

pub(crate) use http::routes;

use footprint::{DatabaseFiles, Footprint, Roots};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(300);
const RETRY: Duration = Duration::from_secs(15);
/// Writer-lock gap left for normal writes after every counter batch.
const YIELD: Duration = Duration::from_millis(25);
const SQLITE_READ: OpenFlags =
    OpenFlags::SQLITE_OPEN_READ_ONLY.union(OpenFlags::SQLITE_OPEN_NOFOLLOW);

pub fn open_background_log(state: &Path) -> io::Result<File> {
    logs::prepare(state)
}

#[derive(Default)]
pub(crate) struct Runtime {
    state: Mutex<State>,
    database: Option<PathBuf>,
    #[cfg(test)]
    legacy_override: Mutex<Option<Vec<PathBuf>>>,
}

#[derive(Default)]
struct State {
    snapshot: Option<Arc<Snapshot>>,
    job: Option<String>,
    failed_at: Option<Instant>,
    clearing: bool,
}

struct Snapshot {
    generation: String,
    measured_at: u64,
    completed: Instant,
    footprint: Footprint,
    content: Option<counters::Content>,
    archives: Vec<logs::Archive>,
    roots: Roots,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Category {
    id: &'static str,
    allocated_bytes: Option<u64>,
    stored_content_bytes: Option<u64>,
    reusable_bytes: Option<u64>,
}

impl Snapshot {
    fn categories(&self) -> Vec<Category> {
        let physical = &self.footprint.allocated;
        let logical = |key| {
            self.content
                .as_ref()
                .map(|c| c.categories.get(key).copied().unwrap_or(0))
        };
        let reusable = self
            .footprint
            .databases
            .values()
            .try_fold(0, |sum, db| Some(sum + db.reusable_bytes?));
        [
            ("chats", None, logical("chats"), None),
            ("attachments", None, logical("attachments"), None),
            ("tools", Some("tools"), logical("tools"), None),
            ("logs", Some("logs"), None, None),
            ("databaseOverhead", Some("databaseOverhead"), None, reusable),
            ("other", Some("other"), logical("other"), None),
            ("stateDatabase", Some("stateDatabase"), None, None),
            (
                "importedHistory",
                Some("importedDatabase"),
                logical("imported"),
                None,
            ),
        ]
        .into_iter()
        .map(
            |(id, disk, stored_content_bytes, reusable_bytes)| Category {
                id,
                allocated_bytes: disk.map(|key| physical.get(key).copied().unwrap_or(0)),
                stored_content_bytes,
                reusable_bytes,
            },
        )
        .collect()
    }

    fn status(&self) -> &'static str {
        if self
            .content
            .as_ref()
            .is_some_and(|c| c.remaining_tables != 0)
        {
            "indexing"
        } else if self.footprint.skipped_count != 0 || self.content.is_none() {
            "partial"
        } else {
            "ready"
        }
    }
}

fn read_db(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, SQLITE_READ)?;
    conn.busy_timeout(Duration::from_millis(50))?;
    Ok(conn)
}

fn pragmas(conn: &Connection, db: &mut DatabaseFiles) -> rusqlite::Result<()> {
    db.page_size = Some(conn.query_row("PRAGMA page_size", [], |r| r.get(0))?);
    db.page_count = Some(conn.query_row("PRAGMA page_count", [], |r| r.get(0))?);
    let free: u64 = conn.query_row("PRAGMA freelist_count", [], |r| r.get(0))?;
    db.reusable_bytes = db.page_size.map(|s| free * s);
    Ok(())
}

fn inspect(roots: Roots, previous: Option<&Snapshot>) -> Snapshot {
    let mut footprint = footprint::measure(&roots);
    let mut content = None;
    for key in ["state", "originalHistory"] {
        let Some(db) = footprint.databases.get_mut(key) else {
            continue;
        };
        let path = db.path.clone();
        let result = (|| -> rusqlite::Result<()> {
            // The existing, regular file was discovered by the no-follow
            // scanner. A read-only handle cannot create a missing database.
            let mut conn = read_db(&path)?;
            let tx = conn.transaction()?;
            pragmas(&tx, db)?;
            if key == "state" {
                let value = counters::read(&tx)?;
                db.stored_content_bytes = Some(value.categories.values().sum());
                content = Some(value);
            } else {
                let cached = previous
                    .filter(|prior| prior.footprint.original_stamps == footprint.original_stamps)
                    .and_then(|p| p.footprint.databases.get(key))
                    .and_then(|old| old.stored_content_bytes);
                db.stored_content_bytes = Some(match cached {
                    Some(bytes) => bytes,
                    None => counters::read_original(&tx)?,
                });
            }
            tx.commit()
        })();
        if result.is_err() {
            footprint.skip(&path);
        }
    }
    let archives = roots
        .state()
        .map_or_else(|| Ok(Vec::new()), logs::eligible)
        .unwrap_or_else(|_| {
            if let Some(state) = roots.state() {
                footprint.skip(&state.join(logs::ARCHIVES));
            }
            Vec::new()
        });
    Snapshot {
        generation: uuid::Uuid::new_v4().to_string(),
        measured_at: crate::now(),
        completed: Instant::now(),
        footprint,
        content,
        archives,
        roots,
    }
}

fn backfill(path: &Path, cancelled: impl Fn() -> bool) -> rusqlite::Result<bool> {
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE.union(OpenFlags::SQLITE_OPEN_NOFOLLOW),
    )?;
    conn.busy_timeout(Duration::ZERO)?;
    // Counters are derived data. NORMAL keeps WAL commits consistent without a
    // per-batch fsync (~0.5 s on WSL2), so a batch holds the writer lock for
    // milliseconds instead of starving receipt writes into a broken host.
    conn.execute_batch("PRAGMA recursive_triggers=ON; PRAGMA synchronous=NORMAL")?;
    let mut contention = Instant::now();
    while !cancelled() {
        match counters::batch(&mut conn) {
            Ok(false) => return Ok(true),
            Ok(true) => {
                contention = Instant::now();
                // Release the SQLite writer lock before giving normal writes
                // their next opportunity. No Store mutex is used here.
                thread::sleep(YIELD);
            }
            Err(e)
                if matches!(
                    e.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) && contention.elapsed() < RETRY =>
            {
                thread::sleep(Duration::from_millis(75));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

impl Runtime {
    pub(crate) fn new(store: &crate::Store) -> Self {
        Self {
            database: store
                .conn
                .path()
                .filter(|p| !p.is_empty())
                .map(PathBuf::from),
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn isolate_legacy(&self) {
        *self.legacy_override.lock().unwrap() = Some(Vec::new());
    }

    fn roots(&self, managed: Option<PathBuf>) -> Roots {
        let roots = Roots::discover(self.database.clone(), managed);
        #[cfg(test)]
        if let Some(legacy) = self.legacy_override.lock().unwrap().clone() {
            return Roots { legacy, ..roots };
        }
        roots
    }

    fn refresh(app: &crate::server::App, force: bool) -> Option<String> {
        let runtime = &app.storage;
        let mut cache = runtime.state.lock().unwrap();
        if cache.job.is_some() || cache.clearing {
            return cache.job.clone();
        }
        if !force {
            if cache
                .failed_at
                .is_some_and(|failed| failed.elapsed() < RETRY)
            {
                return None;
            }
            if cache.snapshot.as_ref().is_some_and(|snapshot| {
                let expiry = if snapshot.status() == "ready" {
                    TTL
                } else {
                    RETRY
                };
                snapshot.completed.elapsed() < expiry
            }) {
                return None;
            }
        }
        let previous = cache.snapshot.clone();
        let job_id = uuid::Uuid::new_v4().to_string();
        cache.job = Some(job_id.clone());
        cache.failed_at = None;
        drop(cache);
        let app = app.clone();
        tokio::spawn(async move {
            let previous_for_scan = previous.clone();
            let worker = app.clone();
            let work = tokio::task::spawn_blocking(move || {
                let roots = worker.storage.roots(worker.artifact_root().ok());
                let mut snapshot = inspect(roots, previous_for_scan.as_deref());
                if snapshot.roots.managed.is_none() {
                    snapshot.footprint.skipped_count += 1;
                }
                let snapshot = Arc::new(snapshot);
                let needs_index = snapshot
                    .content
                    .as_ref()
                    .is_some_and(|c| c.remaining_tables != 0);
                worker.storage.state.lock().unwrap().snapshot = Some(snapshot.clone());
                if needs_index {
                    let path = snapshot.roots.database.as_deref().unwrap();
                    let finished = backfill(path, || {
                        worker.shutdown_requested.load(Ordering::Acquire)
                            || worker.restart.pending()
                    })
                    .map_err(|_| ())?;
                    if finished {
                        // Keep the first sample visible during indexing, then
                        // remeasure after the counters have been committed.
                        let final_snapshot = inspect(snapshot.roots.clone(), Some(&snapshot));
                        worker.storage.state.lock().unwrap().snapshot =
                            Some(Arc::new(final_snapshot));
                    }
                }
                Ok::<_, ()>(())
            })
            .await;
            let mut cache = app.storage.state.lock().unwrap();
            cache.job = None;
            if !matches!(work, Ok(Ok(()))) {
                cache.failed_at = Some(Instant::now());
            }
        });
        Some(job_id)
    }
}

#[cfg(test)]
mod tests;
