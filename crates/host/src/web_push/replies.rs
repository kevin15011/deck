//! Lead reply identities, from the native event ledger through projection and lookup.
//! Host ledger sequences are offset by the imported history boundary when exposed
//! to the browser. Reply-list cursors use the notification database's row IDs.

use super::{MAX_SAFE, context, excerpt, failure, response, response_for, safe};
use crate::{
    notification_store::{Result, Storage},
    server::App,
};
use axum::{
    Json,
    extract::{ConnectInfo, Path, Query, State},
    http::HeaderMap,
    response::Response,
};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;

impl crate::Store {
    pub(crate) fn notification_message(
        &self,
        r: &deck2_shared::Receipt,
        item: &Value,
    ) -> Result<()> {
        if r.mode != deck2_shared::Mode::SessionV1 {
            return Ok(());
        }
        let Some(c) = r
            .configuration
            .as_ref()
            .and_then(|c| c.session_contract.as_ref())
        else {
            return Ok(());
        };
        let id = item["id"].as_str().ok_or("reply-item-missing")?;
        let final_message = item["phase"]
            .as_str()
            .is_none_or(|p| p == "final_answer" || p == "final")
            && item["text"].as_str().is_some_and(|t| !t.trim().is_empty());
        let display_start = item["text"]
            .as_str()
            .and_then(|text| r.text.strip_suffix(text))
            .map(|prefix| prefix.encode_utf16().count());
        let mut body = json!({"final":final_message,"receiptId":r.id,"displayStart":display_start});
        if final_message
            && item["internal"] != true
            && let Some(preview) = item["text"].as_str().and_then(excerpt::from_markdown)
        {
            body["preview"] = json!(preview);
        }
        self.conn.execute("INSERT OR IGNORE INTO session_events(session,task,attempt,kind,body) VALUES (?1,?2,?3,?4,?5)",params![r.session,c.lead_task,r.attempt,format!("notification:message:{id}"),body.to_string()]).map_err(failure)?;
        Ok(())
    }
}

