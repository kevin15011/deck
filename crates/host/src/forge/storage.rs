//! The marker is published before SQLite commits. A crash in between is
//! indistinguishable from restoring yesterday's database over today's.
use crate::{Store, web_identity};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Path};

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) struct Marker {
    pub host: String,
    counter: i64,
    project: String,
    key: String,
    digest: String,
    #[serde(default)]
    send: bool,
    pub uncertain: bool,
}

fn file(db: &Connection) -> Result<Option<(File, String)>, &'static str> {
    let path = Path::new(db.path().ok_or("STORAGE")?);
    if path.as_os_str().is_empty() {
        return Ok(None);
    }
    let dir = File::open(path.parent().ok_or("STORAGE")?).map_err(|_| "STORAGE")?;
    let name = path.file_name().and_then(|s| s.to_str()).ok_or("STORAGE")?;
    Ok(Some((dir, format!(".{name}.forge"))))
}

fn read(dir: &File, name: &str) -> Option<Marker> {
    let f = web_identity::open_at(dir, name, false).ok()?;
    let meta = f.metadata().ok()?;
    if meta.nlink() != 1 || meta.len() > 4096 {
        return None;
    }
    serde_json::from_reader(f.take(4096)).ok()
}

impl Marker {
    fn database(db: &Connection) -> Result<Option<Self>, &'static str> {
        db.query_row(
            "SELECT value FROM meta WHERE key='forge_incarnation'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|_| "STORAGE")
        .map(|s| s.and_then(|s| serde_json::from_str(&s).ok()))
    }

    fn write(&self, db: &Connection) -> Result<(), &'static str> {
        let body = serde_json::to_string(self).map_err(|_| "STORAGE")?;
        if let Some((dir, name)) = file(db)? {
            web_identity::atomic(&dir, &name, body.as_bytes()).map_err(|_| "STORAGE")?;
        }
        db.execute(
            "INSERT OR REPLACE INTO meta VALUES('forge_incarnation',?1)",
            [body],
        )
        .map_err(|_| "STORAGE")?;
        Ok(())
    }

    pub fn current(db: &Connection) -> Result<Self, &'static str> {
        let marker = Self::database(db)?.ok_or("STORAGE")?;
        if let Some((dir, name)) = file(db)?
            && read(&dir, &name).as_ref() != Some(&marker)
        {
            return Err("UNKNOWN_OUTCOME");
        }
        Ok(marker)
    }

    pub fn reauthorize(mut self, db: &Connection) -> Result<(), &'static str> {
        if !self.uncertain {
            return Err("STALE");
        }
        self.host = uuid::Uuid::new_v4().to_string();
        self.uncertain = false;
        self.write(db)
    }

    pub fn advance(
        mut self,
        db: &Connection,
        project: &str,
        key: &str,
        digest: &str,
        send: bool,
    ) -> Result<(), &'static str> {
        self.counter = self.counter.checked_add(1).ok_or("STORAGE")?;
        self.project = project.into();
        self.key = key.into();
        self.digest = digest.into();
        self.send = send;
        self.write(db)
    }
}

impl Store {
    // Ordinary Deck stores need only the incarnation in meta. Provision the
    // authorization and receipt tables at opt-in, never during read-only status.
    pub(super) fn provision_forge(&self) -> Result<(), String> {
        self.conn
            .execute_batch(include_str!("storage.sql"))
            .map_err(|_| "Cannot initialize Forge operations".into())
    }

    pub(crate) fn init_forge_operations(&self) -> Result<(), String> {
        let db = &self.conn;
        let installed = Self::schema_revision(db)? >= 3;
        if !installed {
            db.execute("UPDATE meta SET value='3' WHERE key='schema_revision'", [])
                .map_err(|_| "Cannot publish Forge revision")?;
        }
        let old = Marker::database(db)?;
        let disk = file(db)?.and_then(|(dir, name)| read(&dir, &name));
        let provisioned=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='forge_operations')",[],|r|r.get::<_,bool>(0)).map_err(|_|"Cannot inspect Forge schema")?;
        // Install new fences on existing 10A bindings as well as first creation.
        if provisioned
            && db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='forge_sessions')",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(|_| "Cannot inspect Forge bindings")?
        {
            db.execute_batch(include_str!("sessions.sql"))
                .map_err(|_| "Cannot upgrade Forge bindings")?;
        }
        let count: i64 = if !provisioned {
            0
        } else {
            db.query_row(
                "SELECT count(*) FROM forge_operations WHERE session IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .map_err(|_| "Cannot inspect operations")?
        };
        if let Some(m) = &old
            && old == disk
            && m.counter == count
        {
            return Ok(());
        }
        // Preserve the fence even after another restart. The previous host's
        // authorization cannot admit fresh work under the new identity.
        if let Some(m) = &disk
            && !m.key.is_empty()
        {
            self.provision_forge()?;
            db.execute(
                "INSERT OR IGNORE INTO forge_operations(project,key,operation,digest,removed)
                 VALUES(?1,?2,?3,?4,1)",
                params![
                    m.project,
                    m.key,
                    if m.send {
                        "session.send"
                    } else {
                        "session.create"
                    },
                    m.digest
                ],
            )
            .map_err(|_| "Cannot fence uncertain operation")?;
        }
        let marker = Marker {
            host: uuid::Uuid::new_v4().to_string(),
            counter: count,
            project: String::new(),
            key: String::new(),
            digest: String::new(),
            send: false,
            uncertain: installed || old.is_some() || disk.is_some() || count != 0,
        };
        // A read-only or damaged marker directory must not disable ordinary Deck.
        if marker.write(db).is_err() {
            db.execute("DELETE FROM meta WHERE key='forge_incarnation'", [])
                .map_err(|_| "Cannot disable Forge")?;
        }
        Ok(())
    }
}
