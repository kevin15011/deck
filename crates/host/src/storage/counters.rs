//! Transactional content accounting. The only per-row state during indexing is
//! the original row itself. Each table has an inclusive interval of uncounted
//! rowids; triggers account for rows outside that interval, and a batch moves
//! the interval in the same transaction as its counter changes.
use rusqlite::{Connection, Result, TransactionBehavior, params};
use serde::Serialize;
use std::sync::LazyLock;

const BATCH: i64 = 64;
const SHARED: &str = "''";
const SESSION: &str = "r.session";
const BODY_SESSION: &str = "CASE WHEN json_valid(r.body) THEN json_extract(r.body,'$.session') END";
const RECEIPT_SESSION: &str = "CASE WHEN json_valid((SELECT body FROM receipts WHERE id=r.root)) THEN json_extract((SELECT body FROM receipts WHERE id=r.root),'$.session') END";
const SNAPSHOT_SESSION: &str = "CASE WHEN json_valid(r.body) AND json_valid((SELECT body FROM receipts WHERE id=json_extract(r.body,'$.root'))) THEN json_extract((SELECT body FROM receipts WHERE id=json_extract(r.body,'$.root')),'$.session') END";

struct Source {
    table: &'static str,
    category: &'static str,
    owner: &'static str,
    text: &'static str,
    blobs: &'static str,
}

const SOURCES: &[Source] = &[
    source("sessions", "chats", "r.id", "id body", ""),
    source("receipts", "chats", BODY_SESSION, "id body", ""),
    source(
        "session_events",
        "chats",
        SESSION,
        "session task attempt kind body",
        "",
    ),
    source(
        "activity_steps",
        "chats",
        SESSION,
        "session command task attempt item body output",
        "",
    ),
    source("tasks", "chats", BODY_SESSION, "id body", ""),
    source(
        "task_calls",
        "chats",
        RECEIPT_SESSION,
        "root call payload result",
        "",
    ),
    source(
        "read_snapshots",
        "chats",
        SNAPSHOT_SESSION,
        "id attempt call body",
        "",
    ),
    source(
        "snapshot_views",
        "chats",
        "CASE WHEN json_valid((SELECT body FROM receipts WHERE id=(SELECT CASE WHEN json_valid(body) THEN json_extract(body,'$.root') END FROM read_snapshots WHERE id=r.id))) THEN json_extract((SELECT body FROM receipts WHERE id=(SELECT CASE WHEN json_valid(body) THEN json_extract(body,'$.root') END FROM read_snapshots WHERE id=r.id)),'$.session') END",
        "id body",
        "",
    ),
    source(
        "snapshot_accesses",
        "chats",
        "CASE WHEN json_valid(r.body) AND json_valid((SELECT body FROM receipts WHERE id=(SELECT CASE WHEN json_valid(body) THEN json_extract(body,'$.root') END FROM read_snapshots WHERE id=json_extract(r.body,'$.snapshot')))) THEN json_extract((SELECT body FROM receipts WHERE id=(SELECT CASE WHEN json_valid(body) THEN json_extract(body,'$.root') END FROM read_snapshots WHERE id=json_extract(r.body,'$.snapshot'))),'$.session') END",
        "id body",
        "",
    ),
    source(
        "decision_replies",
        "chats",
        SESSION,
        "session prompt decision",
        "",
    ),
    source("session_decisions", "chats", SESSION, "session id body", ""),
    source(
        "decision_commands",
        "chats",
        SESSION,
        "session id fingerprint result",
        "",
    ),
    source(
        "permission_rejections",
        "chats",
        "CASE WHEN json_valid(r.submission) THEN json_extract(r.submission,'$.session') END",
        "command_id decision_id submission",
        "",
    ),
    source(
        "recovered_steering_queue",
        "chats",
        "CASE WHEN json_valid((SELECT body FROM receipts WHERE id=r.id)) THEN json_extract((SELECT body FROM receipts WHERE id=r.id),'$.session') END",
        "id before_id",
        "",
    ),
    source("session_epochs", "chats", SESSION, "session body", ""),
    source("session_selections", "chats", SESSION, "session body", ""),
    source(
        "images",
        "attachments",
        SESSION,
        "id session upload metadata",
        "bytes",
    ),
    source(
        "image_cancellations",
        "attachments",
        SESSION,
        "session upload",
        "",
    ),
    source(
        "imported_reports",
        "imported",
        SESSION,
        "session id name digest",
        "bytes",
    ),
    source(
        "original_sessions",
        "imported",
        "r.id",
        "id project created fingerprint metadata summary",
        "",
    ),
    source(
        "original_events",
        "imported",
        SESSION,
        "session task kind",
        "raw",
    ),
    source(
        "original_messages",
        "imported",
        SESSION,
        "session task body",
        "",
    ),
    source("original_recovery", "imported", SESSION, "session body", ""),
    source(
        "original_task_views",
        "imported",
        SESSION,
        "session id body",
        "",
    ),
    source("original_task_versions", "imported", SESSION, "session", ""),
    source("adoption_meta", "imported", SHARED, "key body", ""),
    source("cbm_plan_sources", "tools", SHARED, "id body", ""),
    source("cbm_plans", "tools", SHARED, "id body", ""),
    source("cbm_plan_receipts", "tools", SHARED, "id body", ""),
    source("cbm_operations", "tools", SHARED, "id plan body", ""),
    source("cbm_queries", "tools", SHARED, "task attempt call body", ""),
    source(
        "cbm_automatic_services",
        "tools",
        SHARED,
        "service project",
        "",
    ),
    source(
        "cbm_retired_services",
        "tools",
        SHARED,
        "service project",
        "",
    ),
    source("meta", "other", SHARED, "key value", ""),
    source("projects", "other", SHARED, "id body", ""),
    source("definitions", "other", SHARED, "digest body", ""),
    source("configurations", "other", SHARED, "body", ""),
    source("configuration_plans", "other", SHARED, "id body", ""),
    source("management_operations", "other", SHARED, "id plan body", ""),
    source("runner_plans", "other", SHARED, "id body", ""),
    source("runner_operations", "other", SHARED, "id body", ""),
    source("changes", "other", SHARED, "id body", ""),
    source("diagnostics", "other", SHARED, "id code", ""),
    source(
        "migration_items",
        "other",
        SHARED,
        "job kind source_id destination status issue detail",
        "",
    ),
];

