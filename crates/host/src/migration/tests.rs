use super::*;
use crate::{Store, history::migration_input as input};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use deck2_shared::{
    API, MemberAssignment, Mode, OriginalContext, Phase, ScopedSubmit, SessionCommand,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, DirBuilder},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tower::ServiceExt;

const IMAGE: &str = "3acf8505-0637-4bb8-a436-5a8ad7b23944";
const THREAD: &str = "3acf8505-0637-4bb8-a436-5a8ad7b23945";

struct Fixture {
    _temp: tempfile::TempDir,
    project: PathBuf,
    destination: PathBuf,
    sources: Sources,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let sources = Sources {
            state: base.join("legacy-state"),
            config: Some(base.join("legacy-config")),
            data: Some(base.join("legacy-data")),
            cache: Some(base.join("legacy-cache")),
            artifact_store: Some(base.join("artifacts")),
            native_codex: None,
            override_defaults: false,
        };
        let destination = base.join("deck2");
        let project = base.join("project");
        for path in [
            &sources.state,
            sources.config.as_ref().unwrap(),
            sources.data.as_ref().unwrap(),
            sources.cache.as_ref().unwrap(),
            &destination,
            &project,
        ] {
            directory(path);
        }
        Self {
            _temp: temp,
            project,
            destination,
            sources,
        }
    }

    fn open(&self) -> Store {
        Store::open(
            &self.destination.join("state.db"),
            self.project.to_str().unwrap(),
        )
        .unwrap()
    }

    fn session(&self, id: &str, project: &Path, runner: &str, rows: &[Value]) -> Value {
        let path = self.sources.state.join("sessions").join(id);
        directory(&path.join("events"));
        let metadata = json!({"v":1,"sessionId":id,"projectRoot":project,
            "title":format!("Deck 1 {id}"),"createdAt":"2026-10-01T12:00:00Z",
            "members":{"lead":{"runnerId":runner,"modelId":"fixture"}},
            "sidebarOrder":3});
        write(&path.join("session.json"), metadata.to_string());
        self.log(id, rows);
        metadata
    }

    fn log(&self, id: &str, rows: &[Value]) {
        write(
            &self
                .sources
                .state
                .join("sessions")
                .join(id)
                .join("events/000001.jsonl"),
            rows.iter().map(|v| format!("{v}\n")).collect::<String>(),
        );
    }

    fn environment(&self) -> preview::Environment {
        let base = self._temp.path().join("runner-homes");
        preview::Environment {
            home: base.clone(),
            pi: base.join(".pi/agent"),
            sources: self.sources.clone(),
            destination: self.destination.clone(),
            managed: self.sources.artifact_store.clone().unwrap(),
            runners: runners::Locations {
                codex: base.join("codex"),
                claude: base.join("claude"),
                claude_json: base.join(".claude.json"),
                gemini: base.join(".gemini"),
                opencode_config: Some(base.join("explicit.jsonc")),
                opencode_dirs: vec![base.join("opencode")],
            },
        }
    }

    fn scan(&self, store: &Store) -> preview::Preview {
        preview::scan(
            &self.environment(),
            preview::protected_from_store(store).unwrap(),
        )
        .unwrap()
    }

    fn admit(&self, store: &mut Store, revision: &str) -> cleanup::Work {
        let (status, work) = cleanup::admit(store, confirmed(revision), || Ok(self.environment()))
            .unwrap_or_else(|error| panic!("migration rejected: {}", admission_error(error)));
        assert_eq!(status.stage, "importing");
        work.unwrap()
    }

    fn verify(&self, store: &mut Store, id: &str) -> Result<Job, String> {
        verify_import(store, id, self.sources.artifact_store.as_deref())
    }
}

fn directory(path: &Path) {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .unwrap();
}
fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
fn event(id: &str, seq: u64, kind: &str, task: &str, member: &str, data: Value) -> Value {
    json!({"v":1,"sessionId":id,"seq":seq,"kind":kind,"ts":"2026-10-01T12:00:00Z",
        "source":{"taskId":task,"memberId":member},"data":data})
}
fn message(id: &str, seq: u64, role: &str, text: &str) -> Value {
    event(
        id,
        seq,
        "message.completed",
        "lead",
        "lead",
        json!({"role":role,"text":text}),
    )
}
fn image(f: &Fixture, id: &str, install: bool) -> (Value, Vec<u8>) {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 1)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let bytes = bytes.into_inner();
    let attachment = json!({"attachmentId":IMAGE,"mimeType":"image/png","name":"diagram.png","sizeBytes":bytes.len(),"width":2,"height":1});
    if install {
        let dir = f
            .sources
            .state
            .join("sessions")
            .join(id)
            .join("attachments");
        directory(&dir);
        write(&dir.join(format!("{IMAGE}.image")), &bytes);
        write(
            &dir.join(format!("{IMAGE}.json")),
            json!({
                "attachment":attachment,"digest":crate::tasks::digest(&bytes),"createdAt":1
            })
            .to_string(),
        );
    }
    (attachment, bytes)
}
fn local_session(store: &mut Store, id: &str) {
    store
        .create_session(&SessionCommand {
            api: API,
            id: id.into(),
            title: format!("Deck 2 {id}"),
            project_id: None,
            members: None,
            approvals: None,
        })
        .unwrap();
}
fn queued(store: &mut Store, session: &str, id: &str, mode: Mode) -> deck2_shared::Receipt {
    store
        .admit(&ScopedSubmit {
            api: API,
            id: id.into(),
            session: session.into(),
            prompt: format!("New Deck 2 input {id}"),
            attachments: vec![],
            mode,
            queue: true,
            fresh: false,
        })
        .unwrap()
}
async fn get(app: &axum::Router, path: &str) -> (StatusCode, Vec<u8>) {
    let response = app
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, bytes.to_vec())
}

