//! Read-only input adapters for explicit migration. No original lease is taken.
use super::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

pub(crate) use super::root as private_root;

pub(crate) fn validate_source_root(dir: &File) -> Result<()> {
    check_access(dir, true, 0o022)
}

pub(crate) fn source_root(path: &FsPath) -> Result<File> {
    let dir = open_root(path)?;
    validate_source_root(&dir)?;
    Ok(dir)
}

pub(crate) fn reader(root: PathBuf) -> Reader {
    Reader {
        root: Some(root),
        migration_source: true,
        ..Reader::default()
    }
}

pub(crate) fn session_order(reader: &Reader, id: &str) -> Result<String> {
    Ok(reader.metadata(id)?.1["createdAt"]
        .as_str()
        .unwrap_or("")
        .to_owned())
}

fn db_error(e: rusqlite::Error) -> String {
    error(&format!("adoption input: {e}"))
}

pub(crate) fn optional_entry(dir: &File, name: &str) -> Result<bool> {
    match std::fs::symlink_metadata(format!("/proc/self/fd/{}/{name}", dir.as_raw_fd())) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(error("cannot inspect source entry")),
    }
}

pub(crate) fn source_file(dir: &File, path: &FsPath) -> Result<File> {
    let mut parts = path.components().peekable();
    let mut parent = dir
        .try_clone()
        .map_err(|_| error("cannot pin source root"))?;
    while let Some(Component::Normal(name)) = parts.next() {
        let name = name
            .to_str()
            .ok_or_else(|| error("non-UTF-8 source reference"))?;
        if parts.peek().is_none() {
            return crate::web_identity::open_at(&parent, name, false)
                .map_err(|_| error("missing or unsafe referenced file"));
        }
        parent = crate::web_identity::open_at(&parent, name, true)
            .map_err(|_| error("missing or unsafe source directory"))?;
    }
    Err(error("invalid relative source path"))
}

pub(crate) fn bounded(mut file: File, max: usize) -> Result<Vec<u8>> {
    bytes(&mut file, max)
}

pub(crate) fn image(
    reader: &Reader,
    session: &str,
    id: &str,
    reference: &Value,
) -> Result<Vec<u8>> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err(error("invalid referenced image ID"));
    }
    let (dir, _) = reader.metadata(session)?;
    let dir = at(&dir, "attachments", true)?;
    read_image(&dir, id, reference).map(|(_, bytes)| bytes)
}

pub(crate) fn session_ids(reader: &Reader) -> Result<Vec<String>> {
    let dir = reader.source()?;
    if !optional_entry(&dir, "sessions")? {
        return Ok(Vec::new());
    }
    Ok(names(&at(&dir, "sessions", true)?, 100_000)?
        .into_iter()
        .filter(|id| safe(id))
        .collect())
}

/// Make an isolated SQLite snapshot from bounded, private descriptor reads. Copy
/// the WAL too, with a before/after fence on both files. SQLite supplies its own
/// checksum/recovery before the snapshot is opened as a query-only connection.
pub(crate) fn adopted_db(destination: &FsPath) -> Result<Option<adoption::Database>> {
    let dir = root(destination)?;
    let database = "original-history.db";
    if !optional_entry(&dir, database)? {
        return Ok(None);
    }
    let (conn, temp) = sqlite_snapshot(&dir, database)?;
    Ok(Some(adoption::Database {
        conn: Box::new(conn),
        _snapshot_dir: Some(temp),
    }))
}