pub(super) fn project(app: &App, s: &mut Storage) -> Result<()> {
    // Read local notification cursor and pending sessions before taking host locks,
    // then release host locks before writing/fsyncing replies.db.
    let after: u64 = s
        .replies
        .query_row("SELECT seq FROM rust_cursor WHERE singleton=1", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(failure)?
        .unwrap_or(0);
    let pending: Vec<String> = {
        let mut q = s
            .replies
            .prepare_cached("SELECT DISTINCT sessionId FROM pending LIMIT 4096")
            .map_err(failure)?;
        q.query_map([], |r| r.get::<_, String>(0))
            .map_err(failure)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failure)?
    };
    let (events, session_meta, retired_pending) = {
        let mut trace = crate::latency::Trace::new("web_push_project");
        let history = trace.lock(&app.history, crate::latency::Lock::History);
        let store = trace.lock(&app.store, crate::latency::Lock::Store);
        let mut q = store
            .conn
            .prepare_cached(
                "SELECT seq,session,task,attempt,kind,body FROM session_events WHERE seq>?1 ORDER BY seq LIMIT 4096",
            )
            .map_err(failure)?;
        let events = q
            .query_map([after], |r| {
                Ok((
                    r.get::<_, u64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(failure)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failure)?;
        drop(q);
        let mut session_meta: std::collections::HashMap<String, (u64, bool)> =
            std::collections::HashMap::new();
        for (_, session, _, _, _, _) in &events {
            if !session_meta.contains_key(session) {
                let offset = history.notification_boundary(session)?;
                let exists = store.session_by_id(session).is_ok();
                session_meta.insert(session.clone(), (offset, exists));
            }
        }
        let mut retired_pending = Vec::new();
        for session in pending {
            if store.session_by_id(&session).is_err()
                && !history.notification_session_exists(&session)?
            {
                retired_pending.push(session);
            }
        }
        trace.release();
        (events, session_meta, retired_pending)
    };
    if events.is_empty() && retired_pending.is_empty() {
        return Ok(());
    }
    s.replies
        .execute_batch("SAVEPOINT rust_projection")
        .map_err(failure)?;
    let result = (|| {
        for (raw_seq, session, task, attempt, kind, body) in events {
            let &(offset, session_exists) = session_meta
                .get(&session)
                .ok_or("reply-session-meta-missing")?;
            let seq = offset
                .checked_add(raw_seq)
                .ok_or("reply-sequence-overflow")?;
            let body: Value = serde_json::from_str(&body).map_err(failure)?;
            // The ledger groups projected parts by session/task/attempt. A
            // nonfinal message clears the segment, and a terminal receipt consumes it.
            if kind.starts_with("notification:message:") {
                if body["final"] == true {
                    s.replies.execute("INSERT INTO rust_parts VALUES (?1,?2,?3,?4,'') ON CONFLICT(session,task,attempt) DO UPDATE SET seq=MIN(rust_parts.seq,excluded.seq)",params![session,task,attempt,seq]).map_err(failure)?;
                } else {
                    s.replies
                        .execute(
                            "DELETE FROM rust_parts WHERE session=?1 AND task=?2 AND attempt=?3",
                            params![session, task, attempt],
                        )
                        .map_err(failure)?;
                }
            }
            if kind.starts_with("receipt:")
                && ["completed", "failed", "cancelled", "uncertain"]
                    .iter()
                    .any(|p| body["phase"] == *p)
            {
                let part: Option<u64> = s
                    .replies
                    .query_row(
                        "SELECT seq FROM rust_parts WHERE session=?1 AND task=?2 AND attempt=?3",
                        params![session, task, attempt],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(failure)?;
                if body["phase"] == "completed"
                    && let Some(part) = part
                    && session_exists
                {
                    let retired: bool = s
                        .replies
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM retired_sessions WHERE sessionId=?1)",
                            [&session],
                            |r| r.get(0),
                        )
                        .map_err(failure)?;
                    if !retired {
                        let id = format!("reply-{seq}-{part}");
                        let ts = body["at_ms"].as_u64().ok_or("reply-time-missing")?;
                        let inserted=s.replies.execute("INSERT OR IGNORE INTO replies(replyId,sessionId,taskId,attempt,messageSeq,completedSeq,ts,summary) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",params![id,session,task,body["attemptNumber"].as_u64().unwrap_or(1),part,seq,ts,excerpt::GENERIC_REPLY_SUMMARY]).map_err(failure)?;
                        let reply: u64 = s
                            .replies
                            .query_row(
                                "SELECT id FROM replies WHERE sessionId=?1 AND replyId=?2",
                                params![session, id],
                                |r| r.get(0),
                            )
                            .optional()
                            .map_err(failure)?
                            .ok_or("reply-row-missing")?;
                        s.replies
                            .execute(
                                "INSERT OR IGNORE INTO reply_messages VALUES (?1,?2,?3)",
                                params![session, part, reply],
                            )
                            .map_err(failure)?;
                        if inserted > 0 {
                            s.replies.execute("INSERT OR IGNORE INTO pending SELECT deviceId,?1,?2 FROM readers WHERE floor<?1 AND since<=?3",params![reply,session,ts]).map_err(failure)?;
                        }
                    }
                }
                s.replies
                    .execute(
                        "DELETE FROM rust_parts WHERE session=?1 AND task=?2 AND attempt=?3",
                        params![session, task, attempt],
                    )
                    .map_err(failure)?;
            }
            s.replies.execute("INSERT INTO rust_cursor VALUES (1,?1) ON CONFLICT(singleton) DO UPDATE SET seq=excluded.seq",[raw_seq]).map_err(failure)?;
        }
        // Session removal is disposition, never a fabricated display receipt.
        for session in retired_pending {
            s.replies
                .execute(
                    "INSERT OR IGNORE INTO retired_sessions VALUES (?1,0)",
                    [&session],
                )
                .map_err(failure)?;
            s.replies
                .execute("DELETE FROM pending WHERE sessionId=?1", [&session])
                .map_err(failure)?;
        }
        Ok(())
    })();
    if result.is_ok() {
        s.replies
            .execute_batch("RELEASE rust_projection")
            .map_err(failure)?;
    } else {
        let _ = s
            .replies
            .execute_batch("ROLLBACK TO rust_projection; RELEASE rust_projection");
    }
    result
}

pub(super) fn append_delivery_candidates(
    s: &Storage,
    now: u64,
    items: &mut Vec<Value>,
) -> Result<()> {
    // Indexed bounded pages. Already receipted rows do not consume queue space.
    let mut cursor = s
        .replies
        .query_row(
            "SELECT seq FROM rust_reply_scan WHERE singleton=1",
            [],
            |r| r.get::<_, u64>(0),
        )
        .optional()
        .map_err(failure)?
        .unwrap_or(0);
    let initial_cursor = cursor;
    loop {
        let mut q=s.replies.prepare("SELECT replyId,sessionId,completedSeq,ts,id FROM replies r WHERE id>?1 AND ts>=?2 AND NOT EXISTS(SELECT 1 FROM retired_sessions t WHERE t.sessionId=r.sessionId) ORDER BY id LIMIT 32").map_err(failure)?;
        let rows = q
            .query_map(params![cursor, now.saturating_sub(30 * 60_000)], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, u64>(3)?,
                    r.get::<_, u64>(4)?,
                ))
            })
            .map_err(failure)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failure)?;
        if rows.is_empty() {
            cursor = 0;
            break;
        }
        for (reply, session, seq, ts, id) in rows {
            cursor = id;
            items.push(json!({"sessionId":session,"kind":"finished","key":reply,"replyId":reply,"revision":1,"seq":seq,"ts":ts}));
        }
        // Bound each evaluation's extraction; indexed scan resumes next tick.
        if items.len() >= 256 {
            break;
        }
    }
    if cursor != initial_cursor {
        s.replies.execute("INSERT INTO rust_reply_scan VALUES (1,?1) ON CONFLICT(singleton) DO UPDATE SET seq=excluded.seq",[cursor]).map_err(failure)?;
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NotificationLookup {
    reply_id: Option<String>,
    seq: Option<u64>,
}

impl NotificationLookup {
    pub(super) fn reply(&self) -> Option<(&str, u64)> {
        let id = self.reply_id.as_deref()?;
        if id.len() > 48 {
            return None;
        }
        let (completed, message) = id.strip_prefix("reply-")?.split_once('-')?;
        let positive_seq = |s: &str| {
            if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            s.parse::<u64>().ok().filter(|&n| n > 0 && n <= MAX_SAFE)
        };
        let completed = positive_seq(completed)?;
        (self.seq == Some(completed) && positive_seq(message)? < completed)
            .then_some((id, completed))
    }
}

pub(super) fn notification_preview(
    store: &crate::Store,
    storage: &Storage,
    session: &str,
    id: &str,
    completed: u64,
    offset: u64,
) -> Result<Option<String>> {
    let Some(reply) = storage
        .reply(session, id)?
        .filter(|r| r["completedSeq"] == completed)
    else {
        return Ok(None);
    };
    let Some(message) = reply["messageSeq"].as_u64().filter(|&seq| seq < completed) else {
        return Ok(None);
    };
    if message <= offset {
        // Imported Deck 1 rows have a precomputed summary. Apply current
        // privacy rules before displaying it on the OS.
        return Ok(reply["summary"]
            .as_str()
            .and_then(excerpt::from_imported_summary));
    }
    // The projected identity points at the first item of the trailing final
    // segment. Consider later parts of that same receipt before completion.
    store
        .conn
        .query_row(
            "SELECT preview FROM (
               SELECT json_extract(body,'$.preview') AS preview
               FROM session_events
               WHERE session=?1 AND seq>=?2 AND seq<?3
                 AND kind>='notification:message:' AND kind<'notification:message;'
                 AND json_extract(body,'$.final')=1
                 AND json_extract(body,'$.receiptId')=(
                   SELECT json_extract(body,'$.receiptId') FROM session_events
                   WHERE seq=?2 AND session=?1 AND kind>='notification:message:'
                     AND kind<'notification:message;' AND json_extract(body,'$.final')=1
                 )
               ORDER BY seq LIMIT 32
             ) WHERE preview IS NOT NULL LIMIT 1",
            params![session, message - offset, completed - offset],
            |row| row.get(0),
        )
        .optional()
        .map_err(failure)
}