// Protects reconciliation, legacy identity collisions, terminal historical work,
// restart hydration, attachment routes and a new turn admitted to the same chat.
#[tokio::test]
async fn mixed_import_survives_removing_every_legacy_store() {
    let f = Fixture::new();
    let mut store = f.open();
    let id = "mixed-session";
    let adopted_id = "adopted-session";
    let missing_id = "disconnected-session";
    let (image, image_bytes) = image(&f, id, true);
    let report = b"independent quality report";
    let report_path = f.sources.data.as_ref().unwrap().join("review.txt");
    write(&report_path, report);
    let rows = vec![
        event(
            id,
            1,
            "task.created",
            "lead",
            "lead",
            json!({"runnerId":"legacy-runner","modelId":"fixture"}),
        ),
        event(
            id,
            2,
            "session.assignment",
            "lead",
            "lead",
            json!({"revision":7,"generation":3}),
        ),
        event(
            id,
            3,
            "message.completed",
            "lead",
            "lead",
            json!({"role":"user","text":"Original question","attachments":[image]}),
        ),
        event(
            id,
            4,
            "message.delta",
            "lead",
            "lead",
            json!({"role":"assistant","text":"Retained partial answer"}),
        ),
        event(
            id,
            5,
            "question.requested",
            "lead",
            "lead",
            json!({"questionId":"choice","questions":[{"id":"pick","text":"Pick one"}]}),
        ),
        event(
            id,
            6,
            "question.resolved",
            "lead",
            "lead",
            json!({"questionId":"choice","answers":{"pick":"Continue"}}),
        ),
        event(
            id,
            7,
            "task.created",
            "quality-task",
            "quality",
            json!({"runnerId":"codex","modelId":"review"}),
        ),
        event(
            id,
            8,
            "task.state",
            "quality-task",
            "quality",
            json!({"state":"failed"}),
        ),
        event(
            id,
            9,
            "task.continued",
            "quality-task",
            "quality",
            json!({"attempt":2}),
        ),
        event(
            id,
            10,
            "task.result",
            "quality-task",
            "quality",
            json!({"summary":"Member report",
            "reportArtifact":{"path":report_path,"digest":crate::tasks::digest(report),"sizeBytes":report.len()}}),
        ),
        event(
            id,
            11,
            "prompt.queued",
            "lead",
            "lead",
            json!({"promptId":"pending","text":"NEVER REPLAY","textHash":"recorded"}),
        ),
        event(
            id,
            12,
            "approval.resolved",
            "lead",
            "lead",
            json!({"approvalId":"past","decision":"allow","auto":true}),
        ),
    ];
    f.session(id, &f.project, "legacy-runner", &rows);
    let adopted_rows = vec![message(adopted_id, 1, "assistant", "Prior adopted answer")];
    let adopted_meta = f.session(adopted_id, &f.project, "codex", &adopted_rows);
    let missing = f._temp.path().join("project-disconnected");
    f.session(
        missing_id,
        &missing,
        "opencode",
        &[message(missing_id, 1, "assistant", "Offline transcript")],
    );

    local_session(&mut store, id);
    local_session(&mut store, adopted_id);
    let mut adopted = store.session_by_id(adopted_id).unwrap();
    let fingerprint = "a".repeat(64);
    adopted.original = Some(OriginalContext {
        fingerprint: fingerprint.clone(),
        task: "lead".into(),
        attempt: 1,
        thread: THREAD.into(),
        model: "fixture".into(),
    });
    store.save_session(&adopted).unwrap();
    let mut later = queued(
        &mut store,
        adopted_id,
        "deck2-after-adoption",
        Mode::ReadOnly,
    );
    later.phase = Phase::Completed;
    later.dispatch_ms = Some(crate::now());
    later.text = "Later Deck 2 answer".into();
    store.save(&mut later).unwrap();

    // Prior adoption projection represents the earlier prefix. It is separate
    // from Deck 2's existing session/receipt store.
    let adopted_db = f.destination.join("original-history.db");
    let db = Connection::open(&adopted_db).unwrap();
    fs::set_permissions(&adopted_db, fs::Permissions::from_mode(0o600)).unwrap();
    crate::history::adoption::init_projection(&db).unwrap();
    let reader = input::reader(f.sources.state.clone());
    let catalog = reader.catalog().unwrap();
    db.execute(
        "INSERT INTO adoption_meta VALUES ('source',?1),('catalog',?2)",
        params![catalog["source"].as_str(), catalog.to_string()],
    )
    .unwrap();
    let summary = json!({"sessionId":adopted_id,"projectId":crate::projects::id(f.project.to_str().unwrap()),
        "title":adopted_meta["title"],"createdAt":adopted_meta["createdAt"],"members":adopted_meta["members"]});
    db.execute(
        "INSERT INTO original_sessions VALUES (?1,?2,?3,?4,?5,?6,0,1)",
        params![
            adopted_id,
            summary["projectId"].as_str(),
            summary["createdAt"].as_str(),
            fingerprint,
            adopted_meta.to_string(),
            summary.to_string()
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO original_events VALUES (?1,1,'lead',1,'message.completed',?2)",
        params![adopted_id, format!("{}\n", adopted_rows[0]).as_bytes()],
    )
    .unwrap();
    drop(db);
    f.log(
        adopted_id,
        &[
            adopted_rows[0].clone(),
            message(adopted_id, 2, "assistant", "Later Deck 1 answer"),
        ],
    );

    write(
        &f.sources.config.as_ref().unwrap().join("config.json"),
        json!({"crossRunner":{
        "members":{"lead":{"runnerId":"codex","modelId":"fixture"}},
        "executionBudget":{"lead":1,"delegated":2},"maxConcurrentTasks":2}})
        .to_string(),
    );
    let dictation = f.sources.state.join("dictation");
    directory(&dictation);
    write(
        &dictation.join("settings.json"),
        json!({"selected":null,"language":"en"}).to_string(),
    );
    let web = f.sources.state.join("web");
    directory(&web);
    let push_parent = f._temp.path().join("push-fixture");
    directory(&push_parent);
    let push =
        crate::notification_store::Storage::open_local(&push_parent.join("notifications")).unwrap();
    let origin_key = json!(["legacy-device", "https://legacy.example"]).to_string();
    let mut push = push;
    push.add_device(&origin_key, 10).unwrap();
    push.enroll("legacy-device", 10).unwrap();
    push.replies
        .execute(
            "INSERT INTO replies VALUES (1,'reply-2-1',?1,'lead',1,1,2,100,'Historical reply')",
            [id],
        )
        .unwrap();
    push.outcome(&origin_key,&json!({"sessionId":id,"kind":"finished","key":"reply-2-1","replyId":"reply-2-1","revision":1,"seq":2,"ts":100}),"sent",110).unwrap();
    drop(push);
    for name in [
        "push.json",
        "push-attention.json",
        "push-attention.sqlite",
        "lead-replies.json",
        "lead-replies.sqlite",
    ] {
        let source = push_parent.join("notifications").join(name);
        write(&web.join(name), fs::read(source).unwrap());
    }
    write(
        &web.join("devices.json"),
        json!([{"id":"legacy-device","hash":"b".repeat(64),
        "name":"Legacy browser","createdAt":"2026-10-01T12:00:00Z"}])
        .to_string(),
    );
    let local_key =
        crate::notification_store::Storage::open_local(&f.destination.join("notifications"))
            .unwrap()
            .push["keys"]["publicKey"]
            .clone();

    let job = import_deck1(&mut store, &f.sources).unwrap();
    assert_eq!(job.status, "committed", "{:?}", job.items);
    let notifications = job
        .items
        .iter()
        .find(|i| i.kind == "notifications")
        .unwrap();
    assert_eq!(notifications.detail["replies"], 1);
    assert_eq!(notifications.detail["outcomes"], 1);
    let imported = store.imported_session_id(&job.id, id).unwrap().unwrap();
    assert_ne!(imported, id);
    assert_eq!(
        store
            .imported_session_id(&job.id, adopted_id)
            .unwrap()
            .as_deref(),
        Some(adopted_id)
    );
    assert_eq!(
        store.session_by_id(id).unwrap().title,
        "Deck 2 mixed-session"
    );
    assert_eq!(
        store
            .session_by_id(&imported)
            .unwrap()
            .contract
            .unwrap()
            .revision,
        7
    );
    assert_eq!(
        job.items
            .iter()
            .find(|i| i.source_id == missing_id)
            .unwrap()
            .detail["continuation"],
        "read_only_missing_project"
    );
    assert_eq!(
        job.items
            .iter()
            .find(|i| i.kind == "devices")
            .unwrap()
            .detail[0]["id"],
        "legacy-device"
    );
    assert_eq!(
        job.items
            .iter()
            .find(|i| i.kind == "notifications")
            .unwrap()
            .detail["archived"],
        true
    );
    let job_retry = import_deck1(&mut store, &f.sources).unwrap();
    assert_eq!(job.items.len(), job_retry.items.len());
    assert_eq!(
        store.imported_session_id(&job.id, id).unwrap().as_deref(),
        Some(imported.as_str())
    );
    assert!(!f.sources.state.join("daemon/daemon.lock").exists());

    let runner_files = make_runner_files(&f);
    let sentinel = f.project.join("tracked-source.txt");
    write(&sentinel, b"project files must remain byte-for-byte");
    let preview = f.scan(&store);
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    assert_eq!(preview.summary.projects, 2);
    assert_eq!(preview.summary.sessions.history_recap, 2);
    assert_eq!(preview.summary.sessions.read_only_missing_project, 1);
    assert_eq!(preview.summary.attachments, 1);
    assert_eq!(preview.summary.host_defaults, 3);
    assert_eq!(preview.summary.devices, 1);
    assert!(preview.summary.push);
    assert_eq!(
        preview
            .runner_edits
            .iter()
            .map(|edit| edit.runner.as_str())
            .collect::<std::collections::BTreeSet<_>>(),
        ["claude", "codex", "gemini", "opencode"]
            .into_iter()
            .collect()
    );
    let app = local_migration_app(&f);
    let (code, initial) = local_http(&app, "GET", "preview", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(initial["revision"], preview.revision);
    let (code, _) = local_http(
        &app,
        "POST",
        "run",
        Some(json!({
            "expectedRevision":preview.revision,"confirmDelete":true
        })),
    )
    .await;
    assert_eq!(code, StatusCode::ACCEPTED);
    let settled = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            let (_, reply) = local_http(&app, "GET", "status", None).await;
            if matches!(reply["job"]["stage"].as_str(), Some("completed" | "failed"))
                || reply["job"]["issue"].is_string()
            {
                break reply["job"].clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(settled["stage"], "completed", "{settled}");
    assert_eq!(
        settled["report"]["reclaimedBytes"],
        preview.reclaimable_bytes
    );
    assert_eq!(settled["report"]["imported"]["session"], 3);
    assert_eq!(
        settled["report"]["runnerEditsApplied"]
            .as_array()
            .unwrap()
            .len(),
        preview.runner_edits.len()
    );
    // Only legacy preferences and their ancestors survive. Simulate the
    // operator removing them before verifying the destination in isolation.
    let prefs = dictation.join("settings.json");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&prefs).unwrap()).unwrap(),
        json!({"selected":null,"language":"en"})
    );
    fs::remove_file(prefs).unwrap();
    fs::remove_dir(dictation).unwrap();
    fs::remove_dir(&f.sources.state).unwrap();
    for root in f.environment().roots() {
        assert!(!root.exists(), "retained {root:?}");
    }
    assert!(!f.destination.join("original-history.db").exists());
    assert_eq!(
        fs::read(sentinel).unwrap(),
        b"project files must remain byte-for-byte"
    );
    for (path, expected) in runner_files {
        assert_eq!(fs::read_to_string(path).unwrap(), expected);
    }

    drop(app);
    drop(store);
    let mut store = f.open();
    assert_eq!(f.verify(&mut store, &job.id).unwrap().status, "verified");
    assert_eq!(
        store
            .all()
            .unwrap()
            .iter()
            .filter(|r| r.phase == Phase::Queued)
            .count(),
        0
    );
    assert_eq!(
        store.get("deck2-after-adoption").unwrap().unwrap().text,
        "Later Deck 2 answer"
    );
    assert!(store.session_by_id(adopted_id).unwrap().original.is_none());
    assert_eq!(
        store.host_team_defaults().unwrap().max_concurrent_tasks,
        Some(2)
    );
    assert_eq!(
        crate::notification_store::Storage::open_local(&f.destination.join("notifications"))
            .unwrap()
            .push["keys"]["publicKey"],
        local_key
    );

    assert!(store.execution_project(missing_id).is_err());
    directory(&missing);
    store
        .select_project_folder(missing.to_str().unwrap())
        .unwrap();
    assert!(store.execution_project(missing_id).is_ok());

    let current = store.session_by_id(&imported).unwrap().contract.unwrap();
    store
        .assign_member(
            &imported,
            "lead",
            MemberAssignment {
                runner_id: "codex".into(),
                model_id: "fixture".into(),
                thinking: None,
            },
            current.revision,
        )
        .unwrap();
    let new = queued(&mut store, &imported, "new-imported-turn", Mode::SessionV1);
    assert_eq!(new.phase, Phase::Queued);
    let recap = crate::native_recap::prompt(
        &store,
        &new,
        "Codex",
        "opening imported history",
        new.prompt.clone(),
    )
    .unwrap();
    for text in [
        "Original question",
        "Retained partial answer",
        "Continue",
        "New Deck 2 input new-imported-turn",
    ] {
        assert!(recap.contains(text), "{recap}");
    }
    assert!(!recap.contains("NEVER REPLAY"));
    assert_eq!(
        store
            .pending_receipts()
            .unwrap()
            .iter()
            .filter(|r| r.phase == Phase::Queued)
            .count(),
        1
    );

    let app = crate::server::App::new(
        store,
        "localhost:8787".into(),
        PathBuf::from("/bin/true"),
        None,
        "test-admin".into(),
        "test-recovery".into(),
    );
    let routes = crate::history::routes().with_state(app);
    let (code, page) = get(
        &routes,
        &format!("/api/history/sessions/{imported}?includeTasks=true"),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let page: Value = serde_json::from_slice(&page).unwrap();
    let messages = page["messages"].as_array().unwrap();
    assert_eq!(messages[0]["data"]["text"], "Original question");
    assert_eq!(messages[1]["data"]["text"], "Retained partial answer");
    assert_eq!(messages[2]["data"]["answers"]["pick"], "Continue");
    assert_eq!(page["agentTasks"][0]["attempts"][0]["state"], "failed");
    assert_eq!(page["agentTasks"][0]["attempts"][1]["state"], "interrupted");
    let artifact = &page["agentTasks"][0]["attempts"][1]["result"]["reportArtifact"];
    let (code, bytes) = get(&routes, artifact["url"].as_str().unwrap()).await;
    assert_eq!(
        (code, bytes.as_slice()),
        (StatusCode::OK, report.as_slice())
    );
    let a = messages[0]["data"]["attachments"][0]["attachmentId"]
        .as_str()
        .unwrap();
    let (code, bytes) = get(
        &routes,
        &format!(
            "/api/history/sessions/{imported}/images/{a}?snapshot={}",
            page["snapshot"].as_str().unwrap()
        ),
    )
    .await;
    assert_eq!((code, bytes), (StatusCode::OK, image_bytes));
    assert_ne!(
        get(
            &routes,
            &format!(
                "/api/history/sessions/{adopted_id}/images/{a}?snapshot={}",
                page["snapshot"].as_str().unwrap()
            )
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, page) = get(&routes, &format!("/api/history/sessions/{adopted_id}")).await;
    let page: Value = serde_json::from_slice(&page).unwrap();
    assert_eq!(page["messages"][0]["data"]["text"], "Prior adopted answer");
    assert_eq!(page["messages"][1]["data"]["text"], "Later Deck 1 answer");
}

#[test]
fn missing_or_corrupt_attachments_block_verification_and_retry_is_idempotent() {
    let f = Fixture::new();
    let mut store = f.open();
    let id = "missing-assets";
    let (attachment, bytes) = image(&f, id, false);
    f.session(
        id,
        &f.project,
        "codex",
        &[event(
            id,
            1,
            "message.completed",
            "lead",
            "lead",
            json!({"role":"user","text":"With receipt","attachments":[attachment]}),
        )],
    );
    let job = import_deck1(&mut store, &f.sources).unwrap();
    assert!(
        job.items
            .iter()
            .any(|i| i.kind == "image" && i.status == "staged" && i.issue.is_some())
    );
    assert!(f.verify(&mut store, &job.id).is_err());
    image(&f, id, true);
    let path = f
        .sources
        .state
        .join("sessions")
        .join(id)
        .join("attachments")
        .join(format!("{IMAGE}.image"));
    write(&path, b"not an image");
    let job = import_deck1(&mut store, &f.sources).unwrap();
    assert!(
        job.items
            .iter()
            .any(|i| i.kind == "image" && i.issue.is_some())
    );
    assert!(f.verify(&mut store, &job.id).is_err());
    write(&path, bytes);
    let job = import_deck1(&mut store, &f.sources).unwrap();
    assert_eq!(f.verify(&mut store, &job.id).unwrap().status, "verified");
}

fn confirmed(revision: &str) -> cleanup::Request {
    cleanup::Request {
        expected_revision: revision.into(),
        confirm_delete: true,
        override_defaults: false,
        skip_runner_edit_ids: Default::default(),
        skip_unreadable_sessions: false,
        abandon_cleanup: false,
    }
}

fn admission_error(error: cleanup::AdmissionError) -> String {
    match error {
        cleanup::AdmissionError::Conflict(code) => code.into(),
        cleanup::AdmissionError::Storage(reason) => reason,
    }
}

fn make_runner_files(f: &Fixture) -> Vec<(PathBuf, String)> {
    let locations = f.environment().runners;
    let legacy_command = f.sources.data.as_ref().unwrap().join("servers/legacy");
    let mut retained = Vec::new();
    let mut fixture = |path: PathBuf, raw: String, expected: &str| {
        directory(path.parent().unwrap());
        write(&path, raw);
        retained.push((path, expected.to_owned()));
    };
    let toml = "model = \"gpt-fixture\"\n\n[mcp_servers.codebase-memory]\ncommand = \"/independent/codebase-memory-mcp\"\n";
    fixture(
        locations.codex.join("config.toml"),
        format!(
            "{toml}\n[mcp_servers.context7]\ncommand = \"{}\"\n",
            legacy_command.display()
        ),
        &format!("{toml}\n\n"),
    );
    let hooks = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"rtk hook codex"}]}]}}"#;
    fixture(
        locations.codex.join("hooks.json"),
        hooks.replace(
            "]}]}}",
            r#",{"type":"command","command":"node /profile/deck/hooks/deck-rtk-hook.cjs"}]}]}}"#,
        ),
        hooks,
    );
    let claude = r#"{"enabledPlugins":{"context-mode@independent":true},"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"rtk hook claude"}]}]}}"#;
    fixture(
        locations.claude.join("settings.json"),
        claude.replace(
            "]}]}}",
            r#",{"type":"command","command":"node /profile/developer-team-execution.js"}]}]}}"#,
        ),
        claude,
    );
    let global_claude = r#"{"projects":{"/other/project":{"mcpServers":{"independent":{"command":"independent"}},"trusted":true}}}"#;
    fixture(
        locations.claude_json,
        global_claude.replace(
            r#"{"command":"independent"}}"#,
            &format!(
                r#"{{"command":"independent"}},"legacy":{{"command":"{}"}}}}"#,
                legacy_command.display()
            ),
        ),
        global_claude,
    );
    let gemini = r#"{"mcpServers":{"native":{"command":"rtk","args":["hook","antigravity"]}}}"#;
    fixture(
        locations.gemini.join("config/mcp_config.json"),
        gemini.replace(
            r#"["hook","antigravity"]}}"#,
            &format!(
                r#"["hook","antigravity"]}},"legacy":{{"command":"{}"}}}}"#,
                legacy_command.display()
            ),
        ),
        gemini,
    );
    fixture(
        locations.gemini.join("config/plugins/rtk/index.js"),
        String::new(),
        "",
    );
    let opencode = "{\n  // Preserve this comment and trailing comma.\n  \"provider\": {\"custom\": {\"token\": \"opaque-runner-secret\"}},\n  \"mcp\": {\"codebase-memory-mcp\": {\"command\": [\"/independent/codebase-memory-mcp\"]},},\n  \"plugin\": [\"independent-plugin\",],\n}\n";
    let opencode_old = opencode
        .replace(
            r#"["/independent/codebase-memory-mcp"]},"#,
            &format!(
                r#"["/independent/codebase-memory-mcp"]}},"Serena":{{"command":["{}"]}},"#,
                legacy_command.display()
            ),
        )
        .replace(
            r#""independent-plugin","#,
            r#""independent-plugin","./plugin/deck-model-variants.js","#,
        );
    fixture(locations.opencode_config.unwrap(), opencode_old, opencode);
    retained
}