/// Let SQLite recover its own journals inside private temporary storage.
pub(crate) fn sqlite_snapshot(
    dir: &File,
    database: &str,
) -> Result<(Connection, tempfile::TempDir)> {
    let sidecars = [format!("{database}-wal"), format!("{database}-journal")];
    let mut names = vec![database];
    for sidecar in &sidecars {
        if optional_entry(dir, sidecar)? {
            names.push(sidecar);
        }
    }
    let temp = tempfile::tempdir().map_err(|_| error("cannot stage SQLite input"))?;
    let mut inputs = Vec::new();
    let mut total = 0u64;
    for name in &names {
        let source = at(dir, name, false)?;
        let before = stamp(&source)?;
        total = total.saturating_add(before.2);
        if total > MAX_BYTES {
            return Err(error("SQLite input exceeds size bound"));
        }
        let mut copy = std::fs::File::create(temp.path().join(name))
            .map_err(|_| error("cannot stage SQLite input"))?;
        let copied = std::io::copy(&mut (&source).take(before.2 + 1), &mut copy)
            .map_err(|_| error("cannot read SQLite input"))?;
        if copied != before.2 {
            return Err(error("SQLite input changed"));
        }
        inputs.push((name, source, before));
    }
    for (name, source, before) in inputs {
        if stamp(&source)? != before || stamp(&at(dir, name, false)?)? != before {
            return Err(error("SQLite input changed"));
        }
    }
    for sidecar in &sidecars {
        if optional_entry(dir, sidecar)? != names.contains(&sidecar.as_str()) {
            return Err(error("SQLite sidecar changed"));
        }
    }
    let conn = Connection::open_with_flags(
        temp.path().join(database),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(db_error)?;
    conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(db_error)?;
    let integrity: String = conn
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(db_error)?;
    if integrity != "ok" {
        return Err(error("corrupt SQLite input"));
    }
    Ok((conn, temp))
}

pub(crate) fn adopted_ids(db: &adoption::Database, source: &str) -> Result<Vec<String>> {
    let identity: String = db
        .conn
        .query_row(
            "SELECT body FROM adoption_meta WHERE key='source'",
            [],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if identity != source {
        return Err(error("adoption database belongs to another source"));
    }
    let mut stmt = db
        .conn
        .prepare("SELECT id FROM original_sessions WHERE ready=1 ORDER BY id LIMIT 100001")
        .map_err(db_error)?;
    let ids = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(db_error)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db_error)?;
    if ids.len() > 100_000 || ids.iter().any(|id| !safe(id)) {
        return Err(error("invalid adopted session identities"));
    }
    Ok(ids)
}

type Header = (String, String, String, usize, u64);

pub(crate) enum SessionInput<'a> {
    Logs {
        snapshot: Box<Snapshot>,
        fingerprint: String,
    },
    Adopted {
        db: &'a adoption::Database,
        id: String,
        header: Header,
    },
}
impl<'a> SessionInput<'a> {
    pub(crate) fn logs(reader: &Reader, id: &str) -> Result<Self> {
        let stamp = reader.summary_stamp(id)?;
        let snapshot = Box::new(reader.capture(id)?);
        if stamp != reader.summary_stamp(id)? {
            return Err(error("session changed during capture"));
        }
        Ok(Self::Logs {
            snapshot,
            fingerprint: crate::tasks::digest(stamp.as_bytes()),
        })
    }
    pub(crate) fn adopted(db: &'a adoption::Database, id: &str) -> Result<Self> {
        let header: Header = db
            .conn
            .query_row(
                "SELECT fingerprint,metadata,summary,
                (SELECT coalesce(max(seq),0) FROM original_events WHERE session=?1),
                (SELECT coalesce(sum(length(raw)),0) FROM original_events WHERE session=?1)
             FROM original_sessions WHERE id=?1 AND ready=1
               AND length(metadata)<=?2 AND length(summary)<=?2",
                params![id, MAX_LINE],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .map_err(db_error)?;
        if header.3 > MAX_EVENTS || header.4 > MAX_BYTES || !crate::web_identity::hex(&header.0) {
            return Err(error("invalid adopted session bounds or fingerprint"));
        }
        Ok(Self::Adopted {
            db,
            id: id.into(),
            header,
        })
    }
    pub(crate) fn head(&self) -> Result<(Value, Value, &str, usize, Option<&str>)> {
        match self {
            Self::Logs {
                snapshot,
                fingerprint,
            } => Ok((
                snapshot.metadata.clone(),
                snapshot.summary.clone(),
                fingerprint,
                snapshot.records.len(),
                snapshot.issue.as_deref(),
            )),
            Self::Adopted {
                header: (fp, meta, summary, count, _),
                ..
            } => Ok((
                serde_json::from_str(meta).map_err(|_| error("invalid adopted metadata"))?,
                serde_json::from_str(summary).map_err(|_| error("invalid adopted summary"))?,
                fp,
                *count,
                None,
            )),
        }
    }
    pub(crate) fn raw(&self, seq: usize) -> Result<Vec<u8>> {
        match self {
            Self::Logs {snapshot,..} => snapshot.raw_line(seq),
            Self::Adopted {db,id,..} => db.conn.query_row(
                "SELECT raw FROM original_events WHERE session=?1 AND seq=?2 AND length(raw)<=?3",
                params![id,seq as i64,MAX_LINE], |r|r.get(0),
            ).optional().map_err(db_error)?.ok_or_else(||error("missing or oversized adopted event")),
        }
    }
    pub(crate) fn messages(
        &self,
        mut visit: impl FnMut(usize, &str, bool, Value) -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Logs { snapshot, .. } => snapshot.chat.visit(snapshot, visit),
            Self::Adopted { db, id, header } => {
                let mut stmt = db
                    .conn
                    .prepare(
                        "SELECT id,task,lead,CASE WHEN length(body)<=?2 THEN body END
                     FROM original_messages WHERE session=?1 ORDER BY id",
                    )
                    .map_err(db_error)?;
                let mut rows = stmt.query(params![id, MAX_LINE]).map_err(db_error)?;
                while let Some(row) = rows.next().map_err(db_error)? {
                    let seq: usize = row.get(0).map_err(db_error)?;
                    let body: String = row.get(3).map_err(db_error)?;
                    let body: Value = serde_json::from_str(&body)
                        .map_err(|_| error("invalid adopted message"))?;
                    if seq == 0 || seq > header.3 || body["historyId"].as_u64() != Some(seq as u64)
                    {
                        return Err(error("invalid adopted message identity"));
                    }
                    visit(
                        seq,
                        &row.get::<_, String>(1).map_err(db_error)?,
                        row.get(2).map_err(db_error)?,
                        body,
                    )?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct PassiveRecovery(super::recovery::Recovery);
impl PassiveRecovery {
    pub(crate) fn observe(&mut self, value: &Value) -> Result<()> {
        self.0.observe(value)
    }
    pub(crate) fn finish(self) -> Value {
        self.0.imported()
    }
}
