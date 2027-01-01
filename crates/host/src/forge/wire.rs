//! Closed protocol 2 wire types.
use super::{Error, Result};
use serde::de::{self, DeserializeSeed, Visitor};
use serde_json::{Map, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX: usize = 1024 * 1024;

// serde_json::Value alone collapses duplicate keys. Check decoded names and
// depth before constructing each subtree, including unsupported call arguments.
#[derive(Clone, Copy)]
struct Level(u8);

impl<'de> DeserializeSeed<'de> for Level {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Level {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("bounded JSON")
    }
    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        if self.0 == 32 {
            return Err(de::Error::custom("depth"));
        }
        let mut obj = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if obj.len() == 256 || obj.contains_key(&key) {
                return Err(de::Error::custom("members"));
            }
            obj.insert(key, map.next_value_seed(Level(self.0 + 1))?);
        }
        Ok(Value::Object(obj))
    }
    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        if self.0 == 32 {
            return Err(de::Error::custom("depth"));
        }
        let mut items = vec![];
        while let Some(item) = seq.next_element_seed(Level(self.0 + 1))? {
            items.push(item)
        }
        Ok(Value::Array(items))
    }
    fn visit_i64<E>(self, n: i64) -> std::result::Result<Value, E> {
        Ok(n.into())
    }
    fn visit_u64<E: de::Error>(self, n: u64) -> std::result::Result<Value, E> {
        i64::try_from(n)
            .map(Value::from)
            .map_err(|_| E::custom("range"))
    }
    fn visit_bool<E>(self, b: bool) -> std::result::Result<Value, E> {
        Ok(b.into())
    }
    fn visit_str<E>(self, s: &str) -> std::result::Result<Value, E> {
        Ok(s.into())
    }
    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
}

pub(super) async fn read(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Value> {
    let mut line = vec![];
    reader
        .take((MAX + 1) as u64)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| Error::Crashed)?;
    if line.is_empty() {
        return Err(Error::Crashed);
    }
    if line.pop() != Some(b'\n') {
        return Err(Error::Invalid);
    }
    let mut d = serde_json::Deserializer::from_slice(&line);
    let value = Level(0).deserialize(&mut d).map_err(|_| Error::Invalid)?;
    d.end().map_err(|_| Error::Invalid)?;
    if !value.is_object() {
        return Err(Error::Invalid);
    }
    Ok(value)
}

pub(super) async fn send(writer: &mut (impl AsyncWrite + Unpin), value: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&value).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX {
        return Err(Error::Invalid);
    }
    bytes.push(b'\n');
    writer.write_all(&bytes).await.map_err(|_| Error::Crashed)
}

pub(super) fn id(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 128 && !s.contains('\0'))
}
pub(super) fn object(v: &Value, required: &[&str], optional: &[&str]) -> bool {
    v.as_object().is_some_and(|m| {
        required.iter().all(|k| m.contains_key(*k))
            && m.keys()
                .all(|k| required.contains(&k.as_str()) || optional.contains(&k.as_str()))
    })
}
fn uint(v: &Value) -> bool {
    v.as_u64().is_some() && v.is_i64()
}

pub(super) fn response(msg: &Value, expected: &str) -> Result<()> {
    if msg["v"] != 2 || msg["id"] != expected {
        return Err(Error::Invalid);
    }
    if msg["ok"] == true
        && object(msg, &["id", "v", "ok", "result"], &[])
        && msg["result"].is_object()
    {
        return Ok(());
    }
    let e = &msg["error"];
    if msg["ok"] != false
        || !object(msg, &["id", "v", "ok", "error"], &[])
        || !object(
            e,
            &["code", "message", "retryable", "outcome"],
            &["retryAfterMs"],
        )
        || !e["message"].is_string()
        || !e["retryable"].is_boolean()
        || !matches!(
            e["outcome"].as_str(),
            Some("applied" | "not_applied" | "unknown")
        )
        || !e.get("retryAfterMs").is_none_or(uint)
    {
        return Err(Error::Invalid);
    }
    Err(match e["code"].as_str() {
        Some("INVALID") => Error::Invalid,
        Some("UNKNOWN_OUTCOME") => Error::Unknown,
        Some("STALE") => Error::Stale,
        Some("CONFLICT") => Error::Conflict,
        Some("NOT_FOUND") => Error::NotFound,
        Some("GITHUB_REJECTED") => Error::GithubRejected,
        Some("UNAUTHORIZED") if e["message"] == "deck_host_changed" => Error::HostChanged,
        Some("UNAUTHORIZED") => Error::Unauthorized,
        Some("GITHUB_UNAVAILABLE") => Error::GithubUnavailable,
        Some("INCOMPATIBLE") => Error::Incompatible,
        Some("BUSY")
            if e["retryable"] == true
                && e["outcome"] == "not_applied"
                && e["retryAfterMs"].as_u64().is_some_and(|n| n > 0) =>
        {
            Error::Retry(e["retryAfterMs"].as_u64().unwrap())
        }
        Some(
            "DISABLED"
            | "PROFILE_UNAVAILABLE"
            | "APPROVAL_REQUIRED"
            | "RATE_LIMITED"
            | "STORAGE"
            | "UNSAFE"
            | "UNSUPPORTED",
        ) => Error::Unavailable,
        _ => Error::Invalid,
    })
}