const fn source(
    table: &'static str,
    category: &'static str,
    owner: &'static str,
    text: &'static str,
    blobs: &'static str,
) -> Source {
    Source {
        table,
        category,
        owner,
        text,
        blobs,
    }
}

impl Source {
    fn bytes(&self, row: &str) -> String {
        self.text
            .split_ascii_whitespace()
            .map(|c| format!("coalesce(octet_length({row}.{c}),0)"))
            .chain(
                self.blobs
                    .split_ascii_whitespace()
                    .map(|c| format!("coalesce(length({row}.{c}),0)")),
            )
            .collect::<Vec<_>>()
            .join("+")
    }

    fn owner(&self, row: &str) -> String {
        format!(
            "coalesce({},'')",
            self.owner.replace("r.", &format!("{row}."))
        )
    }

    fn delta(&self, row: &str, sign: &str) -> String {
        let bytes = self.bytes(row);
        let category = self.category;
        let owner = self.owner(row);
        format!(
            "INSERT INTO storage_categories VALUES ('{category}',{sign}({bytes}))
             ON CONFLICT(category) DO UPDATE SET bytes=bytes+excluded.bytes;
             INSERT INTO storage_sessions(id,bytes) VALUES ({owner},{sign}({bytes}))
             ON CONFLICT(id) DO UPDATE SET bytes=bytes+excluded.bytes;"
        )
    }

    fn triggers(&self) -> String {
        let table = self.table;
        let when = |row: &str| {
            format!(
                "NOT EXISTS (SELECT 1 FROM storage_pending WHERE source='{table}'
             AND {row}.rowid BETWEEN next_row AND high_row)"
            )
        };
        // BEFORE UPDATE sees the previous ownership joins, AFTER UPDATE sees
        // the new values (including a changed rowid or session).
        let mut sql = String::new();
        for (event, timing, suffix, row, sign) in [
            ("INSERT", "AFTER", "insert", "new", "+"),
            ("DELETE", "BEFORE", "delete", "old", "-"),
            ("UPDATE", "BEFORE", "subtract", "old", "-"),
            ("UPDATE", "AFTER", "add", "new", "+"),
        ] {
            use std::fmt::Write as _;
            write!(
                sql,
                "CREATE TRIGGER storage_{table}_{suffix} {timing} {event} ON {table}
                 WHEN {} BEGIN {} END;",
                when(row),
                self.delta(row, sign)
            )
            .unwrap();
        }
        sql
    }
}