#[derive(Default, Deserialize)]
pub(super) struct ReplyQuery {
    cursor: Option<u64>,
}
pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Query(q): Query<ReplyQuery>,
) -> Response {
    reply_list(
        &app,
        &headers,
        peer.map(|p| p.0.0),
        None,
        q.cursor.unwrap_or(0),
    )
}
pub(super) async fn session_replies(
    State(app): State<App>,
    Path(session): Path<String>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
) -> Response {
    let url =
        reqwest::Url::parse(&format!("http://fixture/?{}", query.unwrap_or_default())).unwrap();
    let values = url.query_pairs().collect::<Vec<_>>();
    if values
        .iter()
        .any(|(k, _)| k == "messageSeq" || k == "commandId")
    {
        let precheck = (|| -> Result<(String, Vec<(String, String)>)> {
            let (device, _) = context(&app, &headers, peer.map(|p| p.0.0))?;
            crate::web_identity::admit().map_err(String::from)?;
            if values.len() > 120
                || values.iter().any(|(k, v)| {
                    !(k == "messageSeq" && v.parse::<u64>().is_ok_and(|n| n > 0 && n <= MAX_SAFE)
                        || k == "commandId" && safe(v))
                })
            {
                return Err("reply-receipt-invalid".into());
            }
            Ok((
                device,
                values
                    .into_iter()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect(),
            ))
        })();
        let (device, owned_values) = match precheck {
            Ok(v) => v,
            Err(e) => return response_for(&app, Err(e)),
        };
        let worker_app = app.clone();
        let worker_session = session.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            replies_for_messages(&worker_app, &worker_session, &device, owned_values)
        })
        .await
        .map_err(|_| "notification-storage-unavailable".to_string())
        .and_then(|res| {
            crate::web_identity::admit().map_err(String::from)?;
            res
        });
        return response_for(&app, outcome);
    }
    if values.len() > 1
        || values
            .iter()
            .any(|(k, v)| k != "cursor" || v.parse::<u64>().map_or(true, |n| n > MAX_SAFE))
    {
        return response(Err("reply-receipt-invalid".into()));
    }
    let cursor = values
        .first()
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    reply_list(&app, &headers, peer.map(|p| p.0.0), Some(&session), cursor)
}
struct ReplyMessage {
    seq: u64,
    command: Option<String>,
    display_start: Option<u64>,
}