pub(super) fn hello(v: &Value, nonce: &str) -> Result<()> {
    if !object(v, &["protocol", "version", "nonce", "features"], &[])
        || !id(&v["version"])
        || v["nonce"] != nonce
    {
        return Err(Error::Invalid);
    }
    let features = v["features"].as_array().ok_or(Error::Invalid)?;
    // Versions negotiate independently: require what Deck uses, tolerate newer names.
    if !features.iter().all(id) {
        return Err(Error::Invalid);
    }
    if v["protocol"] != 2 || !features.iter().any(|x| x == "status") {
        return Err(Error::Incompatible);
    }
    Ok(())
}

fn space(v: &Value) -> bool {
    object(v, &["total", "available"], &[]) && v["total"].is_i64() && v["available"].is_i64()
}
fn worktree(v: &Value) -> bool {
    object(
        v,
        &[
            "id",
            "path",
            "branch",
            "target",
            "state",
            "head",
            "target_oid",
            "ahead",
            "behind",
            "locked",
            "changes",
            "session",
            "pr",
        ],
        &[],
    ) && id(&v["id"])
        && id(&v["state"])
        && ["path", "branch", "target", "head", "target_oid"]
            .iter()
            .all(|k| v[*k].is_string())
        && uint(&v["ahead"])
        && uint(&v["behind"])
        && v["locked"].is_boolean()
        && v["changes"]
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string))
        && ["session", "pr"]
            .iter()
            .all(|k| v[*k].is_null() || id(&v[*k]))
}
pub(super) fn status(v: &Value) -> bool {
    let r = &v["resources"];
    object(
        v,
        &["health", "revision", "counts", "resources", "items"],
        &["nextCursor"],
    ) && v["health"] == "ok"
        && v["revision"].as_i64().is_some_and(|n| n > 0)
        && object(&v["counts"], &["worktrees"], &[])
        && uint(&v["counts"]["worktrees"])
        && object(r, &["taken", "busy", "memory", "disk"], &[])
        && r["taken"].is_i64()
        && r["busy"].is_i64()
        && space(&r["memory"])
        && space(&r["disk"])
        && v["items"]
            .as_array()
            .is_some_and(|a| a.len() <= 100 && a.iter().all(worktree))
        && v.get("nextCursor").is_none_or(id)
}

pub(super) fn run(v: &Value) -> bool {
    object(
        v,
        &[
            "runId",
            "coalesced",
            "partial",
            "examined",
            "approved",
            "assignedToViewer",
            "queued",
            "started",
            "blocked",
            "actions",
        ],
        &["nextWakeAt", "reason", "viewerLogin"],
    ) && id(&v["runId"])
        && v["coalesced"].is_boolean()
        && v["partial"].is_boolean()
        && [
            "examined",
            "approved",
            "assignedToViewer",
            "queued",
            "started",
            "blocked",
        ]
        .iter()
        .all(|k| uint(&v[*k]))
        && v.get("nextWakeAt")
            .is_none_or(|t| t.as_i64().is_some_and(|n| n > 0))
        && v.get("viewerLogin").is_none_or(id)
        && v["assignedToViewer"].as_u64() <= v["approved"].as_u64()
        && v.get("reason").is_none_or(id)
        && v["actions"].as_array().is_some_and(|a| {
            a.iter().all(|x| {
                object(x, &["issueId", "number", "reason"], &["workId", "detail"])
                    && (x["issueId"].is_null() || id(&x["issueId"]))
                    && (x["number"].is_null() || x["number"].as_i64().is_some_and(|n| n > 0))
                    && matches!(
                        x["reason"].as_str(),
                        Some(
                            "not_assigned"
                                | "started_elsewhere"
                                | "existing_branch"
                                | "claim_pending"
                                | "claim_outcome_unknown"
                                | "assignment_changed"
                                | "account_changed"
                                | "claim_lost"
                                | "claim_release_pending"
                                | "eligible"
                                | "repository_changed"
                                | "owner_changed"
                                | "label_changed"
                                | "issue_changed"
                                | "budget_exhausted"
                                | "legacy_id"
                                | "incomplete_evidence"
                                | "not_open"
                                | "label_missing"
                                | "label_removed"
                                | "missing_history"
                                | "ambiguous_history"
                                | "associated_pr"
                                | "review_mention"
                                | "existing_work"
                                | "existing_worktree"
                                | "attention"
                                | "deferred"
                                | "publishing"
                                | "monitoring"
                                | "ready"
                                | "fix_queued"
                                | "fixing"
                                | "closed"
                                | "merged"
                                | "disabled"
                                | "waiting"
                                | "capacity"
                                | "dependencies"
                                | "initial"
                                | "reserve"
                                | "fetch_target"
                                | "prepare_worktree"
                                | "recover_worktree"
                                | "session.create"
                                | "session.send"
                                | "operation.get"
                                | "observe_session"
                                | "refresh_binding"
                                | "push"
                                | "create_pr"
                                | "observe_pr"
                                | "feedback"
                                | "check_correction"
                                | "settle_git.fetch"
                                | "settle_git.push"
                                | "settle_github.pr.create"
                                | "validation_pending"
                        )
                    )
                    && x.get("workId").is_none_or(id)
                    && x.get("detail").is_none_or(Value::is_string)
            })
        })
}

