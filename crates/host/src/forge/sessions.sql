-- Install with the first bound session. Ordinary Deck stores do not need
-- the binding indexes or the triggers on the session and receipt write paths.
CREATE TABLE IF NOT EXISTS forge_sessions(
    session TEXT PRIMARY KEY, parent TEXT NOT NULL, parent_identity TEXT NOT NULL,
    work TEXT NOT NULL, execution TEXT NOT NULL UNIQUE,
    profile TEXT NOT NULL, profile_revision INTEGER NOT NULL, policy_revision INTEGER NOT NULL,
    path TEXT NOT NULL, root_inode TEXT NOT NULL, common_path TEXT NOT NULL, common_inode TEXT NOT NULL,
    branch TEXT NOT NULL, base TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(typeof(revision)='integer' AND revision>0),
    UNIQUE(parent,work)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS forge_operation_session ON forge_operations(session);
-- Keep removal evidence even if the ordinary ID is later reused.
CREATE TRIGGER IF NOT EXISTS forge_removed AFTER DELETE ON sessions BEGIN
    UPDATE forge_operations SET removed=1 WHERE session=old.id;
    DELETE FROM forge_sessions WHERE session=old.id;
END;
CREATE TRIGGER IF NOT EXISTS forge_contract AFTER UPDATE OF body ON sessions
WHEN json_valid(new.body) AND json_valid(old.body)
 AND EXISTS(SELECT 1 FROM forge_sessions WHERE session=new.id)
 AND json_extract(old.body,'$.contract') IS NOT json_extract(new.body,'$.contract')
BEGIN
    UPDATE forge_sessions SET revision=revision+1 WHERE session=new.id;
END;
CREATE TRIGGER IF NOT EXISTS forge_policy AFTER UPDATE ON forge_authorizations BEGIN
    UPDATE forge_sessions SET revision=revision+1 WHERE parent=new.project;
END;
CREATE TRIGGER IF NOT EXISTS forge_policy_removed AFTER DELETE ON forge_authorizations BEGIN
    UPDATE forge_sessions SET revision=revision+1 WHERE parent=old.project;
END;
CREATE TRIGGER IF NOT EXISTS forge_trust AFTER UPDATE OF trusted ON projects
WHEN old.trusted IS NOT new.trusted BEGIN
    UPDATE forge_sessions SET revision=revision+1 WHERE parent=new.id OR execution=new.id;
END;
-- Session grants are delivered decisions, not fields on the contract.
CREATE TRIGGER IF NOT EXISTS forge_grants AFTER UPDATE OF body ON receipts
WHEN json_valid(new.body) AND json_valid(old.body)
 AND EXISTS(SELECT 1 FROM forge_sessions WHERE session=json_extract(new.body,'$.session'))
 AND (SELECT json_group_array(json_array(value,json_extract(old.body,'$.cancel_requested'))) FROM json_each(old.body,'$.decisions')
      WHERE json_extract(value,'$.resolution.response.type')='allow_session')
 IS NOT (SELECT json_group_array(json_array(value,json_extract(new.body,'$.cancel_requested'))) FROM json_each(new.body,'$.decisions')
      WHERE json_extract(value,'$.resolution.response.type')='allow_session')
BEGIN
    UPDATE forge_sessions SET revision=revision+1 WHERE session=json_extract(new.body,'$.session');
END;

-- A user can settle a decision while a correction is being prepared. Even
-- after the blocker disappears, its pre-decision revision must stay stale.
CREATE TRIGGER IF NOT EXISTS forge_decision_insert AFTER INSERT ON session_decisions BEGIN
    UPDATE forge_sessions SET revision=revision+1 WHERE session=new.session;
END;
CREATE TRIGGER IF NOT EXISTS forge_decision_update AFTER UPDATE OF body ON session_decisions
WHEN old.body IS NOT new.body BEGIN
    UPDATE forge_sessions SET revision=revision+1 WHERE session=new.session;
END;
