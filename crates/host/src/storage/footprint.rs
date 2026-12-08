use crate::platform::fs::{self as platform, EntryMetadata};
use crate::migration::fs as safe;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

const VISIT_LIMIT: usize = 250_000;
const TIME_LIMIT: Duration = Duration::from_secs(30);
const SKIPPED_LIMIT: usize = 32;

#[derive(Clone)]
pub(super) struct Roots {
    pub database: Option<PathBuf>,
    pub managed: Option<PathBuf>,
    pub legacy: Vec<PathBuf>,
}

impl Roots {
    pub fn state(&self) -> Option<&Path> {
        self.database.as_deref()?.parent()
    }
}

fn absolute(path: PathBuf) -> Option<PathBuf> {
    // Reject traversal segments rather than resolving them through a symlink.
    let path = std::path::absolute(path).ok()?;
    path.components()
        .all(|part| !matches!(part, Component::ParentDir))
        .then_some(path)
}

impl Roots {
    pub fn discover(database: Option<PathBuf>, managed: Option<PathBuf>) -> Self {
        let env = |key| {
            std::env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = env("HOME");
        let legacy = [
            ("XDG_STATE_HOME", ".local/state"),
            ("XDG_CONFIG_HOME", ".config"),
            ("XDG_DATA_HOME", ".local/share"),
            ("XDG_CACHE_HOME", ".cache"),
        ]
        .into_iter()
        .filter_map(|(key, fallback)| {
            let base = env(key).or_else(|| Some(home.as_ref()?.join(fallback)))?;
            absolute(base.join("deck"))
        })
        .collect();
        Self {
            database: database.and_then(absolute),
            managed: managed.and_then(absolute),
            legacy,
        }
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DatabaseFiles {
    #[serde(serialize_with = "serialize_path")]
    pub path: PathBuf,
    pub allocated_bytes: u64,
    pub wal_allocated_bytes: u64,
    pub shm_allocated_bytes: u64,
    pub journal_allocated_bytes: u64,
    pub page_size: Option<u64>,
    pub page_count: Option<u64>,
    pub reusable_bytes: Option<u64>,
    pub stored_content_bytes: Option<u64>,
}

fn serialize_path<S: serde::Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

impl DatabaseFiles {
    pub fn total(&self) -> u64 {
        self.allocated_bytes
            + self.wal_allocated_bytes
            + self.shm_allocated_bytes
            + self.journal_allocated_bytes
    }
}

#[derive(Default)]
pub(super) struct Footprint {
    pub allocated: BTreeMap<&'static str, u64>,
    pub legacy_bytes: u64,
    pub legacy_roots: Vec<PathBuf>,
    pub databases: BTreeMap<&'static str, DatabaseFiles>,
    pub original_stamps: Vec<(PathBuf, safe::Stamp)>,
    pub skipped_count: u64,
    pub skipped: Vec<PathBuf>,
}

impl Footprint {
    pub fn skip(&mut self, path: &Path) {
        self.skipped_count += 1;
        if self.skipped.len() < SKIPPED_LIMIT {
            self.skipped.push(path.to_owned());
        }
    }
}

#[derive(Clone, Copy)]
enum RootKind {
    State,
    Managed,
    Legacy,
}

struct Walk<'a> {
    roots: &'a Roots,
    seen: HashSet<(u64, u64)>,
    visits: usize,
    started: Instant,
    result: Footprint,
}

impl Walk<'_> {
    fn database_names(&self) -> Vec<OsString> {
        self.roots
            .database
            .as_deref()
            .and_then(Path::file_name)
            .into_iter()
            .chain([OsStr::new("original-history.db")])
            .flat_map(|base| {
                [b"".as_slice(), b"-wal", b"-shm", b"-journal"]
                    .map(|suffix| OsString::from_vec([base.as_bytes(), suffix].concat()))
            })
            .collect()
    }

    fn root(&mut self, root: &Path, kind: RootKind, excluded: &[&Path]) {
        match safe::directory(root) {
            Ok(dir) => {
                if matches!(kind, RootKind::Legacy) {
                    self.result.legacy_roots.push(root.to_owned());
                }
                match dir.metadata() {
                    Ok(meta) => self.visit((EntryMetadata::from(&meta), Some(dir)), root, root, kind, excluded, 0),
                    Err(_) => self.result.skip(root),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => self.result.skip(root),
        }
    }

    fn visit(
        &mut self,
        entry: (EntryMetadata, Option<File>),
        path: &Path,
        root: &Path,
        kind: RootKind,
        excluded: &[&Path],
        depth: usize,
    ) {
        if excluded.contains(&path) {
            return;
        }
        if depth > 128 || self.limit() {
            self.result.skip(path);
            return;
        }
        self.visits += 1;
        let (meta, directory) = entry;
        if !(meta.is_file() || meta.is_dir()) {
            return;
        }
        let stamp = safe::Stamp::of_entry(&meta);
        let first = self.seen.insert(stamp.identity());
        let bytes = if first { stamp.bytes } else { 0 };
        let category = match kind {
            RootKind::Legacy => {
                self.result.legacy_bytes += bytes;
                "legacy"
            }
            RootKind::Managed => {
                if path == root || managed_path(path, root) {
                    "tools"
                } else {
                    "other"
                }
            }
            RootKind::State => self.state_category(path, root, meta.is_file(), bytes, stamp),
        };
        if !matches!(kind, RootKind::Legacy) {
            *self.result.allocated.entry(category).or_default() += bytes;
        }
        if !first || !meta.is_dir() {
            return;
        }
        let Some(fd) = directory else {
            self.result.skip(path);
            return;
        };
        let db_names = if depth == 0 && matches!(kind, RootKind::State) {
            self.database_names()
        } else {
            Vec::new()
        };
        // Database paths take precedence over incidental hard links in the
        // walk. Their measured bytes don't depend on readdir ordering.
        for name in &db_names {
            let child = root.join(name);
            if excluded.contains(&child.as_path()) {
                continue;
            }
            match platform::probe_walk(&fd, name, true) {
                Ok(entry) => self.visit(entry, &child, root, kind, excluded, depth + 1),
                Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                Err(_) => self.result.skip(&child),
            }
        }
        let Ok(children) = platform::read_dir_fd(&fd) else {
            self.result.skip(path);
            return;
        };
        for item in children {
            if self.limit() {
                self.result.skip(path);
                break;
            }
            let Ok(item) = item else {
                self.result.skip(path);
                continue;
            };
            let name = item.file_name();
            if db_names.contains(&name) {
                continue;
            }
            let child = path.join(&name);
            if excluded.contains(&child.as_path()) {
                continue;
            }
            match platform::probe_walk(&fd, &name, true) {
                Ok(entry) => self.visit(entry, &child, root, kind, excluded, depth + 1),
                Err(_) => self.result.skip(&child),
            }
        }
    }

    fn limit(&self) -> bool {
        self.visits >= VISIT_LIMIT || self.started.elapsed() >= TIME_LIMIT
    }

    fn state_category(
        &mut self,
        path: &Path,
        root: &Path,
        regular: bool,
        bytes: u64,
        stamp: safe::Stamp,
    ) -> &'static str {
        let file = path.file_name().unwrap_or_else(|| OsStr::new(""));
        if regular && path.parent() == Some(root) {
            for (key, base) in [
                (
                    "state",
                    self.roots.database.as_deref().and_then(Path::file_name),
                ),
                ("originalHistory", Some(OsStr::new("original-history.db"))),
            ] {
                let Some(base) = base else { continue };
                let Some(suffix) = file.as_bytes().strip_prefix(base.as_bytes()) else {
                    continue;
                };
                if !matches!(suffix, b"" | b"-wal" | b"-shm" | b"-journal") {
                    continue;
                }
                let db = self
                    .result
                    .databases
                    .entry(key)
                    .or_insert_with(|| DatabaseFiles {
                        path: root.join(base),
                        ..Default::default()
                    });
                if key == "originalHistory" && suffix != b"-shm" {
                    self.result.original_stamps.push((path.to_owned(), stamp));
                }
                return match suffix {
                    b"" => {
                        db.allocated_bytes = bytes;
                        if key == "originalHistory" {
                            "importedDatabase"
                        } else {
                            "stateDatabase"
                        }
                    }
                    b"-wal" => {
                        db.wal_allocated_bytes = bytes;
                        "databaseOverhead"
                    }
                    b"-shm" => {
                        db.shm_allocated_bytes = bytes;
                        "databaseOverhead"
                    }
                    _ => {
                        db.journal_allocated_bytes = bytes;
                        "databaseOverhead"
                    }
                };
            }
        }
        let first = path
            .strip_prefix(root)
            .ok()
            .and_then(|p| p.components().next());
        if matches!(first, Some(Component::Normal(n)) if n == "notifications" || n == super::logs::ARCHIVES)
            || regular && path.extension().is_some_and(|ext| ext == "log")
        {
            "logs"
        } else if self.roots.managed.as_deref() == Some(root) && managed_path(path, root) {
            "tools"
        } else {
            "other"
        }
    }
}

fn managed_path(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root)
        .ok()
        .and_then(|p| p.components().next())
        .and_then(|component| component.as_os_str().to_str())
        .is_some_and(|name| {
            matches!(
                name,
                "dictation"
                    | "cbm-artifacts"
                    | "cbm-locks"
                    | "cbm-services"
                    | "runners"
                    | "artifacts"
                    | "operations"
                    | "invocations"
                    | "staging"
                    | "locks"
                    | "agy-members"
            )
        })
}

pub(super) fn measure(roots: &Roots) -> Footprint {
    let state = roots.state();
    let managed = roots.managed.as_deref();
    let active: Vec<_> = state.into_iter().chain(managed).collect();
    let legacy: Vec<_> = roots
        .legacy
        .iter()
        .map(PathBuf::as_path)
        .filter(|p| !active.iter().any(|a| a.starts_with(p)))
        .collect();
    let mut walk = Walk {
        roots,
        seen: HashSet::new(),
        visits: 0,
        started: Instant::now(),
        result: Default::default(),
    };
    // A dedicated nested managed root has priority over its state ancestor.
    // Walking state first otherwise keeps SQLite files under database categories.
    if let Some(state) = state {
        let mut excluded = legacy.clone();
        excluded.extend(managed.filter(|m| *m != state && m.starts_with(state)));
        walk.root(state, RootKind::State, &excluded);
    }
    if let Some(managed) = managed.filter(|m| Some(*m) != state) {
        walk.root(managed, RootKind::Managed, &legacy);
    }
    for path in legacy {
        if !active.iter().any(|a| path.starts_with(a)) {
            walk.root(path, RootKind::Legacy, &[]);
        }
    }
    walk.result.original_stamps.sort_by(|a, b| a.0.cmp(&b.0));
    walk.result
}