const SCHEMA: &str = "
    CREATE TABLE storage_pending(source TEXT PRIMARY KEY, next_row INTEGER NOT NULL, high_row INTEGER NOT NULL);
    CREATE TABLE storage_categories(category TEXT PRIMARY KEY, bytes INTEGER NOT NULL);
    CREATE TABLE storage_sessions(id TEXT PRIMARY KEY, project TEXT NOT NULL DEFAULT '', bytes INTEGER NOT NULL);
    CREATE TABLE storage_projects(id TEXT PRIMARY KEY, bytes INTEGER NOT NULL);
    CREATE INDEX storage_session_rank ON storage_sessions(bytes DESC,id) WHERE id <> '' AND bytes > 0;
    CREATE INDEX storage_project_rank ON storage_projects(bytes DESC,id) WHERE id <> '' AND bytes > 0;

    CREATE TRIGGER storage_project_insert AFTER INSERT ON storage_sessions
    WHEN new.bytes <> 0 BEGIN
        INSERT INTO storage_projects VALUES (new.project,new.bytes)
        ON CONFLICT(id) DO UPDATE SET bytes=bytes+excluded.bytes;
    END;
    CREATE TRIGGER storage_project_delta AFTER UPDATE ON storage_sessions
    WHEN new.project = old.project AND new.bytes <> old.bytes BEGIN
        INSERT INTO storage_projects VALUES (new.project,new.bytes-old.bytes)
        ON CONFLICT(id) DO UPDATE SET bytes=bytes+excluded.bytes;
        DELETE FROM storage_projects WHERE id=new.project AND bytes=0;
    END;
    CREATE TRIGGER storage_project_move AFTER UPDATE ON storage_sessions
    WHEN new.project <> old.project AND (new.bytes <> 0 OR old.bytes <> 0) BEGIN
        UPDATE storage_projects SET bytes=bytes-old.bytes WHERE id=old.project;
        DELETE FROM storage_projects WHERE id=old.project AND bytes=0;
        INSERT INTO storage_projects SELECT new.project,new.bytes WHERE new.bytes <> 0
        ON CONFLICT(id) DO UPDATE SET bytes=bytes+excluded.bytes;
    END;
    CREATE TRIGGER storage_session_prune AFTER UPDATE ON storage_sessions
    WHEN new.id <> '' AND new.project = '' AND new.bytes = 0 BEGIN
        DELETE FROM storage_sessions WHERE id=new.id;
    END;

    -- Project bindings are cheap to maintain independently of the content
    -- watermark. A session's current total follows its durable binding.
    CREATE TRIGGER storage_binding_insert AFTER INSERT ON sessions BEGIN
        INSERT INTO storage_sessions VALUES (new.id,coalesce(CASE WHEN json_valid(new.body) THEN json_extract(new.body,'$.project.id') END,''),0)
        ON CONFLICT(id) DO UPDATE SET project=excluded.project;
    END;
    CREATE TRIGGER storage_binding_update AFTER UPDATE ON sessions
    WHEN new.id IS NOT old.id OR (CASE WHEN json_valid(new.body) THEN json_extract(new.body,'$.project.id') END) IS NOT (CASE WHEN json_valid(old.body) THEN json_extract(old.body,'$.project.id') END)
    BEGIN
        UPDATE storage_sessions SET project='' WHERE id=old.id AND old.id <> new.id;
        INSERT INTO storage_sessions VALUES (new.id,coalesce(CASE WHEN json_valid(new.body) THEN json_extract(new.body,'$.project.id') END,''),0)
        ON CONFLICT(id) DO UPDATE SET project=excluded.project;
    END;
    CREATE TRIGGER storage_binding_delete AFTER DELETE ON sessions BEGIN
        UPDATE storage_sessions SET project='' WHERE id=old.id;
    END;
";

pub(crate) fn install(conn: &Connection) -> Result<()> {
    // Caller owns the schema transaction. The marker and all watermarks
    // become visible together, before any subsequent source writes.
    let installed: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='storage_pending')",
        [],
        |r| r.get(0),
    )?;
    if !installed {
        conn.execute_batch(SCHEMA)?;
        for s in SOURCES {
            let table = s.table;
            conn.execute(
                &format!(
                    "INSERT INTO storage_pending
                 SELECT ?1,lo,hi FROM (SELECT
                   (SELECT rowid FROM {table} ORDER BY rowid LIMIT 1) AS lo,
                   (SELECT rowid FROM {table} ORDER BY rowid DESC LIMIT 1) AS hi)
                 WHERE lo IS NOT NULL"
                ),
                [table],
            )?;
            conn.execute_batch(&s.triggers())?;
        }
    }
    Ok(())
}