fn positive(v: &Value) -> bool {
    v.as_i64().is_some_and(|n| n > 0)
}

fn pull_status(p: &Value) -> bool {
    object(
        p,
        &[
            "id",
            "number",
            "url",
            "state",
            "headOid",
            "target",
            "targetOid",
            "observedAt",
            "evidenceState",
            "pendingChecks",
            "failedChecks",
            "unresolvedThreads",
            "actionableFindings",
            "correctionCount",
            "correctionLimit",
        ],
        &["settlingUntil", "notifiedAt", "detail"],
    ) && id(&p["id"])
        && matches!(p["state"].as_str(), Some("OPEN" | "CLOSED" | "MERGED"))
        && matches!(
            p["evidenceState"].as_str(),
            Some("unknown" | "pending" | "failed" | "actionable" | "satisfied" | "incomplete")
        )
        && ["url", "headOid", "target", "targetOid"]
            .iter()
            .all(|k| p[*k].is_string())
        && ["number", "observedAt", "correctionLimit"]
            .iter()
            .all(|k| positive(&p[*k]))
        && [
            "pendingChecks",
            "failedChecks",
            "unresolvedThreads",
            "actionableFindings",
            "correctionCount",
        ]
        .iter()
        .all(|k| uint(&p[*k]))
        && ["settlingUntil", "notifiedAt"]
            .iter()
            .all(|k| p.get(*k).is_none_or(positive))
        && p.get("detail").is_none_or(Value::is_string)
}

pub(super) fn inspect(v: &Value, work: &Value) -> bool {
    object(
        v,
        &["worktree", "overlaps"],
        &[
            "pr",
            "reason",
            "conventions",
            "session",
            "heldRequest",
            "observedDigest",
        ],
    ) && worktree(&v["worktree"])
        && v["worktree"]["id"] == *work
        && v.get("pr").is_none_or(pull_status)
        && v.get("reason").is_none_or(Value::is_string)
        && v.get("observedDigest").is_none_or(|d| {
            d.as_str().is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        })
        && v["overlaps"].as_array().is_some_and(|a| {
            a.iter().all(|o| {
                object(o, &["path", "ids"], &[])
                    && o["path"].is_string()
                    && o["ids"].as_array().is_some_and(|ids| ids.iter().all(id))
            })
        })
        && v.get("conventions").is_none_or(|c| {
            object(c, &["branch", "commit", "prTitle", "prBody"], &[])
                && c.as_object().unwrap().values().all(Value::is_string)
        })
        && v.get("session").is_none_or(|s| {
            object(
                s,
                &[
                    "sessionId",
                    "commandId",
                    "contractRevision",
                    "state",
                    "stopped",
                ],
                &[],
            ) && id(&s["sessionId"])
                && (s["commandId"].is_null() || id(&s["commandId"]))
                && positive(&s["contractRevision"])
                && id(&s["state"])
                && s["stopped"].is_boolean()
        })
        && v.get("heldRequest").is_none_or(|r| {
            object(r, &["operationKey", "reason", "revision"], &[])
                && id(&r["operationKey"])
                && positive(&r["revision"])
                && matches!(
                    r["reason"].as_str(),
                    Some("operation_unknown" | "deck_host_changed")
                )
        })
}
