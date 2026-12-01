use super::{
    counters,
    footprint::{self, Roots},
    inspect, logs,
};
use crate::{
    Store,
    server::{self, App},
};
use axum::{
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Method, Request, StatusCode},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    net::SocketAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::Path,
    time::Duration,
};
use tower::ServiceExt;

fn blocks(path: &Path) -> u64 {
    fs::metadata(path).unwrap().blocks() * 512
}

#[test]
fn footprint_counts_allocated_blocks_once_in_custom_and_overlapping_roots() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("custom");
    let tools = state.join("custom-tools");
    let legacy = temp.path().join("legacy");
    for dir in [&tools, &legacy] {
        fs::create_dir_all(dir).unwrap();
    }
    let sparse = state.join("state.db");
    File::create(&sparse)
        .unwrap()
        .set_len(512 * 1024 * 1024)
        .unwrap();
    let wal = state.join("state.db-wal");
    fs::write(&wal, [3; 8000]).unwrap();
    fs::hard_link(&wal, tools.join("duplicate")).unwrap();
    let tool = tools.join("artifacts");
    fs::write(&tool, [1; 3000]).unwrap();
    let old = legacy.join("old");
    fs::write(&old, [2; 4000]).unwrap();
    fs::hard_link(&tool, legacy.join("new-link")).unwrap();
    symlink(&legacy, state.join("linked-old")).unwrap();
    symlink(&old, state.join("linked-old.log")).unwrap();
    let roots = Roots {
        database: Some(sparse.clone()),
        managed: Some(tools.clone()),
        legacy: vec![
            legacy.clone(),
            legacy.clone(),
            temp.path().to_owned(),
            temp.path().join("missing"),
        ],
    };
    let measured = footprint::measure(&roots);
    assert_eq!(measured.skipped_count, 0);
    assert_eq!(
        measured.allocated.values().sum::<u64>(),
        blocks(&state) + blocks(&tools) + blocks(&tool) + blocks(&sparse) + blocks(&wal)
    );
    assert_eq!(
        measured.databases["state"].wal_allocated_bytes,
        blocks(&wal)
    );
    assert!(measured.databases["state"].allocated_bytes < 512 * 1024 * 1024);
    assert_eq!(measured.allocated["tools"], blocks(&tools) + blocks(&tool));
    assert_eq!(measured.legacy_bytes, blocks(&legacy) + blocks(&old));

    let missing = footprint::measure(&Roots {
        database: Some(temp.path().join("missing/state.db")),
        managed: Some(temp.path().join("missing-tools")),
        legacy: vec![],
    });
    assert!(missing.allocated.is_empty());
    assert_eq!(missing.skipped_count, 0);
}

#[test]
fn adopted_database_uses_read_only_attribution_and_invalidates_cached_content() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("original-history.db");
    let db = Connection::open(&path).unwrap();
    crate::history::adoption::init_projection(&db).unwrap();
    db.execute(
        "INSERT INTO original_events VALUES ('s',1,NULL,NULL,'event',x'c3a9')",
        [],
    )
    .unwrap();
    let roots = Roots {
        database: Some(temp.path().join("state.db")),
        managed: None,
        legacy: vec![],
    };
    let first = inspect(roots.clone(), None);
    let adopted = &first.footprint.databases["originalHistory"];
    assert_eq!(adopted.stored_content_bytes, Some(1 + 5 + 2));
    assert_eq!(adopted.allocated_bytes, blocks(&path));
    assert!(adopted.page_count.unwrap() > 0);
    assert_eq!(
        first.footprint.allocated["importedDatabase"],
        adopted.allocated_bytes
    );
    db.execute("UPDATE original_events SET raw=zeroblob(16384)", [])
        .unwrap();
    let next = inspect(roots, Some(&first));
    assert_eq!(
        next.footprint.databases["originalHistory"].stored_content_bytes,
        Some(1 + 5 + 16384)
    );
}