fn local_migration_app(f: &Fixture) -> axum::Router {
    let app = crate::server::App::with_browser_cookie(
        f.open(),
        "localhost:8787".into(),
        "/bin/true".into(),
        None,
        "admin".into(),
        "recovery".into(),
        "migration-fixture".into(),
    );
    *app.migration.environment.lock().unwrap() = Some(f.environment());
    crate::server::router(app)
}

async fn local_http(
    app: &axum::Router,
    method: &str,
    action: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/api/migration/{action}"))
        .header("host", "localhost:8787")
        .header("origin", "http://localhost:8787")
        .header("cookie", "deck2_8787=migration-fixture")
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
        .unwrap();
    request.extensions_mut().insert(axum::extract::ConnectInfo(
        "127.0.0.1:12345".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

// Only revision-bound pages expose paths; initial previews omit filesystem stamps.
#[tokio::test]
async fn migration_preview_pages_paths_without_transferring_the_inventory() {
    let f = Fixture::new();
    let reports = f.sources.state.join("backups");
    directory(&reports);
    for i in 0..101 {
        write(&reports.join(format!("backup-{i:03}")), "legacy");
    }
    let unknown = f.sources.cache.as_ref().unwrap().join("keep.txt");
    write(&unknown, "unrecognized");
    let expected = f.scan(&f.open());
    let app = local_migration_app(&f);
    let (status, body) = local_http(&app, "GET", "preview", None).await;
    assert_eq!(status, StatusCode::OK);
    let revision = body["revision"].as_str().unwrap();
    assert_eq!(revision, expected.revision);
    assert_eq!(body["deletionCount"], expected.deletions.len());
    assert_eq!(body["retainedCount"], expected.retained.len());
    assert!(body.get("deletions").is_none());
    assert!(body.get("retained").is_none());
    for page in 0..2 {
        let (status, body) = local_http(
            &app,
            "GET",
            &format!("details?revision={revision}&kind=deletions&page={page}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let expected_paths = expected
            .deletions
            .iter()
            .skip(page * 100)
            .take(100)
            .map(|item| json!({"path":item.path}))
            .collect::<Vec<_>>();
        assert_eq!(body["paths"], json!(expected_paths));
    }
    let (status, body) = local_http(
        &app,
        "GET",
        &format!("details?revision={revision}&kind=retained&page=0"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["paths"], json!(expected.retained));
    write(&reports.join("added"), "changed inventory");
    let (_, updated) = local_http(&app, "GET", "preview", None).await;
    assert_ne!(updated["revision"], revision);
    let (status, _) = local_http(
        &app,
        "GET",
        &format!("details?revision={revision}&kind=deletions&page=0"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

// Deck 1 roots can be public-readable, including the state root used by history reads.
#[test]
fn migration_accepts_non_writable_public_roots_but_rejects_unsafe_permissions() {
    let f = Fixture::new();
    let mut store = f.open();
    let env = f.environment();
    for root in env.roots() {
        fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
    }
    f.session(
        "live",
        &f.project,
        "codex",
        &[message("live", 1, "assistant", "Live")],
    );
    let cache = f.sources.cache.as_ref().unwrap();
    fs::set_permissions(cache, fs::Permissions::from_mode(0o777)).unwrap();
    let unsafe_preview = f.scan(&store);
    assert!(
        unsafe_preview
            .blockers
            .iter()
            .any(|issue| issue.contains(&*cache.to_string_lossy()))
    );
    assert!(import_deck1(&mut store, &f.sources).is_err());
    fs::set_permissions(cache, fs::Permissions::from_mode(0o755)).unwrap();
    let preview = f.scan(&store);
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    assert_eq!(preview.summary.projects, 1);
    let work = f.admit(&mut store, &preview.revision);
    cleanup::execute(&mut store, work).unwrap();
    assert!(env.roots().iter().all(|path| !path.exists()));
}

// A catalog is optional in an existing adoption projection, even with ready rows.
#[test]
fn migration_discovers_live_and_adopted_sessions_without_an_adopted_catalog() {
    let f = Fixture::new();
    let mut store = f.open();
    let archived_project = f._temp.path().join("archived-project");
    directory(&archived_project);
    let archived = "archived";
    let row = message(archived, 1, "assistant", "Archived");
    let metadata = f.session(
        archived,
        &archived_project,
        "codex",
        std::slice::from_ref(&row),
    );
    fs::remove_dir_all(f.sources.state.join("sessions").join(archived)).unwrap();
    f.session(
        "live",
        &f.project,
        "codex",
        &[message("live", 1, "assistant", "Live")],
    );
    let path = f.destination.join("original-history.db");
    let db = Connection::open(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    crate::history::adoption::init_projection(&db).unwrap();
    let source = input::reader(f.sources.state.clone()).catalog().unwrap();
    db.execute(
        "INSERT INTO adoption_meta VALUES ('source',?1)",
        [source["source"].as_str()],
    )
    .unwrap();
    let project = crate::projects::id(archived_project.to_str().unwrap());
    let summary = json!({"sessionId":archived,"projectId":project,"title":metadata["title"],
        "createdAt":metadata["createdAt"],"members":metadata["members"]});
    db.execute(
        "INSERT INTO original_sessions VALUES (?1,?2,?3,?4,?5,?6,0,1)",
        params![
            archived,
            project,
            metadata["createdAt"].as_str(),
            "a".repeat(64),
            metadata.to_string(),
            summary.to_string()
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO original_events VALUES (?1,1,'lead',1,'message.completed',?2)",
        params![archived, format!("{row}\n").as_bytes()],
    )
    .unwrap();
    drop(db);

    let preview = f.scan(&store);
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    assert_eq!(preview.summary.projects, 2);
    assert_eq!(preview.summary.sessions.history_recap, 2);
    let job = import_deck1(&mut store, &f.sources).unwrap();
    f.verify(&mut store, &job.id).unwrap();
    assert!(store.session_by_id(archived).is_ok());
    assert!(store.session_by_id("live").is_ok());
}

// The managed bundle uses the same bound when scanning, backing up and restoring.
#[test]
fn migration_accepts_large_managed_plugins_and_reports_unsafe_paths_once() {
    let f = Fixture::new();
    let store = f.open();
    let env = f.environment();
    let plugin = env.runners.opencode_dirs[0].join("plugins/developer-team-execution.js");
    directory(plugin.parent().unwrap());
    let bytes = vec![b' '; 17_341_665];
    write(&plugin, &bytes);
    fs::set_permissions(&plugin, fs::Permissions::from_mode(0o666)).unwrap();
    let unsafe_preview = f.scan(&store);
    let issue = unsafe_preview
        .blockers
        .iter()
        .find(|issue| issue.contains(&*plugin.to_string_lossy()))
        .unwrap();
    assert_eq!(issue.matches(&*plugin.to_string_lossy()).count(), 1);
    fs::set_permissions(&plugin, fs::Permissions::from_mode(0o600)).unwrap();
    let preview = f.scan(&store);
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    assert!(preview.runner_edits.iter().any(|edit| edit.path == plugin));
    runners::references(&env.runners, &env.roots()).unwrap();
    let backups = f._temp.path().join("runner-backups");
    directory(&backups);
    let patches = runners::prepare(&preview.runners, &BTreeSet::new(), &backups).unwrap();
    runners::apply(&patches).unwrap();
    assert!(!plugin.exists());
    let records = patches
        .into_iter()
        .map(|patch| patch.record)
        .collect::<Vec<_>>();
    runners::rollback(&records, &backups).unwrap();
    assert_eq!(fs::read(&plugin).unwrap(), bytes);
}

// Reclaim Deck 1 artifacts while protecting repositories, links and unknown siblings.
#[test]
fn migration_reclaims_legacy_artifact_trees_without_crossing_protected_entries() {
    let f = Fixture::new();
    let mut store = f.open();
    let state = &f.sources.state;
    let config = f.sources.config.as_ref().unwrap();
    let data = f.sources.data.as_ref().unwrap();
    let cache = f.sources.cache.as_ref().unwrap();
    let paths = [
        state.join("web/listener.json"),
        state.join("workspace-backups/run/archive"),
        state.join("daemon/restarts/log"),
        state.join("backups/db"),
        state.join("history/a"),
        state.join("interactive-search/a"),
        state.join("logs/a"),
        state.join("runner-fences/a"),
        state.join("runner-history/a"),
        state.join("runtime/a"),
        state.join("secrets/a"),
        state.join("supermemory-runtime.jsonl.1"),
        state.join("supermemory-sessions.json"),
        state.join("state.yaml"),
        state.join("manifest.json"),
        config.join("config.json.bak.old"),
        config.join("config.json.before-a"),
        config.join("manifest.json"),
        config.join("state.yaml"),
        config.join("supermemory-settings"),
        data.join("claude/a"),
        data.join("codex/a"),
        data.join("pi/a"),
        data.join("tools/a"),
        data.join("opencode/a"),
        data.join("backups/a"),
        cache.join("backups/a"),
        cache.join("opencode/a"),
        cache.join("opencode-model-inventory/a"),
        cache.join("pi/a"),
        cache.join("releases/download"),
        cache.join("release-v1/archive"),
    ];
    for path in &paths {
        directory(path.parent().unwrap());
        write(path, "legacy artifact");
    }
    let repository = state.join("backups/project");
    directory(&repository.join(".git"));
    write(&repository.join("file"), "project data");
    let standalone_git = data.join("tools/isolated/.git");
    directory(&standalone_git);
    write(&standalone_git.join("config"), "git data");
    let symlink = cache.join("releases/link");
    std::os::unix::fs::symlink(&f.project, &symlink).unwrap();
    let unknown = cache.join("personal.txt");
    write(&unknown, "user data");
    let unsafe_file = state.join("daemon/writable");
    write(&unsafe_file, "untrusted data");
    fs::set_permissions(&unsafe_file, fs::Permissions::from_mode(0o666)).unwrap();

    let preview = f.scan(&store);
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    for path in &paths {
        assert!(
            preview.deletions.iter().any(|item| item.path == *path),
            "{path:?}"
        );
    }
    assert!(
        preview
            .deletions
            .iter()
            .all(|item| !item.path.starts_with(&standalone_git))
    );
    let work = f.admit(&mut store, &preview.revision);
    cleanup::execute(&mut store, work).unwrap();
    assert!(paths.iter().all(|path| !path.exists()));
    for path in [
        repository.join("file"),
        standalone_git.join("config"),
        symlink,
        unknown,
        unsafe_file,
    ] {
        assert!(path.symlink_metadata().is_ok(), "{path:?}");
    }
}

// Protects read-only preflight and hard-link accounting. An unknown sibling
// and an independent hard link remain untouched and may hold the last inode link.
#[test]
fn preview_is_stable_redacted_and_retains_unrecognized_paths() {
    let f = Fixture::new();
    let runner_files = make_runner_files(&f);
    let mut store = f.open();
    let config = f.sources.config.as_ref().unwrap().join("config.json");
    write(&config, r#"{"secret":"opaque-config-secret"}"#);
    let report = f.sources.data.as_ref().unwrap().join("report.txt");
    let report2 = f.sources.data.as_ref().unwrap().join("report-copy.txt");
    write(&report, "available evidence");
    fs::hard_link(&report, &report2).unwrap();
    let unknown = f.sources.cache.as_ref().unwrap().join("personal.txt");
    write(&unknown, b"unexpected");
    let web = f.sources.state.join("web");
    directory(&web);
    write(
        &web.join("devices.json"),
        json!([{"id":"legacy-device","hash":"b".repeat(64),
        "name":"opaque-device-secret","createdAt":"2026-10-01T12:00:00Z"}])
        .to_string(),
    );
    let id = "preview-session";
    f.session(
        id,
        &f.project,
        "codex",
        &[
            event(
                id,
                1,
                "task.created",
                "lead",
                "lead",
                json!({"runnerId":"codex","modelId":"fixture"}),
            ),
            event(
                id,
                2,
                "task.result",
                "lead",
                "lead",
                json!({"reportArtifact":{"path":report}}),
            ),
            event(
                id,
                3,
                "task.result",
                "lead",
                "lead",
                json!({"reportArtifact":{"path":report2}}),
            ),
        ],
    );
    let first = f.scan(&store);
    let serialized = http::preview_summary(&first).to_string();
    for secret in [
        "opaque-config-secret",
        "opaque-runner-secret",
        "opaque-device-secret",
        &"b".repeat(64),
    ] {
        assert!(!serialized.contains(secret));
    }
    assert_eq!(first.revision, f.scan(&store).revision);
    assert!(first.blockers.is_empty(), "{:?}", first.blockers);
    assert_eq!(first.summary.devices, 1);
    assert!(first.retained.iter().any(|item| item.path == unknown));
    assert!(
        first
            .deletions
            .iter()
            .filter(|item| [report.as_path(), report2.as_path()].contains(&item.path.as_path()))
            .count()
            == 2
    );
    use std::os::unix::fs::MetadataExt;
    let report_bytes = fs::metadata(&report).unwrap().blocks() * 512;
    let external_link = f.project.join("same-inode");
    fs::hard_link(&report, &external_link).unwrap();
    let second = f.scan(&store);
    assert_ne!(second.revision, first.revision);
    assert_eq!(
        second.reclaimable_bytes + report_bytes,
        first.reclaimable_bytes
    );
    let work = f.admit(&mut store, &second.revision);
    cleanup::execute(&mut store, work).unwrap();
    assert_eq!(
        cleanup::status(&store)
            .unwrap()
            .unwrap()
            .report
            .reclaimed_bytes,
        second.reclaimable_bytes
    );
    assert_eq!(fs::read(unknown).unwrap(), b"unexpected");
    assert_eq!(fs::read(external_link).unwrap(), b"available evidence");
    assert!(runner_files.iter().all(|(file, _)| file.exists()));
}

#[tokio::test]
async fn stale_unconfirmed_and_missing_attachment_requests_leave_sources_untouched() {
    let f = Fixture::new();
    let id = "missing-image";
    let (attachment, _) = image(&f, id, false);
    f.session(
        id,
        &f.project,
        "codex",
        &[event(
            id,
            1,
            "message.completed",
            "lead",
            "lead",
            json!({"role":"user","text":"Missing image","attachments":[attachment]}),
        )],
    );
    let session_dir = f.sources.state.join("sessions").join(id);
    let link = session_dir.join("source-link");
    std::os::unix::fs::symlink(&f.project, &link).unwrap();
    let unsafe_file = session_dir.join("group-writable");
    write(&unsafe_file, "preserve");
    fs::set_permissions(&unsafe_file, fs::Permissions::from_mode(0o660)).unwrap();
    let git = session_dir.join("repository");
    directory(&git.join(".git"));
    let app = local_migration_app(&f);
    let (_, before) = local_http(&app, "GET", "preview", None).await;
    assert_eq!(before["blockers"], json!([]));
    assert_eq!(before["unreadableSessions"][0]["id"], id);
    assert!(before["unreadableSessions"][0]["reason"].is_string());
    let revision = before["revision"].as_str().unwrap();
    let (status, details) = local_http(
        &app,
        "GET",
        &format!("details?revision={revision}&kind=retained&page=0"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let paths = details["paths"].as_array().unwrap();
    for path in [&link, &unsafe_file, &git] {
        assert!(paths.iter().any(|entry| entry["path"] == json!(path)));
    }
    let (status, body) = local_http(
        &app,
        "POST",
        "run",
        Some(json!({"expectedRevision":revision})),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("migration-confirmation-required")
        )
    );
    let (status, body) = local_http(
        &app,
        "POST",
        "run",
        Some(json!({"expectedRevision":revision,"confirmDelete":true})),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("migration-skip-unreadable-required")
        )
    );
    write(&f.sources.state.join("unexpected"), "deletion set changed");
    let (status, body) = local_http(
        &app,
        "POST",
        "run",
        Some(json!({"expectedRevision":revision,"confirmDelete":true})),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("migration-stale"))
    );
    assert!(f.sources.state.join("sessions").join(id).is_dir());
    let (_, state) = local_http(&app, "GET", "status", None).await;
    assert!(state["job"].is_null());
}

// Consent covers only the reviewed unreadable sessions, even on a retry after
// a strict import has already recorded an unresolved issue for that session.
#[tokio::test]
async fn migration_skips_only_acknowledged_corrupt_sessions() {
    let f = Fixture::new();
    let healthy = "healthy";
    let corrupt = "corrupt";
    let healthy_events = [message(healthy, 1, "assistant", "Keep this message")];
    f.session(
        corrupt,
        &f.project,
        "codex",
        &[
            message(corrupt, 1, "assistant", "First"),
            message(corrupt, 1, "assistant", "Duplicate sequence"),
        ],
    );
    let mut store = f.open();
    let strict = import_deck1(&mut store, &f.sources).unwrap();
    assert!(f.verify(&mut store, &strict.id).is_err());
    f.session(healthy, &f.project, "codex", &healthy_events);
    let app = local_migration_app(&f);
    let (_, preview) = local_http(&app, "GET", "preview", None).await;
    assert_eq!(preview["blockers"], json!([]));
    assert_eq!(preview["unreadableSessions"].as_array().unwrap().len(), 1);
    assert_eq!(preview["unreadableSessions"][0]["id"], corrupt);
    assert!(
        preview["unreadableSessions"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("sequence")
    );
    assert_eq!(preview["summary"]["sessions"]["history_recap"], 1);
    let revision = &preview["revision"];
    let request = |skip| {
        json!({
            "expectedRevision": revision, "confirmDelete": true, "skipUnreadableSessions": skip,
        })
    };
    let (status, rejected) = local_http(&app, "POST", "run", Some(request(false))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(rejected["code"], "migration-skip-unreadable-required");
    assert!(cleanup::status(&store).unwrap().is_none());

    f.log(
        healthy,
        &[message(healthy, 2, "assistant", "Newly corrupt")],
    );
    let (status, rejected) = local_http(&app, "POST", "run", Some(request(true))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(rejected["code"], "migration-stale");
    assert!(cleanup::status(&store).unwrap().is_none());

    f.log(healthy, &healthy_events);
    let (_, preview) = local_http(&app, "GET", "preview", None).await;
    let (status, _) = local_http(
        &app,
        "POST",
        "run",
        Some(json!({
            "expectedRevision": preview["revision"], "confirmDelete": true,
            "skipUnreadableSessions": true,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let job = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let (_, state) = local_http(&app, "GET", "status", None).await;
            let job = state["job"].clone();
            if matches!(job["stage"].as_str(), Some("completed" | "failed"))
                || !job["issue"].is_null()
            {
                break job;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(job["stage"], "completed", "{job}");
    assert_eq!(job["report"]["skippedUnreadableSessions"], json!([corrupt]));
    assert_eq!(job["report"]["imported"]["session"], 1);
    assert!(
        store
            .session_by_id(healthy)
            .unwrap()
            .imported_history
            .is_some()
    );
    assert!(store.session_by_id(corrupt).is_err());
    for id in [healthy, corrupt] {
        assert!(!f.sources.state.join("sessions").join(id).exists());
    }

    let later = "later";
    f.session(
        later,
        &f.project,
        "codex",
        &[message(later, 1, "assistant", "An unrelated later import")],
    );
    let next = import_deck1(&mut store, &f.sources).unwrap();
    assert_eq!(f.verify(&mut store, &next.id).unwrap().status, "verified");
    assert!(store.session_by_id(later).is_ok());
}

// Protects the order of verification and rollback. An external edit made
// after backups and a successful earlier patch survives the failing preimage.
#[test]
fn concurrent_runner_change_rolls_back_prior_edits_and_keeps_sources() {
    let f = Fixture::new();
    let files = make_runner_files(&f);
    let first = files.iter().map(|(path, _)| path).min().unwrap().clone();
    let last = files
        .iter()
        .filter(|(path, _)| path.file_name().unwrap() != "index.js")
        .map(|(path, _)| path)
        .max()
        .unwrap()
        .clone();
    let original = fs::read(&first).unwrap();
    let source = f.sources.config.as_ref().unwrap().join("config.json");
    write(&source, "{}");
    let mut store = f.open();
    let plan = f.scan(&store);
    let work = f.admit(&mut store, &plan.revision);
    let external = b"{\"userAdded\":true}";
    let saw_prior_patch = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = saw_prior_patch.clone();
    let first_check = first.clone();
    let last_check = last.clone();
    let original_check = original.clone();
    runners::APPLY_PROBE.with(|probe| {
        *probe.borrow_mut() = Some(Box::new(move |path| {
            if path == last_check {
                observed.store(
                    fs::read(&first_check).unwrap() != original_check,
                    std::sync::atomic::Ordering::Relaxed,
                );
                write(path, external);
            }
        }));
    });
    let result = cleanup::execute(&mut store, work);
    runners::APPLY_PROBE.with(|probe| *probe.borrow_mut() = None);
    result.unwrap();
    assert!(saw_prior_patch.load(std::sync::atomic::Ordering::Relaxed));
    let status = cleanup::status(&store).unwrap().unwrap();
    assert_eq!(status.stage, "failed");
    assert!(status.issue.unwrap().contains("changed after preview"));
    assert_eq!(fs::read(first).unwrap(), original);
    assert_eq!(fs::read(last).unwrap(), external);
    assert_eq!(fs::read(source).unwrap(), b"{}");
    for root in f.environment().roots() {
        assert!(root.exists());
    }
}

// Protects restart recovery against a directory alias introduced after both
// verification steps. The planned entries are never resolved through it.
#[test]
fn verified_cleanup_resumes_without_following_a_replaced_directory() {
    let f = Fixture::new();
    let id = "legacy-session";
    f.session(
        id,
        &f.project,
        "codex",
        &[message(id, 1, "assistant", "Keep this reply")],
    );
    let sentinel = f.project.join("000001.jsonl");
    write(&sentinel, b"sentinel repository content");
    let git = f.project.join(".git");
    directory(&git);
    write(&git.join("config"), "[core]\n");
    let mut store = f.open();
    let plan = f.scan(&store);
    let work = f.admit(&mut store, &plan.revision);
    cleanup::prepare_verified_for_restart(&mut store, work).unwrap();
    assert_eq!(cleanup::status(&store).unwrap().unwrap().stage, "cleanup");
    drop(store);

    let events = f.sources.state.join("sessions").join(id).join("events");
    fs::rename(&events, events.with_file_name("retained-events")).unwrap();
    std::os::unix::fs::symlink(&f.project, &events).unwrap();
    let mut store = f.open();
    cleanup::execute(&mut store, cleanup::Work::Resume).unwrap();
    let status = cleanup::status(&store).unwrap().unwrap();
    assert_eq!(status.stage, "completed");
    assert!(
        status
            .report
            .retained
            .iter()
            .any(|item| item.path.starts_with(&events))
    );
    assert!(events.symlink_metadata().unwrap().is_symlink());
    assert_eq!(fs::read(sentinel).unwrap(), b"sentinel repository content");
    assert_eq!(fs::read(git.join("config")).unwrap(), b"[core]\n");
    assert!(store.session_by_id(id).unwrap().imported_history.is_some());
    assert!(!f.sources.config.as_ref().unwrap().exists());
    cleanup::execute(&mut store, cleanup::Work::Resume).unwrap();
    assert_eq!(
        cleanup::status(&store)
            .unwrap()
            .unwrap()
            .report
            .reclaimed_bytes,
        status.report.reclaimed_bytes
    );
}

#[test]
fn preview_warns_about_a_live_deck1_socket() {
    let f = Fixture::new();
    let store = f.open();
    let path = f.sources.state.join("daemon");
    directory(&path);
    let socket = path.join("daemon.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let preview = f.scan(&store);
    assert!(!preview.warnings.is_empty());
    assert!(!preview.blockers.is_empty());
    assert!(socket.symlink_metadata().is_ok());
    assert!(!path.join("daemon.lock").exists());
    drop(listener);
    assert!(f.scan(&store).blockers.is_empty());
}

// Protects contribution-level opt-out, JSONC trailing commas, and stale discovery
// when only a recognized runner entry remains.
#[test]
fn runner_only_preview_and_per_contribution_skip_preserve_exact_bytes() {
    let f = Fixture::new();
    let mut store = f.open();
    let environment = f.environment();
    for root in environment.roots() {
        fs::remove_dir(root).unwrap();
    }
    assert!(!f.scan(&store).detected);

    let config = environment.runners.opencode_config.unwrap();
    directory(config.parent().unwrap());
    let input = r#"{"plugin":["independent","./plugin/deck-model-variants.js","./plugins/developer-team-execution.js",]}"#;
    write(&config, input);
    let preview = f.scan(&store);
    assert!(preview.detected);
    assert!(preview.deletions.is_empty());
    assert_eq!(preview.runner_edits.len(), 2);
    let skipped = preview
        .runner_edits
        .iter()
        .find(|edit| edit.selector == "/plugin/1")
        .unwrap()
        .id
        .clone();
    let mut request = confirmed(&preview.revision);
    request.skip_runner_edit_ids.insert(skipped.clone());
    let (_, work) = cleanup::admit(&mut store, request, || Ok(f.environment()))
        .unwrap_or_else(|error| panic!("{}", admission_error(error)));
    cleanup::execute(&mut store, work.unwrap()).unwrap();
    let report = cleanup::status(&store).unwrap().unwrap().report;
    assert_eq!(report.runner_edits_applied.len(), 1);
    assert!(report.runner_edit_ids_skipped.contains(&skipped));
    assert_eq!(
        fs::read_to_string(config).unwrap(),
        r#"{"plugin":["independent","./plugin/deck-model-variants.js",]}"#
    );
}

// Exercises the actual environment discovery and router without any test
// overrides on App. Environment changes stay inside a dedicated child.
#[tokio::test]
async fn production_router_discovers_xdg_and_runner_inputs() {
    const CHILD: &str = "DECK2_MIGRATION_PREVIEW_FIXTURE";
    if let Some(base) = std::env::var_os(CHILD) {
        let base = PathBuf::from(base);
        let project = base.join("project");
        let state = base.join("deck2");
        let store = Store::open(&state.join("state.db"), project.to_str().unwrap()).unwrap();
        let app = crate::server::App::with_browser_cookie(
            store,
            "localhost:8787".into(),
            "/bin/true".into(),
            None,
            "admin".into(),
            "recovery".into(),
            "migration-fixture".into(),
        );
        *app.artifact_store.lock().unwrap() = Some(base.join("artifacts"));
        let (status, preview) =
            local_http(&crate::server::router(app), "GET", "preview", None).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["detected"], true);
        assert_eq!(preview["summary"]["hostDefaults"], 1);
        assert_eq!(preview["runnerEdits"][0]["runner"], "opencode");
        assert_eq!(
            preview["runnerEdits"][0]["path"],
            json!(base.join("explicit.jsonc"))
        );
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    for name in ["config/deck", "project", "deck2", "home"] {
        directory(&base.join(name));
    }
    write(
        &base.join("config/deck/config.json"),
        r#"{"crossRunner":{"maxConcurrentTasks":1}}"#,
    );
    let explicit = base.join("explicit.jsonc");
    write(
        &explicit,
        r#"{"plugin":["./plugin/deck-model-variants.js",]}"#,
    );
    let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
    cmd.arg("--exact")
        .arg("migration::tests::production_router_discovers_xdg_and_runner_inputs")
        .env(CHILD, base)
        .env("HOME", base.join("home"))
        .env("XDG_CONFIG_HOME", base.join("config"))
        .env("XDG_STATE_HOME", base.join("state"))
        .env("XDG_CACHE_HOME", base.join("cache"))
        .env("XDG_DATA_HOME", base.join("data"))
        .env("CODEX_HOME", base.join("codex"))
        .env("CLAUDE_CONFIG_DIR", base.join("claude"))
        .env("OPENCODE_CONFIG", explicit)
        .env_remove("OPENCODE_CONFIG_DIR")
        .kill_on_drop(true);
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), cmd.output())
        .await
        .expect("production migration preview stalled")
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
}

#[test]
fn cleanup_retains_skipped_and_unrecognized_runner_references() {
    let f = Fixture::new();
    let hooks = f.sources.data.as_ref().unwrap().join("claude/hooks");
    directory(&hooks);
    let skipped = hooks.join("deck-rtk-hook.cjs");
    let unrecognized = hooks.join("developer-team-execution.js");
    let unrelated = f.sources.config.as_ref().unwrap().join("config.json");
    for path in [&skipped, &unrecognized] {
        write(path, "legacy hook");
    }
    write(&unrelated, "{}");
    let codex = f.environment().runners.codex;
    directory(&codex);
    write(
        &codex.join("config.toml"),
        format!(
            "model_instructions_file = \"{}\"\n[mcp_servers.legacy]\ncommand = \"{}\"\n",
            unrecognized.display(),
            skipped.display()
        ),
    );
    let mut store = f.open();
    let preview = f.scan(&store);
    assert_eq!(preview.runner_edits.len(), 1);
    let mut request = confirmed(&preview.revision);
    request
        .skip_runner_edit_ids
        .insert(preview.runner_edits[0].id.clone());
    let (_, work) = cleanup::admit(&mut store, request, || Ok(f.environment()))
        .unwrap_or_else(|error| panic!("{}", admission_error(error)));
    cleanup::execute(&mut store, work.unwrap()).unwrap();

    let status = cleanup::status(&store).unwrap().unwrap();
    assert_eq!(status.stage, "completed");
    for path in [skipped, unrecognized] {
        assert!(path.is_file(), "runner dependency was deleted: {path:?}");
        assert!(
            status.report.retained.iter().any(|entry| {
                entry.path == path && entry.reason.contains("runner configuration")
            })
        );
    }
    assert!(!unrelated.exists());
}

#[test]
fn cleanup_resumes_after_runner_settings_and_imported_sessions_change() {
    let f = Fixture::new();
    let id = "legacy-session";
    f.session(
        id,
        &f.project,
        "codex",
        &[message(id, 1, "assistant", "Imported before cleanup")],
    );
    let claude = f.environment().runners.claude_json;
    directory(claude.parent().unwrap());
    let hooks = f.sources.data.as_ref().unwrap().join("claude/hooks");
    directory(&hooks);
    let hook = hooks.join("deck-rtk-hook.cjs");
    write(&hook, "legacy hook");
    write(
        &claude,
        json!({"mcpServers": {"legacy": {"command": hook}}}).to_string(),
    );
    let mut store = f.open();
    let plan = f.scan(&store);
    let work = f.admit(&mut store, &plan.revision);
    cleanup::prepare_verified_for_restart(&mut store, work).unwrap();
    let pending = cleanup::status(&store).unwrap().unwrap();
    assert_eq!(pending.stage, "cleanup");
    let backup = f.destination.join("migration-rollback").join(pending.id);
    assert!(backup.join("0.original").exists());
    drop(store);

    let rewritten = json!({"numStartups": 42, "settings": {"stillUsed": hook}});
    write(&claude, rewritten.to_string());
    let mut store = f.open();
    store
        .set_host_team_defaults(&serde_json::from_value(json!({"maxConcurrentTasks": 1})).unwrap())
        .unwrap();
    // Simulate the session row already being gone while the import receipt remains.
    assert_eq!(
        store
            .conn
            .execute("DELETE FROM sessions WHERE id=?1", [id])
            .unwrap(),
        1
    );
    drop(store);

    let mut store = f.open();
    cleanup::execute(&mut store, cleanup::Work::Resume).unwrap();
    let status = cleanup::status(&store).unwrap().unwrap();
    assert_eq!(status.stage, "completed", "{:?}", status.issue);
    assert!(store.session_by_id(id).is_err());
    assert_eq!(
        store.host_team_defaults().unwrap().max_concurrent_tasks,
        Some(1)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(claude).unwrap()).unwrap(),
        rewritten
    );
    assert!(
        hook.is_file(),
        "reference added during the pause must be retained"
    );
    assert!(!f.sources.state.exists());
    assert!(!backup.exists());
}

#[test]
fn cleanup_rejects_a_reclamation_row_outside_the_confirmed_roots() {
    let f = Fixture::new();
    let mut store = f.open();
    let plan = f.scan(&store);
    let work = f.admit(&mut store, &plan.revision);
    cleanup::prepare_verified_for_restart(&mut store, work).unwrap();
    let cache = f.sources.cache.as_ref().unwrap();
    let outside = f._temp.path().join("unrelated");
    directory(&outside);
    let stamp = super::fs::Stamp::of(&outside.metadata().unwrap());
    store
        .conn
        .execute(
            "UPDATE migration_reclamation SET path=?2,
            body=json_set(body,'$.path',?2,'$.root',?2,'$.stamp',json(?3))
         WHERE path=?1",
            params![
                cache.to_str().unwrap(),
                outside.to_str().unwrap(),
                serde_json::to_string(&stamp).unwrap(),
            ],
        )
        .unwrap();

    cleanup::execute(&mut store, cleanup::Work::Resume).unwrap();

    let status = cleanup::status(&store).unwrap().unwrap();
    assert_eq!(status.stage, "completed");
    assert!(outside.is_dir());
    assert!(
        status
            .report
            .retained
            .iter()
            .any(|entry| entry.path == outside)
    );
    assert!(cache.is_dir());
    assert!(!f.sources.state.exists());
}

#[tokio::test]
async fn paused_cleanup_can_be_stopped_and_a_fresh_preview_admitted() {
    let f = Fixture::new();
    let settings = f.sources.config.as_ref().unwrap().join("config.json");
    write(&settings, "{}");
    // Start the router before staging the migration so startup recovery cannot
    // race the stop request for an already-paused cleanup.
    let app = local_migration_app(&f);
    let mut store = f.open();
    let plan = f.scan(&store);
    let work = f.admit(&mut store, &plan.revision);
    cleanup::prepare_verified_for_restart(&mut store, work).unwrap();

    let lock = f.sources.state.join("daemon.lock");
    write(&lock, "Deck 1 active");
    cleanup::execute(&mut store, cleanup::Work::Resume).unwrap();
    let paused = cleanup::status(&store).unwrap().unwrap();
    assert!(paused.issue.is_some());
    assert!(settings.exists());
    let (code, stopped) = local_http(
        &app,
        "POST",
        "run",
        Some(json!({"expectedRevision":paused.revision,"abandonCleanup":true})),
    )
    .await;
    assert_eq!(code, StatusCode::ACCEPTED);
    assert_eq!(stopped["job"]["id"], paused.id);
    assert_eq!(stopped["job"]["stage"], "completed");
    assert!(stopped["job"]["progress"]["retained"].as_u64().unwrap() > 0);

    fs::remove_file(lock).unwrap();
    let reviewed = f.scan(&store);
    let work = f.admit(&mut store, &reviewed.revision);
    let next = cleanup::status(&store).unwrap().unwrap();
    assert_ne!(next.id, paused.id);
    cleanup::execute(&mut store, work).unwrap();
    assert!(!settings.exists());
}

// Opt-in probe of the real preview. Open the Deck 2 store read-only and never
// admit a run, so the probe cannot import, patch runners, or reclaim files.
#[test]
#[ignore = "requires a live Deck 1 installation and explicit local inputs"]
fn live_preview_is_read_only() {
    let destination = PathBuf::from(std::env::var_os("DECK2_MIGRATION_TEST_STATE").unwrap());
    let db = Connection::open_with_flags(
        destination.join("state.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.pragma_update(None, "query_only", true).unwrap();
    let protected = db
        .prepare("SELECT json_extract(body, '$.root') FROM projects")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let env = preview::Environment::discover(
        destination,
        crate::managed_tools::default_root().unwrap(),
        Path::new("codex"),
    )
    .unwrap();
    let preview = preview::scan(&env, protected).unwrap();
    let sessions = &preview.summary.sessions;
    let healthy = sessions.native + sessions.history_recap + sessions.read_only_missing_project;
    let expected = std::env::var("DECK2_MIGRATION_TEST_UNREADABLE").unwrap();
    let expected_ids: Vec<_> = expected.split_whitespace().collect();
    let ids: Vec<_> = preview
        .unreadable_sessions
        .iter()
        .map(|session| session.id.as_str())
        .collect();
    eprintln!(
        "blockers: {:?}, unreadableSessions: {:?}, healthy sessions: {healthy}, estimated reclaimable bytes: {}",
        preview.blockers, preview.unreadable_sessions, preview.reclaimable_bytes
    );
    assert!(preview.blockers.is_empty());
    assert_eq!(ids, expected_ids);
    assert_eq!(
        healthy,
        std::env::var("DECK2_MIGRATION_TEST_HEALTHY")
            .unwrap()
            .parse::<usize>()
            .unwrap()
    );
}

// Confirmed migration removes only the design payload identified at preview.
#[test]
fn migration_removes_deck1_frontend_design_skills_and_reports_paths() {
    let fixture = Fixture::new();
    let env = fixture.environment();
    let shared = env.home.join(".agents/skills");
    let codex = &env.runners.codex;
    let known = ["frontend-design", "deck-frontend-design", "baseline-ui", "better-ui"]
        .map(|id| shared.join(id));
    let mut hashes = serde_json::Map::new();
    for skill in &known {
        let path = skill.join("SKILL.md");
        let id = skill.file_name().unwrap().to_str().unwrap();
        let body = format!("Legacy Deck 1 package for {id}");
        fs::create_dir_all(skill).unwrap();
        fs::write(path, &body).unwrap();
        hashes.insert(format!(".agents/skills/{id}/SKILL.md"), json!(crate::tasks::digest(body.as_bytes())));
    }
    let receipt = json!({"version": 1, "runnerId": "codex", "root": codex, "files": hashes});
    fs::create_dir_all(codex.join("deck")).unwrap();
    fs::write(codex.join("deck/manifest.json"), receipt.to_string()).unwrap();
    let edited = known[3].join("custom-notes.md");
    fs::write(&edited, "User notes").unwrap();
    let mut store = fixture.open();
    let preview = fixture.scan(&store);
    assert_eq!(preview.design_removals.len(), 3);
    let work = fixture.admit(&mut store, &preview.revision);
    cleanup::execute(&mut store, work).unwrap();
    let result = cleanup::status(&store).unwrap().unwrap();
    assert_eq!(result.stage, "completed");
    assert_eq!(result.report.frontend_design_skills_removed.len(), 3);
    for path in &known[..3] {
        assert!(result.report.frontend_design_skills_removed.contains(path));
        assert!(!path.exists());
    }
    assert_eq!(fs::read_to_string(&edited).unwrap(), "User notes");
}

#[test]
fn remove_settled_imported_session_purges_local_history() {
    let f = Fixture::new();
    let mut store = f.open();
    let removed = "remove-import";
    let kept = "keep-import";
    let report = b"Imported report";
    let report_path = f.sources.data.as_ref().unwrap().join("removal-report.txt");
    write(&report_path, report);
    for id in [removed, kept] {
        let (attachment, _) = image(&f, id, true);
        f.session(
            id,
            &f.project,
            "codex",
            &[
                event(id, 1, "task.created", "review-task", "quality", json!({})),
                event(
                    id,
                    2,
                    "message.completed",
                    "lead",
                    "lead",
                    json!({"role":"user","text":id,"attachments":[attachment]}),
                ),
                event(
                    id,
                    3,
                    "task.result",
                    "review-task",
                    "quality",
                    json!({"summary":"Imported report","reportArtifact":{"path":report_path,
                        "digest":crate::tasks::digest(report),"sizeBytes":report.len()}}),
                ),
                event(
                    id,
                    4,
                    "task.result",
                    "review-task",
                    "quality",
                    json!({"summary":"Unavailable report","reportArtifactUnavailable":true}),
                ),
                event(
                    id,
                    5,
                    "task.state",
                    "review-task",
                    "quality",
                    json!({"state":"completed"}),
                ),
            ],
        );
    }
    let job = import_deck1(&mut store, &f.sources).unwrap();
    assert!(
        store
            .session_by_id(removed)
            .unwrap()
            .imported_history
            .is_some()
    );
    let receipt_id = "post-import-turn";
    let mut receipt = queued(&mut store, removed, receipt_id, Mode::ReadOnly);
    assert!(store.remove_session(removed).is_err());
    receipt.phase = Phase::Completed;
    receipt.dispatch_ms = Some(crate::now());
    store.save(&mut receipt).unwrap();

    let session_tables = [
        ("sessions", "id"),
        ("original_sessions", "id"),
        ("original_events", "session"),
        ("original_messages", "session"),
        ("original_recovery", "session"),
        ("original_task_views", "session"),
        ("original_task_versions", "session"),
        ("imported_reports", "session"),
        ("images", "session"),
    ];
    let has_rows = |store: &Store, table: &str, column: &str, id: &str| -> bool {
        store
            .conn
            .query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE {column}=?1)"),
                [id],
                |row| row.get(0),
            )
            .unwrap()
    };
    for (table, column) in session_tables {
        assert!(has_rows(&store, table, column, removed), "{table}");
    }
    let items_for = |store: &Store, id: &str| -> Vec<String> {
        store
            .migration_job(&job.id)
            .unwrap()
            .items
            .into_iter()
            .filter(|item| item.source_id.split('/').next() == Some(id))
            .map(|item| item.source_id)
            .collect()
    };
    assert_eq!(items_for(&store, removed).len(), 4);
    let kept_items = items_for(&store, kept);
    let source_file = f
        .sources
        .state
        .join("sessions")
        .join(removed)
        .join("events/000001.jsonl");
    let source_bytes = fs::read(&source_file).unwrap();
    store.remove_session(removed).unwrap();

    for (table, column) in session_tables {
        assert!(
            !has_rows(&store, table, column, removed),
            "{table}: {removed}"
        );
        assert!(has_rows(&store, table, column, kept), "{table}: {kept}");
    }
    assert!(!has_rows(&store, "receipts", "id", receipt_id));
    assert!(items_for(&store, removed).is_empty());
    assert_eq!(items_for(&store, kept), kept_items);
    assert_eq!(fs::read(source_file).unwrap(), source_bytes);
    assert_eq!(fs::read(report_path).unwrap(), report);
    drop(store);
    let reopened = f.open();
    assert!(reopened.session_by_id(removed).is_err());
    assert!(reopened.session_by_id(kept).is_ok());
}

#[test]
fn remove_settled_adopted_session_purges_navigation() {
    let f = Fixture::new();
    let mut store = f.open();
    let id = "remove-adopted";
    local_session(&mut store, id);
    let mut session = store.session_by_id(id).unwrap();
    let fingerprint = "a".repeat(64);
    session.original = Some(OriginalContext {
        fingerprint: fingerprint.clone(),
        task: "lead".into(),
        attempt: 1,
        thread: THREAD.into(),
        model: "fixture".into(),
    });
    store.save_session(&session).unwrap();
    let key = json!(["adopted", fingerprint, session.project.id, id]).to_string();
    let mut navigation = store.navigation().unwrap();
    navigation.sessions.insert(key.clone(), Default::default());
    navigation
        .session_order
        .insert(session.project.id.clone(), vec![key.clone()]);
    store.save_navigation(&navigation).unwrap();

    store.remove_session(id).unwrap();

    let navigation = store.navigation().unwrap();
    assert!(!navigation.sessions.contains_key(&key));
    assert!(navigation.session_order[&session.project.id].is_empty());
    assert!(store.session_by_id(id).is_err());
}

#[test]
fn dictation_import_retains_source_tree_and_only_carries_language() {
    let f = Fixture::new();
    let source = f.sources.state.join("dictation");
    directory(&source.join("models"));
    let model = source.join("models/ggml-large-v3-turbo-q5_0.bin");
    write(&model, b"obsolete weights");
    write(
        &source.join("settings.json"),
        br#"{"selected":"large-v3-turbo-q5_0","language":"auto"}"#,
    );
    let mut store = f.open();
    let plan = f.scan(&store);
    assert!(plan.summary.dictation_model);
    assert!(
        plan.deletions
            .iter()
            .all(|d| !d.path.starts_with(&source) && !source.starts_with(&d.path))
    );
    let work = f.admit(&mut store, &plan.revision);
    cleanup::execute(&mut store, work).unwrap();
    assert_eq!(cleanup::status(&store).unwrap().unwrap().stage, "completed");
    assert_eq!(fs::read(model).unwrap(), b"obsolete weights");
    assert!(source.join("settings.json").exists());
    let dest = f.sources.artifact_store.unwrap().join("dictation");
    assert!(!dest.join("models").exists());
    let settings: Value =
        serde_json::from_slice(&fs::read(dest.join("settings.json")).unwrap()).unwrap();
    assert_eq!(settings["language"], "auto");
    assert!(settings["selected"].is_null());
}

#[test]
fn dictation_optional_preferences_survive_verified_restart() {
    let obsolete = r#"{"language":"en","selected":"retired"}"#;
    for (incoming, current, language) in [
        ("{", None, None),
        (r#"{"language":"unsupported"}"#, None, None),
        (obsolete, None, Some("en")),
        (obsolete, Some("{"), None),
        (
            obsolete,
            Some(r#"{"language":"es","selected":"old"}"#),
            Some("es"),
        ),
    ] {
        let f = Fixture::new();
        let source = f.sources.state.join("dictation");
        directory(&source);
        let prefs = source.join("settings.json");
        write(&prefs, incoming);
        let dest = f.sources.artifact_store.as_ref().unwrap().join("dictation");
        let target = dest.join("settings.json");
        if let Some(current) = current {
            directory(&dest);
            write(&target, current);
        }
        let mut store = f.open();
        let plan = f.scan(&store);
        assert!(plan.deletions.iter().all(|d| !prefs.starts_with(&d.path)));
        let work = f.admit(&mut store, &plan.revision);
        cleanup::prepare_verified_for_restart(&mut store, work).unwrap();
        let detail: String = store
            .conn
            .query_row(
                "SELECT detail FROM migration_items WHERE kind='dictation'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let receipt: Value = serde_json::from_str(&detail).unwrap();
        if let Some(language) = language {
            assert_eq!(receipt["legacyLanguage"], language);
        } else {
            assert_eq!(receipt["disposition"], "skipped");
        }
        drop(store);
        let mut store = f.open();
        cleanup::execute(&mut store, cleanup::Work::Resume).unwrap();
        let status = cleanup::status(&store).unwrap().unwrap();
        assert_eq!(status.stage, "completed");
        assert_eq!(
            status.report.imported.contains_key("dictation"),
            language.is_some()
        );
        assert_eq!(fs::read_to_string(prefs).unwrap(), incoming);
        assert_eq!(
            crate::dictation::legacy::language(&dest).as_deref(),
            language
        );
        if let Some(current) = current {
            assert_eq!(fs::read_to_string(target).unwrap(), current);
        } else if language.is_none() {
            assert!(!target.exists());
        } else {
            let data: Value = serde_json::from_slice(&fs::read(target).unwrap()).unwrap();
            assert!(data["selected"].is_null());
        }
    }
}

#[test]
fn dictation_optional_import_rejects_linked_preferences_on_either_side() {
    use crate::dictation::legacy::import_deck1;
    for hardlink in [false, true] {
        for at_source in [false, true] {
            let f = Fixture::new();
            let source = f.sources.state.join("dictation");
            let dest = f.sources.artifact_store.unwrap().join("dictation");
            directory(&source);
            directory(&dest);
            let outside = f.destination.join("other");
            write(&outside, b"{");
            if !at_source {
                write(&source.join("settings.json"), br#"{"language":"en"}"#);
            }
            let link = if at_source { &source } else { &dest }.join("settings.json");
            if hardlink {
                fs::hard_link(&outside, link).unwrap();
            } else {
                std::os::unix::fs::symlink(&outside, link).unwrap();
            }
            assert!(import_deck1(&source, &dest).is_err());
            assert_eq!(fs::read(outside).unwrap(), b"{");
        }
    }
}

#[test]
fn dictation_historical_verification_rejects_invalid_settings() {
    let f = Fixture::new();
    let dest = f.sources.artifact_store.unwrap().join("dictation");
    directory(&dest);
    let receipt = json!({"selected":null,"language":"en","modelDigest":null});
    for content in ["{", r#"{"language":"en","selected":"retired"}"#] {
        write(&dest.join("settings.json"), content);
        assert!(crate::dictation::legacy::verify_migrated(&dest, &receipt).is_err());
    }
}

#[test]
fn dictation_historical_receipt_rechecks_destination_then_resumes_only_verified_sources() {
    for changed in [false, true] {
        let f = Fixture::new();
        let source = f.sources.state.join("dictation");
        directory(&source);
        let prefs = source.join("settings.json");
        write(&prefs, br#"{"language":"en","selected":null}"#);
        let mut store = f.open();
        let plan = f.scan(&store);
        let work = f.admit(&mut store, &plan.revision);
        cleanup::prepare_verified_for_restart(&mut store, work).unwrap();

        // Recreate a pre-cutover receipt and its already confirmed source entry.
        let old = json!({"selected":null,"language":"en","modelDigest":null});
        store
            .conn
            .execute(
                "UPDATE migration_items SET detail=?1 WHERE kind='dictation'",
                [old.to_string()],
            )
            .unwrap();
        let job: String = store
            .conn
            .query_row(
                "SELECT job FROM migration_items WHERE kind='dictation'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let deletion = preview::Deletion {
            root: f.sources.state.clone(),
            path: prefs.clone(),
            kind: preview::Kind::File,
            stamp: super::fs::Stamp::of(&fs::metadata(&prefs).unwrap()),
        };
        store
            .conn
            .execute(
                "INSERT INTO migration_reclamation(run,path,body,status)
            SELECT id,?1,?2,'verified' FROM migration_runs",
                params![prefs.to_str(), serde_json::to_string(&deletion).unwrap()],
            )
            .unwrap();
        f.verify(&mut store, &job).unwrap();
        let dest = f.sources.artifact_store.as_ref().unwrap().join("dictation");
        assert!(!dest.join("engine").exists());
        write(
            &dest.join("settings.json"),
            br#"{"language":"es","selected":null}"#,
        );
        assert!(f.verify(&mut store, &job).is_err());
        drop(store);
        if changed {
            write(&prefs, br#"{"language":"auto","selected":null}"#);
        }
        let mut store = f.open();
        cleanup::execute(&mut store, cleanup::Work::Resume).unwrap();
        assert_eq!(cleanup::status(&store).unwrap().unwrap().stage, "completed");
        assert_eq!(prefs.exists(), changed);
    }
}

#[test]
fn dictation_interruption_before_verification_preserves_sources() {
    for stage in ["importing", "patching"] {
        let f = Fixture::new();
        let source = f.sources.state.join("dictation");
        directory(&source);
        let prefs = source.join("settings.json");
        write(&prefs, br#"{"language":"en","selected":null}"#);
        let mut store = f.open();
        let plan = f.scan(&store);
        let _work = f.admit(&mut store, &plan.revision);
        store
            .conn
            .execute("UPDATE migration_runs SET stage=?1", [stage])
            .unwrap();
        drop(store);
        let mut store = f.open();
        cleanup::execute(&mut store, cleanup::Work::Resume).unwrap();
        assert_eq!(cleanup::status(&store).unwrap().unwrap().stage, "failed");
        assert!(prefs.exists());
        assert!(f.sources.config.unwrap().exists());
    }
}
