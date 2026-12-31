use super::*;
use crate::{Store, configuration::Assignment, tasks::Authority};
use deck2_shared::{API, Mode, NativeProvenance, Receipt, Session, Submit};
use std::{sync::Barrier, time::Instant};

pub(super) struct Writer {
    pub(super) session: Session,
    pub(super) receipt: Receipt,
    pub(super) task: Task,
}

pub(super) fn seed(store: &mut Store, count: usize) -> Vec<Writer> {
    let native = NativeProvenance {
        runner: "opencode 1.19.1".into(),
        integration: "fixture".into(),
        executable: "digest".into(),
        storage: "owned".into(),
        content: "policy".into(),
    };
    let model = "provider/model";
    store
        .register_assignment(Assignment {
            runner: native.runner.clone(),
            model: model.into(),
            executable: native.executable.clone(),
            content: native.content.clone(),
        })
        .unwrap();
    let mut receipt = store
        .accept(&Submit {
            api: API,
            id: "history-0-0".into(),
            prompt: "Inspect workspace".into(),
            mode: Mode::Team,
            attachments: vec![],
        })
        .unwrap();
    let mut session = store.session_by_id(&store.session).unwrap();
    let mut writers: Vec<Writer> = Vec::new();
    store.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    for i in 0..count {
        if i > 0 {
            session.id = format!("session-{i}");
            store.save_session(&session).unwrap();
        }
        receipt.session = session.id.clone();
        receipt.phase = Phase::Completed;
        receipt.text = "Settled output. ".repeat(64);
        for j in 0..10 {
            receipt.id = format!("history-{i}-{j}");
            receipt.attempt = format!("attempt-{i}-{j}");
            store.save(&mut receipt).unwrap();
        }
    }
    store.conn.execute_batch("COMMIT").unwrap();
    assert_eq!(store.sessions().unwrap().len(), count);
    assert_eq!(
        store
            .all()
            .unwrap()
            .iter()
            .filter(|r| r.phase == Phase::Completed)
            .count(),
        count * 10
    );
    for (i, session) in store.sessions().unwrap().into_iter().take(4).enumerate() {
        let mut receipt = receipt.clone();
        receipt.id = format!("stream-{i}");
        receipt.session = session.id.clone();
        receipt.attempt = format!("stream-attempt-{i}");
        receipt.phase = Phase::Running;
        receipt.text.clear();
        receipt.generation = format!("generation-{i}");
        receipt.thread = Some(format!("thread-{i}"));
        receipt.turn = Some(format!("turn-{i}"));
        store.save(&mut receipt).unwrap();
        // Team admission serializes specialist launches. Seed independent
        // persistence records from one real delegation without starting runners.
        let mut task = if let Some(first) = writers.first() {
            let mut task = first.task.clone();
            task.id = format!("task-{i}");
            task.root = receipt.id.clone();
            task.parent_attempt = receipt.attempt.clone();
            task.session = session.id.clone();
            task.attempts[0].id = format!("member-attempt-{i}");
            task.attempts[0].generation = format!("member-generation-{i}");
            task
        } else {
            let authority = Authority {
                root: receipt.id.clone(),
                attempt: receipt.attempt.clone(),
                generation: receipt.generation.clone(),
                thread: receipt.thread.clone().unwrap(),
                turn: receipt.turn.clone().unwrap(),
            };
            let op = serde_json::from_value(json!({
                "prompt":"inspect", "scope":["src/lib.rs"], "acceptance":"source evidence"
            }))
            .unwrap();
            let delegated = store
                .task_operation(&authority, "delegate", "deck_delegate", &op, &native, model)
                .unwrap();
            store.task(delegated["task"].as_str().unwrap()).unwrap()
        };
        task.attempts[0].phase = Phase::Running;
        store.save_task(&task).unwrap();
        writers.push(Writer {
            session,
            receipt,
            task,
        });
    }
    writers
}

struct Sample {
    request: Instant,
    acquired: Instant,
    commit: Instant,
    released: Instant,
}

impl Writer {
    fn update(
        &mut self,
        app: &App,
        round: usize,
        barrier: &Barrier,
    ) -> Result<Sample, rusqlite::Error> {
        self.receipt.text.push_str("streaming output\n");
        self.task.attempts[0].text.push_str("member output\n");
        self.task.revision += 1;
        self.session.title = format!("{} round {round}", self.session.id);
        barrier.wait();
        let request = Instant::now();
        let mut store = app.store.lock().unwrap();
        let acquired = Instant::now();
        // One transaction per request gives all three changes one commit timestamp.
        store.conn.execute_batch("BEGIN IMMEDIATE")?;
        store.save(&mut self.receipt).unwrap();
        store.save_task(&self.task).unwrap();
        store.save_session(&self.session).unwrap();
        store.conn.execute_batch("COMMIT")?;
        let commit = Instant::now();
        drop(store);
        Ok(Sample {
            request,
            acquired,
            commit,
            released: Instant::now(),
        })
    }
}