// A command ID is a receipt ID. Stay within that receipt when locating
// the first final message after its last nonfinal message.
pub(super) const REPLY_MESSAGE_FOR_COMMAND_SQL: &str = "SELECT seq,body FROM session_events e \
    WHERE session=?1 \
      AND kind>='notification:message:' AND kind<'notification:message;' \
      AND json_extract(body,'$.receiptId')=?2 \
      AND json_extract(body,'$.final')=1 \
      AND seq>COALESCE((SELECT MAX(seq) FROM session_events \
        WHERE session=?1 \
          AND kind>='notification:message:' AND kind<'notification:message;' \
          AND json_extract(body,'$.receiptId')=?2 \
          AND json_extract(body,'$.final')=0),0) \
    ORDER BY seq LIMIT 1";

fn resolve_reply_messages(
    app: &App,
    session: &str,
    values: &[(String, String)],
) -> Result<Vec<ReplyMessage>> {
    let mut requested = vec![];
    let mut trace = crate::latency::Trace::new("web_push_replies");
    let history = trace.lock(&app.history, crate::latency::Lock::History);
    let store = trace.lock(&app.store, crate::latency::Lock::Store);
    let offset = history.notification_boundary(session)?;
    let mut q = store
        .conn
        .prepare_cached(REPLY_MESSAGE_FOR_COMMAND_SQL)
        .map_err(failure)?;
    for (k, v) in values {
        if k == "messageSeq" {
            requested.push(ReplyMessage {
                seq: v.parse::<u64>().unwrap(),
                command: None,
                display_start: None,
            });
        } else {
            let event: Option<(u64, String)> = q
                .query_row(params![session, v.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(failure)?;
            if let Some((seq, body)) = event {
                let body: Value = serde_json::from_str(&body).map_err(failure)?;
                requested.push(ReplyMessage {
                    seq: seq + offset,
                    command: Some(v.clone()),
                    display_start: body["displayStart"].as_u64(),
                });
            }
        }
    }
    trace.release();
    Ok(requested)
}

fn replies_for_messages(
    app: &App,
    session: &str,
    device: &str,
    values: Vec<(String, String)>,
) -> Result<Value> {
    let requested = resolve_reply_messages(app, session, &values)?;
    let mut runtime = app.web_push.lock().unwrap();
    runtime.ensure(app)?;
    let s = runtime.storage.as_ref().unwrap();
    s.enroll(device, crate::now())?;
    let mut replies = vec![];
    let mut q = s
        .replies
        .prepare_cached(
            "SELECT r.replyId FROM reply_messages m \
             JOIN replies r ON r.id=m.reply \
             JOIN pending p ON p.reply=r.id AND p.deviceId=?1 \
             WHERE m.sessionId=?2 AND m.seq=?3 \
               AND NOT EXISTS(SELECT 1 FROM retired_sessions t WHERE t.sessionId=r.sessionId)",
        )
        .map_err(failure)?;
    for ReplyMessage {
        seq,
        command,
        display_start,
    } in requested
    {
        let ids = q
            .query_map(params![device, session, seq], |r| r.get::<_, String>(0))
            .map_err(failure)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failure)?;
        for id in ids {
            if let Some(mut reply) = s.reply(session, &id)? {
                reply["displayMessageSeq"] = json!(seq);
                if let Some(command) = &command {
                    reply["commandId"] = json!(command);
                    reply["displayStart"] = json!(display_start);
                }
                replies.push(reply);
            }
        }
    }
    Ok(json!({"ok":true,"replies":replies,"syncing":false}))
}
fn reply_list(
    app: &App,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    session: Option<&str>,
    cursor: u64,
) -> Response {
    response_for(
        app,
        (|| {
            if cursor > MAX_SAFE {
                return Err("reply-receipt-invalid".into());
            }
            let (device, _) = context(app, headers, peer)?;
            crate::web_identity::admit().map_err(String::from)?;
            let mut r = app.web_push.lock().unwrap();
            r.ensure(app)?;
            let s = r.storage.as_ref().unwrap();
            s.enroll(&device, crate::now())?;
            s.list(&device, session, cursor)
        })(),
    )
}
pub(super) async fn reply(
    State(app): State<App>,
    Path((session, id)): Path<(String, String)>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    response_for(
        &app,
        (|| {
            context(&app, &headers, peer.map(|p| p.0.0))?;
            let mut r = app.web_push.lock().unwrap();
            r.ensure(&app)?;
            Ok(
                json!({"ok":true,"reply":r.storage.as_ref().unwrap().reply(&session,&id)?.ok_or("reply-unknown")?}),
            )
        })(),
    )
}
pub(super) async fn displayed(
    State(app): State<App>,
    Path((session, id)): Path<(String, String)>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Json(body): Json<Value>,
) -> Response {
    response_for(
        &app,
        (|| {
            let (device, _) = context(&app, &headers, peer.map(|p| p.0.0))?;
            crate::web_identity::admit().map_err(String::from)?;
            if body != json!({"displayed":true}) {
                return Err("reply-receipt-invalid".into());
            }
            let mut r = app.web_push.lock().unwrap();
            r.ensure(&app)?;
            let s = r.storage.as_ref().unwrap();
            s.enroll(&device, crate::now())?;
            s.acknowledge(&device, &session, &id)?;
            Ok(json!({"ok":true}))
        })(),
    )
}
