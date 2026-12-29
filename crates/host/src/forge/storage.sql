CREATE TABLE IF NOT EXISTS forge_authorizations(
    project TEXT PRIMARY KEY, identity TEXT NOT NULL, host TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision>0), enabled INTEGER NOT NULL,
    profile TEXT NOT NULL, profile_revision INTEGER NOT NULL,
    common_path TEXT NOT NULL, common_inode TEXT NOT NULL,
    config_digest TEXT NOT NULL, allow_create INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS forge_operations(
    project TEXT NOT NULL, key TEXT NOT NULL, operation TEXT NOT NULL, digest TEXT NOT NULL,
    session TEXT, receipt TEXT, removed INTEGER NOT NULL DEFAULT 0,
    CHECK(removed=1 OR (session IS NOT NULL AND receipt IS NOT NULL)),
    PRIMARY KEY(project,key)
) WITHOUT ROWID;

-- An unexpected loss of operation rows invalidates even a live connection.
CREATE TRIGGER IF NOT EXISTS forge_operation_loss AFTER DELETE ON forge_operations BEGIN
    DELETE FROM meta WHERE key='forge_incarnation';
END;
