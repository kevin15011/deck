//! Versioned migration state in the same database as imported chat projections.
use crate::Store;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeSet;

const VERSION: i64 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Continuation {
    Native,
    HistoryRecap,
    ReadOnlyMissingProject,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub kind: String,
    pub source_id: String,
    pub destination: Option<String>,
    pub status: String,
    pub issue: Option<String>,
    pub detail: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct Job {
    pub id: String,
    pub revision: u64,
    pub version: u32,
    pub status: String,
    pub items: Vec<Item>,
}

impl Item {
    pub(super) fn belongs_to_sessions(&self, ids: &BTreeSet<String>) -> bool {
        let session = match self.kind.as_str() {
            "session" => Some(self.source_id.as_str()),
            "image" | "report" => self.source_id.split_once('/').map(|(id, _)| id),
            _ => None,
        };
        session.is_some_and(|id| ids.contains(id))
    }
}

impl Job {
    pub(super) fn exclude_sessions(&mut self, skipped: &BTreeSet<String>) {
        self.items
            .retain(|item| item.status != "removed" && !item.belongs_to_sessions(skipped));
    }
}

pub(super) fn sql(error: rusqlite::Error) -> String {
    format!("Migration database: {error}")
}

impl Store {
    pub(crate) fn init_migration(&self) -> Result<(), String> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS migration_jobs (
                id TEXT PRIMARY KEY, version INTEGER NOT NULL, revision INTEGER NOT NULL,
                status TEXT NOT NULL CHECK(status IN ('staged','committed','verified','removed')));
             CREATE TABLE IF NOT EXISTS migration_items (
                job TEXT NOT NULL REFERENCES migration_jobs(id), kind TEXT NOT NULL, source_id TEXT NOT NULL,
                destination TEXT, status TEXT NOT NULL CHECK(status IN ('staged','committed','verified','removed')),
                issue TEXT, detail TEXT NOT NULL CHECK(json_valid(detail)),
                PRIMARY KEY(job,kind,source_id));
             CREATE INDEX IF NOT EXISTS migration_dest ON migration_items(kind,destination);
             CREATE TABLE IF NOT EXISTS imported_reports (
                session TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL,
                digest TEXT NOT NULL, bytes BLOB NOT NULL, PRIMARY KEY(session,id));",
        ).map_err(sql)?;
        super::cleanup::init(self)?;
        crate::history::adoption::init_projection(&self.conn)
    }

    pub fn migration_job(&self, id: &str) -> Result<Job, String> {
        let (version, revision, status) = self
            .conn
            .query_row(
                "SELECT version,revision,status FROM migration_jobs WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(sql)?;
        let mut statement = self
            .conn
            .prepare(
                "SELECT kind,source_id,destination,status,issue,detail FROM migration_items
             WHERE job=?1 ORDER BY kind,source_id",
            )
            .map_err(sql)?;
        let mut items = Vec::new();
        let mut rows = statement.query([id]).map_err(sql)?;
        while let Some(row) = rows.next().map_err(sql)? {
            items.push(Item {
                kind: row.get(0).map_err(sql)?,
                source_id: row.get(1).map_err(sql)?,
                destination: row.get(2).map_err(sql)?,
                status: row.get(3).map_err(sql)?,
                issue: row.get(4).map_err(sql)?,
                detail: serde_json::from_str(&row.get::<_, String>(5).map_err(sql)?)
                    .map_err(|_| "Invalid migration journal detail")?,
            });
        }
        Ok(Job {
            id: id.into(),
            version,
            status,
            revision,
            items,
        })
    }
}

pub(crate) fn purge_session_items(db: &Connection, id: &str) -> Result<(), String> {
    // Failed asset imports have no destination. Match their source session
    // within the same job before deleting its source-to-destination mapping.
    db.execute(
        "DELETE FROM migration_items AS asset
          WHERE asset.kind IN ('image','report')
            AND (json_extract(asset.detail,'$.session')=?1 OR EXISTS (
                SELECT 1 FROM migration_items AS mapping
                 WHERE mapping.kind='session' AND mapping.destination=?1
                   AND mapping.job=asset.job
                   AND mapping.source_id=substr(asset.source_id,1,instr(asset.source_id,'/')-1)
            ))",
        [id],
    )
    .map_err(sql)?;
    db.execute(
        "DELETE FROM migration_items WHERE kind='session' AND destination=?1",
        [id],
    )
    .map_err(sql)?;
    Ok(())
}

pub(super) fn begin(db: &Connection, id: &str) -> Result<(), String> {
    db.execute(
        "INSERT OR IGNORE INTO migration_jobs VALUES (?1,?2,0,'staged')",
        params![id, VERSION],
    )
    .map_err(sql)?;
    let (version, status): (i64, String) = db
        .query_row(
            "SELECT version,status FROM migration_jobs WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql)?;
    if version != VERSION || status == "removed" {
        return Err("Unsupported or removed migration job".into());
    }
    status_job(db, id, "staged")
}

pub(super) fn status_job(db: &Connection, job: &str, status: &str) -> Result<(), String> {
    db.execute(
        "UPDATE migration_jobs SET status=?2,revision=revision+1 WHERE id=?1",
        params![job, status],
    )
    .map_err(sql)?;
    Ok(())
}

// Cleanup relies on the recorded verification of the import at the point of
// handover. The user can modify or remove the imported data after that point.
pub(super) fn require_verified(
    store: &Store,
    job: &str,
    skipped: &BTreeSet<String>,
) -> Result<(), String> {
    let mut current = store.migration_job(job)?;
    current.exclude_sessions(skipped);
    if i64::from(current.version) != VERSION
        || current.status != "verified"
        || current
            .items
            .iter()
            .any(|item| item.status != "verified" || item.issue.is_some())
    {
        return Err("Missing verified import receipt; reclamation paused".into());
    }
    Ok(())
}

pub(super) fn mapping(
    db: &Connection,
    job: &str,
    kind: &str,
    source: &str,
) -> Result<Option<String>, String> {
    db.query_row(
        "SELECT destination FROM migration_items WHERE job=?1 AND kind=?2 AND source_id=?3",
        params![job, kind, source],
        |row| row.get(0),
    )
    .optional()
    .map_err(sql)
    .map(Option::flatten)
}

pub(super) fn item(
    db: &Connection,
    job: &str,
    kind: &str,
    source: &str,
    item: ItemUpdate<'_>,
) -> Result<(), String> {
    db.execute(
        "INSERT INTO migration_items VALUES (?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(job,kind,source_id) DO UPDATE SET
         destination=coalesce(excluded.destination,migration_items.destination),
         status=excluded.status,issue=excluded.issue,detail=CASE WHEN excluded.issue IS NOT NULL AND excluded.detail='null'
            THEN migration_items.detail ELSE excluded.detail END",
        params![job,kind,source,item.destination,item.status,item.issue,item.detail.to_string()],
    ).map_err(sql)?;
    Ok(())
}

pub(super) struct ItemUpdate<'a> {
    pub destination: Option<&'a str>,
    pub status: &'a str,
    pub issue: Option<&'a str>,
    pub detail: serde_json::Value,
}