fn category(conn: &Connection, id: &str) -> u64 {
    conn.query_row(
        "SELECT coalesce((SELECT bytes FROM storage_categories WHERE category=?1),0)",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

fn bytes_for(conn: &Connection, table: &str, id: &str) -> u64 {
    conn.query_row(
        &format!("SELECT bytes FROM {table} WHERE id=?1"),
        [id],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

fn remove_index_for_upgrade(conn: &Connection) {
    let mut query = conn
        .prepare("SELECT name FROM sqlite_schema WHERE type='trigger' AND name LIKE 'storage_%'")
        .unwrap();
    let names = query
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    drop(query);
    for name in names {
        conn.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    conn.execute_batch("DROP TABLE storage_pending; DROP TABLE storage_sessions; DROP TABLE storage_categories; DROP TABLE storage_projects;").unwrap();
}

#[test]
fn counters_survive_replacement_rollback_resume_and_deletion_with_utf8_and_blobs() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("state.db");
    let store = Store::open(&path, temp.path().to_str().unwrap()).unwrap();
    let session = store.session.clone();
    let project = store.session_by_id(&session).unwrap().project.id;
    remove_index_for_upgrade(&store.conn);
    for rowid in 1_i64..=150 {
        store
            .conn
            .execute(
                "INSERT INTO images VALUES (?1,?2,?1,'él',?3)",
                params![format!("{rowid:03}"), session, &[1_u8, 2, 3][..]],
            )
            .unwrap();
    }
    store.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    counters::install(&store.conn).unwrap();
    store.conn.execute_batch("COMMIT").unwrap();
    let mut worker = Connection::open(&path).unwrap();
    // Advance only the first image batch. Leave both accounted and pending
    // rows available to exercise replacement on either side of the cursor.
    while category_pending(&worker, "images") == 1 {
        assert!(counters::batch(&mut worker).unwrap());
    }
    assert_eq!(
        category(&worker, "attachments"),
        64 * (session.len() as u64 + 12)
    );
    let tx = store.conn.unchecked_transaction().unwrap();
    tx.execute(
        "INSERT OR REPLACE INTO images VALUES ('002',?1,'002','🙂',?2)",
        params![session, &[5_u8; 7][..]],
    )
    .unwrap();
    tx.execute(
        "UPDATE images SET metadata='🙂',bytes=x'00' WHERE id='099'",
        [],
    )
    .unwrap();
    tx.execute("DELETE FROM images WHERE id IN ('004','114')", [])
        .unwrap();
    tx.execute(
        "INSERT INTO images VALUES ('new',?1,'new','é',x'00ff')",
        [&session],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO imported_reports VALUES (?1,'r','é','d',x'0080ff')",
        [&session],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO original_events VALUES (?1,1,NULL,NULL,'m',x'c3a9')",
        [&session],
    )
    .unwrap();
    tx.commit().unwrap();

    let receipt = json!({"session":session,"prompt":"ø"}).to_string();
    let chats_before = category(&worker, "chats");
    store
        .conn
        .execute("INSERT INTO receipts VALUES ('root',?1)", [&receipt])
        .unwrap();
    store
        .conn
        .execute("INSERT INTO task_calls VALUES ('root','call','π','🧪')", [])
        .unwrap();
    assert_eq!(
        category(&worker, "chats"),
        chats_before + receipt.len() as u64 + 4 + 4 + 4 + 2 + 4
    );

    let accounted = category(&worker, "attachments");
    let tx = store.conn.unchecked_transaction().unwrap();
    tx.execute("UPDATE images SET bytes=zeroblob(10000)", [])
        .unwrap();
    tx.rollback().unwrap();
    assert_eq!(category(&worker, "attachments"), accounted);
    drop(worker);
    drop(store);

    let mut worker = Connection::open(&path).unwrap();
    assert!(category_pending(&worker, "images") > 1);
    while counters::batch(&mut worker).unwrap() {}
    let len = session.len() as u64;
    let images = 149 * (len + 12) + 5 - 1 - 2;
    let reports = len + 1 + 2 + 1 + 3;
    let imported_event = len + 1 + 2;
    assert_eq!(category(&worker, "attachments"), images);
    assert_eq!(category(&worker, "imported"), reports + imported_event);
    assert_eq!(counters::read(&worker).unwrap().remaining_tables, 0);
    let recorded_session = bytes_for(&worker, "storage_sessions", &session);
    assert_eq!(
        recorded_session,
        images + reports + imported_event + category(&worker, "chats")
    );
    assert_eq!(
        bytes_for(&worker, "storage_projects", &project),
        recorded_session
    );
    assert_eq!(counters::read(&worker).unwrap().sessions.len(), 1);
    assert_eq!(counters::read(&worker).unwrap().projects.len(), 1);

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA recursive_triggers=ON; DELETE FROM images; DELETE FROM imported_reports; DELETE FROM original_events;").unwrap();
    assert_eq!(category(&conn, "attachments"), 0);
    assert_eq!(category(&conn, "imported"), 0);
    conn.execute_batch(
        "DELETE FROM task_calls WHERE root='root'; DELETE FROM receipts WHERE id='root';",
    )
    .unwrap();
    conn.execute(
        "UPDATE sessions SET body=json_set(body,'$.project.id','new-project') WHERE id=?1",
        [&session],
    )
    .unwrap();
    assert_eq!(bytes_for(&conn, "storage_projects", &project), 0);
    assert_eq!(
        bytes_for(&conn, "storage_projects", "new-project"),
        category(&conn, "chats")
    );
    conn.execute("DELETE FROM sessions WHERE id=?1", [&session])
        .unwrap();
    assert_eq!(bytes_for(&conn, "storage_projects", "new-project"), 0);
    assert_eq!(bytes_for(&conn, "storage_sessions", &session), 0);
}

fn category_pending(conn: &Connection, source: &str) -> i64 {
    conn.query_row(
        "SELECT next_row FROM storage_pending WHERE source=?1",
        [source],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn cleanup_checks_ownership_and_identity_and_keeps_active_and_unrelated_logs() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    fs::set_permissions(state, fs::Permissions::from_mode(0o700)).unwrap();
    let unrelated = state.join("unrelated.log");
    fs::write(&unrelated, b"leave this log").unwrap();
    let mut active = logs::prepare_at_size(state, 1).unwrap();
    active.write_all(&[1; 6000]).unwrap();
    let owned_bytes = blocks(&state.join("host.log"));
    assert!(logs::prepare_at_size(state, 1).is_err());
    assert!(logs::eligible(state).unwrap().is_empty());
    drop(active);

    let mut active = logs::prepare_at_size(state, 1).unwrap();
    active.write_all(b"active").unwrap();
    let archive_dir = state.join(logs::ARCHIVES);
    let arbitrary = archive_dir.join(format!("1-{}.log", uuid::Uuid::new_v4()));
    fs::write(&arbitrary, b"owner unknown").unwrap();
    let eligible = logs::eligible(state).unwrap();
    assert_eq!(eligible.len(), 1);
    let entry = serde_json::to_value(&eligible[0]).unwrap();
    let archive = Path::new(entry["path"].as_str().unwrap());
    let released = serde_json::to_value(logs::clear(state, &eligible)).unwrap();
    assert_eq!(released["releasedBytes"], owned_bytes);
    assert_eq!(released["deletedCount"], 1);
    assert!(!archive.exists());
    assert_eq!(fs::read(state.join("host.log")).unwrap(), b"active");
    assert!(unrelated.exists() && arbitrary.exists());
    drop(active);

    let _active = logs::prepare_at_size(state, 1).unwrap();
    let previously_eligible = logs::eligible(state).unwrap();
    let entry = serde_json::to_value(&previously_eligible[0]).unwrap();
    let archive = Path::new(entry["path"].as_str().unwrap());
    let moved = archive.with_extension("old");
    fs::rename(archive, &moved).unwrap();
    symlink(&unrelated, archive).unwrap();
    let refused = serde_json::to_value(logs::clear(state, &previously_eligible)).unwrap();
    assert_eq!(refused["releasedBytes"], 0);
    assert_eq!(refused["skippedCount"], 1);
    assert!(archive.is_symlink() && moved.exists() && unrelated.exists());
}

#[test]
fn unrecorded_existing_host_log_is_preserved() {
    let temp = tempfile::tempdir().unwrap();
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let path = temp.path().join("host.log");
    let mut original = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    original.write_all(b"pre-existing data").unwrap();
    drop(original);
    for _ in 0..2 {
        drop(logs::prepare_at_size(temp.path(), 1).unwrap());
        assert!(logs::eligible(temp.path()).unwrap().is_empty());
        assert_eq!(fs::read(&path).unwrap(), b"pre-existing data");
    }
}

const HOST: &str = "127.0.0.1:3344";

fn local(method: Method, uri: &str, cookie: &str, body: impl Into<Body>) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("host", HOST)
        .header("origin", format!("http://{HOST}"))
        .header("content-type", "application/json")
        .header("cookie", cookie)
        .extension(ConnectInfo(
            "127.0.0.1:39301".parse::<SocketAddr>().unwrap(),
        ))
        .body(body.into())
        .unwrap()
}

async fn json_response(response: axum::response::Response) -> Value {
    assert_eq!(response.headers()["cache-control"], "no-store");
    serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn local_snapshot_and_refresh_are_off_store_and_writer_locks() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("custom-state");
    let managed = temp.path().join("custom-managed");
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(&managed).unwrap();
    let path = state.join("state.db");
    let mut log = logs::prepare_at_size(&state, 1).unwrap();
    log.write_all(&[1; 5000]).unwrap();
    let archived_bytes = blocks(&state.join("host.log"));
    drop(log);
    let _active = logs::prepare_at_size(&state, 1).unwrap();
    let app = App::new(
        Store::open(&path, temp.path().to_str().unwrap()).unwrap(),
        HOST.into(),
        "/missing/native".into(),
        None,
        "admin".into(),
        "deck2 open".into(),
    );
    app.storage.isolate_legacy();
    *app.artifact_store.lock().unwrap() = Some(managed.clone());
    app.browser_identity(crate::web_identity::Identity::discover(&state).unwrap());
    let route = server::router(app.clone());
    let login = route
        .clone()
        .oneshot(local(Method::POST, "/auth", "", app.issue_launch()))
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::NO_CONTENT);
    let cookie = login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("BEGIN IMMEDIATE; INSERT INTO diagnostics VALUES ('writer','ok',200,1);")
        .unwrap();
    let first = {
        // Holding the artifact lock pauses the scanner. Holding Store here
        // then checks that the aggregate endpoint never takes that mutex.
        let _artifacts = app.artifact_store.lock().unwrap();
        let started = std::time::Instant::now();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = app.clone();
        let hold_store = std::thread::spawn(move || {
            let _held = worker.store.lock().unwrap();
            ready_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(2)).is_ok()
        });
        ready_rx.recv().unwrap();
        let r = route
            .clone()
            .oneshot(local(Method::GET, "/api/storage", cookie, Body::empty()))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let first = json_response(r).await;
        let _ = release_tx.send(());
        assert!(
            hold_store.join().unwrap(),
            "aggregate GET tried to acquire Store for {:?}",
            started.elapsed()
        );
        assert_eq!(first["canViewDetails"], true);
        assert_eq!(first["generation"], Value::Null);
        let request = || local(Method::POST, "/api/storage/refresh", cookie, Body::empty());
        let a = json_response(route.clone().oneshot(request()).await.unwrap()).await;
        let b = json_response(route.clone().oneshot(request()).await.unwrap()).await;
        assert!(a["jobId"].is_string());
        assert_eq!(a["jobId"], b["jobId"]);
        writer
            .execute(
                "INSERT INTO diagnostics VALUES ('during-scan','ok',200,2)",
                [],
            )
            .unwrap();
        first
    };
    assert_eq!(first["status"], "measuring");
    let await_snapshot = |complete: bool| {
        let route = route.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let r = route
                        .clone()
                        .oneshot(local(Method::GET, "/api/storage", cookie, Body::empty()))
                        .await
                        .unwrap();
                    let body = json_response(r).await;
                    if body["generation"].is_string()
                        && (!complete || body["complete"] == true && body["refreshing"] == false)
                    {
                        break body;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
        }
    };
    let partial = await_snapshot(false)
        .await
        .expect("WAL footprint must publish while a writer holds SQLite");
    assert!(partial["totalAllocatedBytes"].as_u64().unwrap() > 0);
    assert_eq!(partial["status"], "indexing");
    writer.execute_batch("COMMIT").unwrap();
    let measured = await_snapshot(true)
        .await
        .expect("content indexing must resume after the writer commits");

    let old_generation = measured["generation"].as_str().unwrap();
    let r = route
        .clone()
        .oneshot(local(
            Method::GET,
            &format!("/api/storage/details?generation={old_generation}"),
            cookie,
            Body::empty(),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let details = json_response(r).await;
    assert_eq!(details["paths"]["state"], json!(state));
    assert_eq!(details["paths"]["managed"], json!(managed));
    assert_eq!(
        details["eligibleLogArchives"][0]["allocatedBytes"],
        archived_bytes
    );
    let r = route
        .clone()
        .oneshot(local(
            Method::POST,
            "/api/storage/clear-old-logs",
            cookie,
            json!({"generation":old_generation}).to_string(),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json_response(r).await["releasedBytes"], archived_bytes);
    let r = route
        .clone()
        .oneshot(local(
            Method::POST,
            "/api/storage/clear-old-logs",
            cookie,
            json!({"generation":old_generation}).to_string(),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let stale_details = format!("/api/storage/details?generation={old_generation}");
    let r = route
        .clone()
        .oneshot(local(Method::GET, &stale_details, cookie, Body::empty()))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let mut foreign = local(Method::POST, "/api/storage/refresh", cookie, Body::empty());
    foreign
        .headers_mut()
        .insert("origin", "http://other.example".parse().unwrap());
    assert_eq!(
        route.clone().oneshot(foreign).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let r = route
        .oneshot(local(
            Method::POST,
            "/api/storage/refresh",
            cookie,
            Body::empty(),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::ACCEPTED);
}