pub(super) fn batch(conn: &mut Connection) -> Result<bool> {
    use rusqlite::OptionalExtension;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some((table, next, high)) = tx
        .query_row(
            "SELECT source,next_row,high_row FROM storage_pending ORDER BY source LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(false);
    };
    let source = SOURCES
        .iter()
        .find(|s| s.table == table)
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let last = tx.query_row(
        &format!(
            "SELECT max(rowid) FROM (SELECT rowid FROM {table}
         WHERE rowid BETWEEN ?1 AND ?2 ORDER BY rowid LIMIT ?3)"
        ),
        params![next, high, BATCH],
        |r| r.get::<_, Option<i64>>(0),
    )?;
    if let Some(last) = last {
        let bytes = source.bytes("r");
        let owner = source.owner("r");
        tx.execute(
            &format!(
                "INSERT INTO storage_categories SELECT ?3, coalesce(sum({bytes}),0) FROM {table} r
             WHERE r.rowid BETWEEN ?1 AND ?2
             ON CONFLICT(category) DO UPDATE SET bytes=bytes+excluded.bytes"
            ),
            params![next, last, source.category],
        )?;
        tx.execute(
            &format!(
                "INSERT INTO storage_sessions(id,bytes) SELECT {owner},sum({bytes}) FROM {table} r
             WHERE r.rowid BETWEEN ?1 AND ?2 GROUP BY 1
             ON CONFLICT(id) DO UPDATE SET bytes=bytes+excluded.bytes"
            ),
            params![next, last],
        )?;
        if table == "sessions" {
            tx.execute(
                "INSERT INTO storage_sessions SELECT id,coalesce(json_extract(body,'$.project.id'),''),0
                 FROM sessions WHERE rowid BETWEEN ?1 AND ?2
                 ON CONFLICT(id) DO UPDATE SET project=excluded.project", params![next,last]
            )?;
        }
    }
    if let Some(last) = last.filter(|last| *last < high) {
        tx.execute(
            "UPDATE storage_pending SET next_row=?2 WHERE source=?1",
            params![table, last + 1],
        )?;
    } else {
        tx.execute("DELETE FROM storage_pending WHERE source=?1", [table])?;
    }
    tx.commit()?;
    Ok(true)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Rank {
    id: String,
    name: Option<String>,
    project_id: Option<String>,
    stored_content_bytes: u64,
}

#[derive(Default)]
pub(super) struct Content {
    pub remaining_tables: u64,
    pub categories: std::collections::BTreeMap<String, u64>,
    pub unassigned_bytes: u64,
    pub projects: Vec<Rank>,
    pub sessions: Vec<Rank>,
}

pub(super) fn read(conn: &Connection) -> Result<Content> {
    let mut query = conn.prepare("SELECT category,bytes FROM storage_categories")?;
    let categories = query
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_>>()?;
    let mut projects = conn.prepare(
        "SELECT p.id,json_extract(s.body,'$.root'),NULL,p.bytes
         FROM (SELECT id,bytes FROM storage_projects WHERE id <> '' AND bytes > 0 ORDER BY bytes DESC,id LIMIT 10) p
         LEFT JOIN projects s ON s.id=p.id ORDER BY p.bytes DESC,p.id"
    )?;
    let mut sessions = conn.prepare(
        "SELECT p.id,json_extract(s.body,'$.title'),nullif(p.project,''),p.bytes
         FROM (SELECT id,project,bytes FROM storage_sessions WHERE id <> '' AND bytes > 0
               ORDER BY bytes DESC,id LIMIT 10) p
         LEFT JOIN sessions s ON s.id=p.id ORDER BY p.bytes DESC,p.id",
    )?;
    let rank = |r: &rusqlite::Row<'_>| {
        Ok(Rank {
            id: r.get(0)?,
            name: r.get(1)?,
            project_id: r.get(2)?,
            stored_content_bytes: r.get(3)?,
        })
    };
    Ok(Content {
        remaining_tables: conn
            .query_row("SELECT count(*) FROM storage_pending", [], |r| r.get(0))?,
        unassigned_bytes: conn.query_row(
            "SELECT coalesce((SELECT bytes FROM storage_projects WHERE id=''),0)",
            [],
            |r| r.get(0),
        )?,
        categories,
        projects: projects.query_map([], rank)?.collect::<Result<_>>()?,
        sessions: sessions.query_map([], rank)?.collect::<Result<_>>()?,
    })
}

pub(super) fn read_original(conn: &Connection) -> Result<u64> {
    static ORIGINAL: LazyLock<String> = LazyLock::new(|| {
        SOURCES
            .iter()
            .filter(|s| s.table.starts_with("original_") || s.table == "adoption_meta")
            .map(|s| {
                format!(
                    "(SELECT coalesce(sum({}),0) FROM {} r)",
                    s.bytes("r"),
                    s.table
                )
            })
            .collect::<Vec<_>>()
            .join("+")
    });
    conn.query_row(&format!("SELECT {}", &*ORIGINAL), [], |r| r.get(0))
}