pub(super) async fn subscribe(
    app: &App,
    cursor: &str,
) -> impl futures_util::Stream<Item = Result<Bytes, axum::Error>> + Unpin + use<> {
    let mut stream = events(
        State(app.clone()),
        Query(Cursor {
            after: Some(cursor.into()),
        }),
        HeaderMap::new(),
    )
    .await
    .into_response()
    .into_body()
    .into_data_stream();
    assert_eq!(stream.next().await.unwrap().unwrap(), ": ready\n\n");
    stream
}

fn report(name: &str, mut samples: Vec<Duration>) {
    samples.sort_unstable();
    let percentile = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1].as_secs_f64() * 1e6;
    println!(
        "{name:<24} n={:3} p50={:.3} p95={:.3} p99={:.3} us",
        samples.len(),
        percentile(50),
        percentile(95),
        percentile(99)
    );
}

// cargo test --locked -p deck2 --lib workspace_four_writers -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "manual workspace latency baseline"]
async fn workspace_four_writers() {
    let base = std::env::var_os("DECK_BENCH_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    println!("database directory: {}", base.display());
    let dir = tempfile::tempdir_in(base).unwrap();
    let mut store =
        Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
    let mut writers = seed(&mut store, 100);
    let app = App::new(
        store,
        "127.0.0.1:1234".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    let response = bootstrap(app.clone()).await;
    let cursor = response.headers()["x-deck-workspace-cursor"]
        .to_str()
        .unwrap();
    let mut current = subscribe(&app, cursor).await;
    let mut lagging = subscribe(&app, cursor).await;
    let runtime = &app.workspace_updates.0;
    let mut samples = Vec::new();
    let mut busy = 0;
    // Wait for each burst to be visible before starting the next. No write
    // gets credited for an earlier frame or overwritten during coalescing.
    for round in 0..100 {
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for mut writer in writers.drain(..) {
            let app = app.clone();
            let barrier = barrier.clone();
            handles.push(tokio::task::spawn_blocking(move || {
                let result = writer.update(&app, round, &barrier);
                (writer, result)
            }));
        }
        let mut pending = HashMap::new();
        for handle in handles {
            let (writer, result) = handle.await.unwrap();
            match result {
                Ok(sample) => {
                    pending.insert(writer.receipt.id.clone(), sample);
                }
                Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) => {
                    busy += 1
                }
                Err(e) => panic!("{e}"),
            }
            writers.push(writer);
        }
        assert_eq!(busy, 0, "SQLITE_BUSY in round {round}");
        tokio::time::timeout(Duration::from_secs(30), async {
            while !pending.is_empty() {
                let bytes = current.next().await.unwrap().unwrap();
                let frame = std::str::from_utf8(&bytes).unwrap();
                if frame.starts_with("event: heartbeat") {
                    continue;
                }
                let revision = runtime
                    .parse_cursor(frame.lines().next().unwrap().strip_prefix("id: ").unwrap())
                    .unwrap();
                let delta: Value =
                    serde_json::from_str(frame.split_once("data: ").unwrap().1).unwrap();
                for item in delta["collections"]["receipts"]["changed"]
                    .as_array()
                    .unwrap()
                {
                    let sample = pending.remove(item["id"].as_str().unwrap()).unwrap();
                    samples.push((revision, sample));
                }
            }
        })
        .await
        .expect("missing SSE publication");
    }
    // The measured bursts can now fit in replay. Exercise byte eviction after
    // the last sample, independently of how many commits were coalesced.
    runtime.publish(Some(
        json!({
            "fields": {"availability": "x".repeat(REPLAY_BYTES)},
            "removed": [],
            "collections": {}
        })
        .to_string(),
    ));
    assert!(
        lagging
            .next()
            .await
            .unwrap()
            .unwrap()
            .starts_with(b"event: resync")
    );
    // refresh holds snapshot through publication and timing collection.
    let snapshot = runtime.snapshot.lock().unwrap();
    assert_eq!(
        *snapshot.as_ref().unwrap().value,
        project_workspace(&app).unwrap()
    );
    let timings = runtime.timings.lock().unwrap();
    let published: HashMap<_, _> = timings.iter().map(|&(rev, _, at)| (rev, at)).collect();
    assert_eq!(samples.len(), 400);
    report(
        "store.lock wait",
        samples
            .iter()
            .map(|(_, s)| s.acquired - s.request)
            .collect(),
    );
    report(
        "store.lock hold",
        samples
            .iter()
            .map(|(_, s)| s.released - s.acquired)
            .collect(),
    );
    report(
        "projection",
        timings.iter().map(|&(_, elapsed, _)| elapsed).collect(),
    );
    report(
        "commit to publication",
        samples
            .iter()
            .map(|(rev, s)| published[rev] - s.commit)
            .collect(),
    );
    report(
        "request to publication",
        samples
            .iter()
            .map(|(rev, s)| published[rev] - s.request)
            .collect(),
    );
    println!("SQLITE_BUSY={busy}");
}
