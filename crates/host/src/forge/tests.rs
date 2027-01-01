use super::*;
use crate::Store;
use std::{fs, os::unix::fs::PermissionsExt};
use tokio::time::{sleep, timeout};

fn fixture() -> (tempfile::TempDir, App, PathBuf) {
    fixture_with_store(false)
}

fn fixture_with_store(persistent: bool) -> (tempfile::TempDir, App, PathBuf) {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let base = temp.path().canonicalize().unwrap();
    let deck = base.join("deck");
    let root = base.join("project");
    let state = base.join("forge");
    for path in [&deck, &root, &state] {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(deck.join("launcher.json"), "admin-sentinel").unwrap();
    let binary = base.join("forge-test");
    fs::write(&binary, include_bytes!("../../tests/fake_forge.py")).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let project = root.to_str().unwrap();
    let mut store = if persistent {
        Store::open(&deck.join("db"), project).unwrap()
    } else {
        Store::open_memory(project).unwrap()
    };
    store.set_trust(project, true).unwrap();
    for name in ["A", "B"] {
        store
            .conn
            .execute(
                "INSERT INTO forge_profiles VALUES(?1,1,?1,'{}',0,NULL,?1)",
                [name],
            )
            .unwrap();
    }
    let app = App::new(
        store,
        "127.0.0.1:32123".into(),
        std::env::var_os("DECK2_FORGE_TEST_HOME")
            .map(|d| PathBuf::from(d).join("codex"))
            .unwrap_or_else(|| "/usr/bin/true".into()),
        None,
        "admin-sentinel".into(),
        "recover".into(),
    );
    let default = base.join("default");
    assert!(Launch::development(&deck, &deck, &state, &binary).is_some());
    assert!(Launch::development(&deck, &state, &state, &binary).is_none());
    assert!(Launch::development(&deck, &default, &deck, &binary).is_none());
    let launch = Launch::development(&deck, &default, &state, &binary).unwrap();
    app.install_development(launch);
    assert!(app.forge.development.get().is_some());
    (temp, app, state)
}

#[tokio::test]
async fn merge_environment_is_scoped_to_the_rpc_child() {
    // Isolate host environment changes from parallel tests.
    if std::env::var_os("DECK2_TEST_FORGE_ENV").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "forge::tests::merge_environment_is_scoped_to_the_rpc_child",
            ])
            .env_clear()
            .env("DECK2_TEST_FORGE_ENV", "1")
            .env("PATH", "/test/hooks:/usr/bin:/bin")
            .env("DECK_FORGE_USER_PATH", "/ignored")
            .env("SSH_AUTH_SOCK", "/test/agent")
            .env("GNUPGHOME", "/test/signing")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed")
        );
        return;
    }
    let (_temp, app, state, _) = settings_fixture();
    fs::write(state.join("mode"), "merge-env").unwrap();
    assert_eq!(run(&app, None).await.unwrap()["health"], "ok");
    github::lookup(app.forge.development.get().unwrap(), "team/demo")
        .await
        .unwrap();
}

#[tokio::test]
async fn nested_profiles_and_refusals_are_read_only() {
    let (_temp, app, state) = fixture();
    fs::write(state.join("mode"), "normal").unwrap();
    let sessions = || serde_json::to_value(app.store.lock().unwrap().sessions().unwrap()).unwrap();
    let before = sessions();
    let page = run(&app, None).await.unwrap();
    assert_eq!(page["health"], "ok");
    assert_eq!(sessions(), before);
    assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
    fs::write(state.join("launcher.json"), "admin-sentinel").unwrap();
    assert!(matches!(run(&app, None).await, Err(Error::Unavailable)));
}

#[tokio::test]
async fn invalid_frames_close_without_reply() {
    let (_temp, app, state) = fixture();
    for mode in [
        "premature",
        "hello",
        "leak",
        "budget",
        "window",
        "extra",
        "duplicate",
        "huge",
        "deep",
        "bad",
        "wrong",
        "repeat",
        "nonce",
        "legacy",
        "version",
        "late",
        "error",
        "crash",
        "hello-crash",
    ] {
        fs::write(state.join("mode"), mode).unwrap();
        let expected = match mode {
            "late" => Error::Timeout,
            "legacy" | "version" => Error::Incompatible,
            "error" => Error::Unavailable,
            "crash" | "hello-crash" => Error::Crashed,
            _ => Error::Invalid,
        };
        let response = status(ProjectState(app.clone()), Query(HashMap::new())).await;
        let bytes = axum::body::to_bytes(response.into_body(), 128)
            .await
            .unwrap();
        let data: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            data,
            json!({"status":expected,"outcome":"unknown"}),
            "{mode}"
        );
        assert!(!state.join("unexpected").exists());
    }
}

#[tokio::test]
async fn cancelling_status_reaps_process_group_and_bounds_admission() {
    let (_temp, app, state) = fixture();
    fs::write(state.join("mode"), "stall").unwrap();
    let other = app.clone();
    let task = tokio::spawn(async move { run(&other, None).await });
    let pids = timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(text) = fs::read_to_string(state.join("pids")) {
                let pids = text
                    .split_whitespace()
                    .map(|s| s.parse::<i32>().unwrap())
                    .collect::<Vec<_>>();
                if pids.len() == 2 {
                    break pids;
                }
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(run(&app, None).await, Err(Error::Busy)));
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let _permit = timeout(Duration::from_secs(3), app.forge.slot.lock())
        .await
        .unwrap();
    for pid in pids {
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

#[tokio::test]
async fn frame_boundaries_and_closed_objects() {
    async fn valid(s: &[u8]) -> bool {
        wire::read(&mut &s[..]).await.is_ok()
    }
    for (n, ok) in [(32, true), (33, false)] {
        let line = format!("{{\"x\":{}0{}}}\n", "[".repeat(n - 1), "]".repeat(n - 1));
        assert_eq!(valid(line.as_bytes()).await, ok);
    }
    for (n, ok) in [(256, true), (257, false)] {
        let line = format!(
            "{{{}}}\n",
            (0..n)
                .map(|i| format!("\"{i}\":1"))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert_eq!(valid(line.as_bytes()).await, ok);
    }
    let mut line = format!("{{}}{}\n", " ".repeat(1024 * 1024 - 2));
    assert!(valid(line.as_bytes()).await);
    line.insert(0, ' ');
    assert!(!valid(line.as_bytes()).await);
    for line in [
        b"{\"x\":\"\xff\"}\n".as_slice(),
        b"{}",
        b"{}{}\n",
        b"{\"n\":9223372036854775808}\n",
    ] {
        assert!(!valid(line).await);
    }
    assert!(!wire::status(&json!({"health":"ok"})));
}

#[tokio::test(start_paused = true)]
async fn nested_requests_do_not_restart_the_status_deadline() {
    let (_temp, app, _) = fixture();
    let (host, peer) = tokio::io::duplex(4096);
    let (input, mut output) = tokio::io::split(host);
    let mut input = BufReader::new(input);
    let (rx, mut tx) = tokio::io::split(peer);
    let mut rx = BufReader::new(rx);
    let deadline = Instant::now() + Duration::from_secs(3);
    let peer = async {
        let h = wire::read(&mut rx).await.unwrap();
        let result =
            json!({"protocol":2,"version":"1","nonce":h["args"]["nonce"],"features":["status"]});
        wire::send(
            &mut tx,
            json!({"v":2,"id":h["id"],"ok":true,"result":result}),
        )
        .await
        .unwrap();
        let s = wire::read(&mut rx).await.unwrap();
        sleep(Duration::from_secs(9)).await;
        let req =
            json!({"v":2,"id":"f1","op":"session.get","args":{"sessionId":"s"},"cap":s["cap"]});
        wire::send(&mut tx, req).await.unwrap();
        let reply = wire::read(&mut rx).await.unwrap();
        assert_eq!(reply["error"]["code"], "UNSUPPORTED");
        sleep(Duration::from_secs(2)).await;
    };
    let (result, ()) = tokio::join!(
        exchange(
            &app,
            Scope {
                project: "p1",
                host: secret(),
                revision: 1,
                work: false
            },
            "status",
            json!({"projectId":"p1"}),
            deadline,
            &mut input,
            &mut output
        ),
        peer
    );
    assert!(matches!(result, Err(Error::Timeout)));
    assert!(Instant::now() < deadline + Duration::from_secs(10));
}

#[tokio::test]
async fn incarnation_survives_reopen() {
    let (temp, app, state) = fixture();
    let db = temp.path().join("deck/state.db");
    fs::write(state.join("mode"), "identity").unwrap();
    let mut hosts = Vec::new();
    for _ in 0..2 {
        let mut store = Store::open(&db, &app.project).unwrap();
        store.set_trust(&app.project, true).unwrap();
        *app.store.lock().unwrap() = store;
        run(&app, None).await.unwrap();
        hosts.push(fs::read_to_string(state.join("host")).unwrap());
        *app.store.lock().unwrap() = Store::open_memory(&app.project).unwrap();
    }
    assert_eq!(hosts[0], hosts[1]);
}

fn checkout(app: &App, state: &Path) -> Value {
    let parent = Path::new(&app.project);
    let tree = state.join("worktrees/0123456789abcdef01234567/w");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("/usr/bin/git")
            .current_dir(parent)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args([
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "user.name=test",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-b", "main"]);
    git(&["commit", "--allow-empty", "-m", "base"]);
    git(&[
        "worktree",
        "add",
        "-b",
        "deck/task-w",
        tree.to_str().unwrap(),
    ]);
    json!({"projectId":projects::id(&app.project),"key":"session:w","workId":"w",
        "worktreePath":tree,"rootIdentity":tree.metadata().unwrap().ino().to_string(),
        "commonIdentity":parent.join(".git").metadata().unwrap().ino().to_string(),
        "branch":"deck/task-w","baseOid":git(&["rev-parse","HEAD"]),"title":"Task w",
        "profileId":"A","profileRevision":1})
}

#[tokio::test]
async fn read_scope_cannot_create_even_with_valid_arguments() {
    let (_temp, app, state) = fixture();
    let args = checkout(&app, &state);
    fs::write(state.join("request"), args.to_string()).unwrap();
    fs::write(state.join("mode"), "read-create").unwrap();
    let before = app.store.lock().unwrap().sessions().unwrap();
    run(&app, None).await.unwrap();
    assert_eq!(app.store.lock().unwrap().sessions().unwrap(), before);
}

fn authorized() -> (tempfile::TempDir, App, PathBuf, Value) {
    authorized_runner("claude", "test")
}

fn authorized_runner(runner: &str, model: &str) -> (tempfile::TempDir, App, PathBuf, Value) {
    let (temp, app, state) = fixture_with_store(true);
    let args = checkout(&app, &state);
    let store = app.store.lock().unwrap();
    store.provision_forge().unwrap();
    let parent = store.project_by_id(&projects::id(&app.project)).unwrap();
    let host = storage::Marker::current(&store.conn).unwrap().host;
    let members: serde_json::Map<_, _> = crate::session_contract::MEMBERS
        .iter()
        .map(|id| (id.to_string(), json!({"runnerId":runner,"modelId":model})))
        .collect();
    store
        .conn
        .execute(
            "UPDATE forge_profiles SET members=?1 WHERE id='A'",
            [Value::Object(members).to_string()],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO forge_authorizations VALUES(?1,?2,?3,1,1,'A',1,?4,?5,'config',1)",
            rusqlite::params![
                parent.id,
                parent.identity,
                host,
                format!("{}/.git", app.project),
                args["commonIdentity"].as_str()
            ],
        )
        .unwrap();
    drop(store);
    forge_profiles::fixture_inventory(
        &app,
        json!({"runners":[{"runnerId":runner,"available":true,"models":[{"modelId":model,"thinkingLevels":[]}]}]}),
    );
    (temp, app, state, args)
}

fn scope<'a>(app: &App, args: &'a Value) -> Scope<'a> {
    let host = storage::Marker::current(&app.store.lock().unwrap().conn)
        .unwrap()
        .host;
    Scope {
        project: args["projectId"].as_str().unwrap(),
        host,
        revision: 1,
        work: true,
    }
}

fn close_store(app: &App) {
    *app.store.lock().unwrap() = Store::open_memory(&app.project).unwrap();
}

#[tokio::test]
async fn lost_creation_reopens_without_profile_or_turn_and_removal_is_unknown() {
    let (temp, app, state, args) = authorized();
    fs::write(state.join("request"), args.to_string()).unwrap();
    fs::write(state.join("mode"), "lost").unwrap();
    let sessions = || app.store.lock().unwrap().sessions().unwrap();
    let before = sessions().len();
    assert!(matches!(
        invoke(&app, None, true).await,
        Err(Error::Crashed)
    ));
    assert_eq!(sessions().len(), before + 1);
    let session = sessions().pop().unwrap();
    assert_eq!(session.contract.as_ref().unwrap().approvals, "relay");
    assert_eq!(session.project.root, args["worktreePath"]);
    assert_eq!(session.contract.unwrap().members["lead"].model_id, "test");
    {
        let store = app.store.lock().unwrap();
        assert!(store.trusted_project(&session.project.root).unwrap());
        assert!(store.all().unwrap().is_empty());
        store
            .conn
            .execute_batch(
                "UPDATE forge_profiles SET active_name=NULL;
            INSERT INTO forge_profiles VALUES('A',2,'A','{}',1,2,NULL);",
            )
            .unwrap();
    }
    close_store(&app);
    *app.store.lock().unwrap() = Store::open(&temp.path().join("deck/db"), &app.project).unwrap();
    fs::write(state.join("mode"), "recover").unwrap();
    invoke(&app, None, true).await.unwrap();
    let receipt: Value = serde_json::from_slice(&fs::read(state.join("receipt")).unwrap()).unwrap();
    assert_eq!(
        receipt,
        json!({"sessionId":session.id,"executionProjectId":session.project.id,"contractRevision":1,"created":true})
    );
    assert_eq!(sessions().len(), before + 1);
    app.store
        .lock()
        .unwrap()
        .remove_session(&session.id)
        .unwrap();
    let s = scope(&app, &args);
    let query = json!({"operation":"session.create","key":args["key"]});
    assert_eq!(
        s.dispatch(&app, "operation.get", &query).await.unwrap(),
        json!({"operation":"session.create","state":"unknown"})
    );
    assert_eq!(
        s.dispatch(&app, "session.create", &args).await,
        Err("UNKNOWN_OUTCOME")
    );
    assert_eq!(sessions().len(), before);
}

#[tokio::test]
async fn competing_creations_and_effective_revision() {
    let (_temp, app, _state, args) = authorized();
    let s = scope(&app, &args);
    let create = || s.dispatch(&app, "session.create", &args);
    let count = || app.store.lock().unwrap().sessions().unwrap().len();
    let before = count();
    let (first, second) = tokio::join!(create(), create());
    let receipt = first.unwrap();
    assert_eq!(second.unwrap(), receipt);
    let mut changed = args.clone();
    changed["title"] = json!("Different");
    assert_eq!(
        s.dispatch(&app, "session.create", &changed).await,
        Err("CONFLICT")
    );
    assert_eq!(
        s.dispatch(&app, "session.send", &args).await,
        Err("CONFLICT")
    );
    assert_eq!(
        s.dispatch(
            &app,
            "operation.get",
            &json!({"operation":"session.send","key":args["key"]})
        )
        .await,
        Err("CONFLICT")
    );
    assert_eq!(count(), before + 1);
    let id = receipt["sessionId"].as_str().unwrap();
    {
        let mut store = app.store.lock().unwrap();
        let revision = |store: &Store| store.forge_contract_revision(id).unwrap();
        let mut last = revision(&store);
        for mode in ["yolo", "relay"] {
            store.set_approvals(id, mode).unwrap();
            assert!(revision(&store) > last);
            last = revision(&store);
        }
        let mut session = store.session_by_id(id).unwrap();
        let contract = session.contract.as_mut().unwrap();
        contract.members.get_mut("quality").unwrap().model_id = "other".into();
        store.save_session(&session).unwrap();
        assert!(revision(&store) > last);
        last = revision(&store);
        session.contract.as_mut().unwrap().generation += 1;
        store.save_session(&session).unwrap();
        assert!(revision(&store) > last);
        last = revision(&store);
        store.revoke_session_grants(id).unwrap();
        assert!(revision(&store) > last);
        last = revision(&store);
        store
            .conn
            .execute("UPDATE forge_authorizations SET revision=2", [])
            .unwrap();
        assert!(revision(&store) > last);
    }
    assert_eq!(create().await.unwrap(), receipt);
}

#[tokio::test]
async fn restore_rotates_and_fences_missing_operation() {
    let (temp, app, _, args) = authorized();
    let s = scope(&app, &args);
    let query = json!({"operation":"session.create","key":args["key"]});
    assert_eq!(
        s.dispatch(&app, "operation.get", &query).await.unwrap()["state"],
        "absent"
    );
    let copy = temp.path().join("backup");
    app.store
        .lock()
        .unwrap()
        .conn
        .backup("main", &copy, None)
        .unwrap();
    s.dispatch(&app, "session.create", &args).await.unwrap();
    close_store(&app);
    let db = temp.path().join("deck/db");
    fs::copy(copy, &db).unwrap();
    for _ in 0..2 {
        *app.store.lock().unwrap() = Store::open(&db, &app.project).unwrap();
        let new = scope(&app, &args);
        assert_ne!(new.host, s.host);
        assert_eq!(
            new.dispatch(&app, "operation.get", &query).await.unwrap()["state"],
            "unknown"
        );
        assert_eq!(
            new.dispatch(&app, "session.create", &args).await,
            Err("UNKNOWN_OUTCOME")
        );
        close_store(&app);
    }
}

#[tokio::test]
async fn reject_changed_binding_or_parent_authority() {
    let (_temp, app, _, args) = authorized();
    let s = scope(&app, &args);
    let before = app.store.lock().unwrap().sessions().unwrap();
    for (field, value) in [
        ("projectId", json!("p")),
        ("workId", json!("another")),
        ("worktreePath", json!(app.project)),
        ("branch", json!("main")),
        ("baseOid", json!("a".repeat(40))),
        ("rootIdentity", json!("1")),
        ("commonIdentity", json!("1")),
        ("profileId", json!("B")),
        ("profileRevision", json!(2)),
        ("rootIdentity", json!("01")),
        ("commonIdentity", json!("18446744073709551616")),
    ] {
        let mut changed = args.clone();
        changed[field] = value;
        assert!(
            s.dispatch(&app, "session.create", &changed).await.is_err(),
            "{field}"
        );
    }
    let create = || s.dispatch(&app, "session.create", &args);
    app.store
        .lock()
        .unwrap()
        .set_trust(&app.project, false)
        .unwrap();
    assert_eq!(create().await, Err("UNAUTHORIZED"));
    app.store
        .lock()
        .unwrap()
        .set_trust(&app.project, true)
        .unwrap();
    let enabled = |v| {
        app.store
            .lock()
            .unwrap()
            .conn
            .execute("UPDATE forge_authorizations SET enabled=?1", [v])
            .unwrap()
    };
    enabled(false);
    assert_eq!(create().await, Err("UNAUTHORIZED"));
    enabled(true);
    let path = Path::new(args["worktreePath"].as_str().unwrap());
    let moved = path.with_extension("old");
    fs::rename(path, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, path).unwrap();
    assert_eq!(create().await, Err("UNSAFE"));
    fs::remove_file(path).unwrap();
    fs::create_dir(path).unwrap();
    fs::copy(moved.join(".git"), path.join(".git")).unwrap();
    assert_eq!(create().await, Err("UNSAFE"));
    assert_eq!(app.store.lock().unwrap().sessions().unwrap(), before);
}

#[tokio::test]
async fn failed_commit_leaves_no_partial_session_or_false_absence() {
    let (temp, app, _, args) = authorized();
    let old = scope(&app, &args);
    let before = {
        let store = app.store.lock().unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER fail_marker BEFORE INSERT ON meta
            WHEN new.key='forge_incarnation' BEGIN SELECT RAISE(ABORT,'marker'); END;",
            )
            .unwrap();
        (store.sessions().unwrap(), store.projects().unwrap())
    };
    assert_eq!(
        old.dispatch(&app, "session.create", &args).await,
        Err("STORAGE")
    );
    let query = json!({"key":args["key"],"operation":"session.create"});
    assert_eq!(
        old.dispatch(&app, "operation.get", &query).await.unwrap()["state"],
        "unknown"
    );
    close_store(&app);
    *app.store.lock().unwrap() = Store::open(&temp.path().join("deck/db"), &app.project).unwrap();
    let new = scope(&app, &args);
    assert_ne!(old.host, new.host);
    assert_eq!(
        new.dispatch(&app, "session.create", &args).await,
        Err("UNKNOWN_OUTCOME")
    );
    let store = app.store.lock().unwrap();
    assert_eq!(
        (store.sessions().unwrap(), store.projects().unwrap()),
        before
    );
}

#[tokio::test]
async fn unavailable_storage_blocks_creation() {
    let (_temp, app, _, args) = authorized();
    let before = app.store.lock().unwrap().sessions().unwrap();
    app.storage_failed();
    assert_eq!(
        scope(&app, &args)
            .dispatch(&app, "session.create", &args)
            .await,
        Err("STORAGE")
    );
    assert_eq!(app.store.lock().unwrap().sessions().unwrap(), before);
}

type Workers = tokio::sync::mpsc::UnboundedReceiver<(String, tokio::sync::oneshot::Sender<()>)>;

fn workers(app: &App) -> Workers {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    app.forge.fake.set(tx).unwrap();
    rx
}

async fn finish(app: &App, rx: &mut Workers, id: &str) {
    timeout(Duration::from_secs(5), async {
        let (started, done) = rx.recv().await.unwrap();
        assert_eq!(started, id);
        done.send(()).unwrap();
        while app.active.lock().unwrap().contains_key(id) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        app.receipt(id).unwrap().phase,
        deck2_shared::Phase::Completed
    );
}

async fn bound() -> (tempfile::TempDir, App, Value, Value, Workers) {
    let (temp, app, _, args) = authorized();
    let send = create_bound(&app, &args, true).await;
    let rx = workers(&app);
    (temp, app, args, send, rx)
}

async fn create_bound(app: &App, args: &Value, fake: bool) -> Value {
    let created = scope(app, args)
        .dispatch(app, "session.create", args)
        .await
        .unwrap();
    let id = created["sessionId"].as_str().unwrap();
    let revision = {
        let mut store = app.store.lock().unwrap();
        if fake {
            let mut session = store.session_by_id(id).unwrap();
            for assignment in session.contract.as_mut().unwrap().members.values_mut() {
                assignment.runner_id = "forge-fake".into();
            }
            store.save_session(&session).unwrap();
        }
        store.forge_contract_revision(id).unwrap()
    };
    json!({"sessionId":id,"workId":args["workId"],"key":"turn:w:initial","kind":"initial","instructions":"fix it","expectedLastCommandId":null,"expectedContractRevision":revision})
}

#[tokio::test]
async fn send_refuses_auth_contention_and_storage_loss() {
    let (temp, app, args, send, _rx) = bound().await;
    let s = scope(&app, &args);
    *app.scope_root.lock().unwrap() = Some(temp.path().join("scope"));
    let login = app.scope_lock(true).unwrap();
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("BUSY"));
    drop(login);
    app.storage_failed();
    assert_eq!(
        s.dispatch(&app, "session.send", &send).await,
        Err("STORAGE")
    );
    assert!(app.store.lock().unwrap().all().unwrap().is_empty());
}

#[tokio::test]
async fn send_lost_reply() {
    let (temp, app, args, mut send, _rx) = bound().await;
    let s = scope(&app, &args);
    let first = s.dispatch(&app, "session.send", &send).await.unwrap();
    // deck-forge protocol-v2.jsonl vectors 3 and 6, substituting durable identities and time.
    let query = json!({"key":"turn:w:initial","operation":"session.send"});
    let accepted = s.dispatch(&app, "operation.get", &query).await.unwrap();
    assert_eq!(
        accepted,
        json!({"state":"accepted","operation":"session.send","sessionId":send["sessionId"],"commandId":first["commandId"],
        "result":{"commandId":first["commandId"],"sessionId":send["sessionId"],"phase":"running","acceptedAt":first["acceptedAt"],"duplicate":false}})
    );
    assert!(first["acceptedAt"].as_u64().unwrap() > 0);
    close_store(&app);
    *app.store.lock().unwrap() = Store::open(&temp.path().join("deck/db"), &app.project).unwrap();
    assert_eq!(
        s.dispatch(&app, "session.send", &send).await.unwrap(),
        first
    );
    assert_eq!(app.store.lock().unwrap().all().unwrap().len(), 1);
    let result = s.dispatch(&app, "operation.get", &query).await.unwrap();
    assert_eq!(result["result"], first);
    assert_eq!(result["commandId"], first["commandId"]);
    send["instructions"] = json!("changed");
    assert_eq!(
        s.dispatch(&app, "session.send", &send).await,
        Err("CONFLICT")
    );
    {
        let mut db = app.store.lock().unwrap();
        db.recover().unwrap();
        db.remove_session(send["sessionId"].as_str().unwrap())
            .unwrap();
    }
    assert_eq!(
        s.dispatch(&app, "operation.get", &query).await.unwrap(),
        json!({"operation":"session.send","state":"unknown"})
    );
}

#[tokio::test]
async fn send_fences() {
    let (_temp, app, args, mut send, _rx) = bound().await;
    let s = scope(&app, &args);
    let get = json!({"sessionId":send["sessionId"]});
    assert_eq!(
        s.dispatch(&app, "session.get", &get).await.unwrap()["canSubmit"],
        true
    );
    send["expectedLastCommandId"] = json!("stale");
    send["kind"] = json!("followup");
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("STALE"));
    send["expectedLastCommandId"] = Value::Null;
    send["kind"] = json!("initial");
    for mode in ["yolo", "relay"] {
        app.store
            .lock()
            .unwrap()
            .set_approvals(send["sessionId"].as_str().unwrap(), mode)
            .unwrap();
    }
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("STALE"));
}

fn user(send: &Value) -> deck2_shared::ScopedSubmit {
    deck2_shared::ScopedSubmit {
        api: deck2_shared::API,
        id: "user-message".into(),
        session: send["sessionId"].as_str().unwrap().into(),
        prompt: "user".into(),
        mode: deck2_shared::Mode::SessionV1,
        queue: true,
        fresh: false,
        attachments: vec![],
    }
}

#[tokio::test]
async fn send_restore() {
    let (temp, app, args, send, _rx) = bound().await;
    let copy = temp.path().join("backup");
    app.store
        .lock()
        .unwrap()
        .conn
        .backup("main", &copy, None)
        .unwrap();
    scope(&app, &args)
        .dispatch(&app, "session.send", &send)
        .await
        .unwrap();
    close_store(&app);
    let db = temp.path().join("deck/db");
    fs::copy(copy, &db).unwrap();
    *app.store.lock().unwrap() = Store::open(&db, &app.project).unwrap();
    let s = scope(&app, &args);
    for key in ["turn:w:initial", "different"] {
        assert_eq!(
            s.dispatch(
                &app,
                "operation.get",
                &json!({"key":key,"operation":"session.send"})
            )
            .await
            .unwrap()["state"],
            "unknown"
        );
    }
}

#[tokio::test]
async fn send_interruption_and_queue() {
    let (temp, app, args, send, mut rx) = bound().await;
    let s = scope(&app, &args);
    let turn = s.dispatch(&app, "session.send", &send).await.unwrap();
    let get = json!({"sessionId":send["sessionId"],"commandId":turn["commandId"]});
    let query = json!({"key":send["key"],"operation":"session.send"});
    let (started, _done) = timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(turn["commandId"], started);
    app.store.lock().unwrap().admit(&user(&send)).unwrap();
    close_store(&app);
    app.active.lock().unwrap().clear();
    *app.store.lock().unwrap() = Store::open(&temp.path().join("deck/db"), &app.project).unwrap();
    for stopped in [false, true] {
        if stopped {
            app.store.lock().unwrap().recover().unwrap();
        }
        let view = s.dispatch(&app, "session.get", &get).await.unwrap();
        assert_eq!(view["activeAttempt"]["stopped"], stopped);
        assert_eq!(view["pendingInput"], true);
        assert_eq!(view["command"]["outcome"], "unknown");
        assert_eq!(view["canSubmit"], false);
        assert_eq!(
            s.dispatch(&app, "operation.get", &query).await.unwrap()["state"],
            "interrupted"
        );
        let mut db = app.store.lock().unwrap();
        assert_eq!(
            db.claim_next().unwrap().map(|r| r.id),
            stopped.then(|| user(&send).id)
        );
        assert!(db.claim_next().unwrap().is_none());
    }
}

#[tokio::test]
async fn send_busy_and_decision() {
    let (_temp, app, args, mut send, _rx) = bound().await;
    let s = scope(&app, &args);
    let id = send["sessionId"].as_str().unwrap().to_owned();
    let id = id.as_str();
    let (tx, _rx) = tokio::sync::watch::channel(false);
    app.active
        .lock()
        .unwrap()
        .insert(format!("session-restart:{id}"), tx);
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("BUSY"));
    app.active.lock().unwrap().clear();
    app.store
        .lock()
        .unwrap()
        .conn
        .execute(
            "INSERT INTO session_decisions VALUES(?1,'d','{\"state\":\"pending\"}')",
            [id],
        )
        .unwrap();
    assert!(s.dispatch(&app, "session.send", &send).await.is_err());
    assert_eq!(
        s.dispatch(&app, "session.get", &json!({"sessionId":id}))
            .await
            .unwrap()["canSubmit"],
        false
    );
    // Resolving alone must advance the revision, not only opening.
    let opened = app.store.lock().unwrap().forge_contract_revision(id);
    send["expectedContractRevision"] = json!(opened.unwrap());
    app.store
        .lock()
        .unwrap()
        .conn
        .execute(
            "UPDATE session_decisions SET body='{}' WHERE session=?1",
            [id],
        )
        .unwrap();
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("STALE"));
}

#[tokio::test]
async fn send_browser_race() {
    for user_first in [true, false] {
        let (_temp, app, args, send, mut rx) = bound().await;
        let s = scope(&app, &args);
        let mut input = user(&send);
        input.queue = user_first;
        let body = json!({"api":input.api,"id":input.id,"session":input.session,"prompt":input.prompt,"mode":input.mode,"queue":input.queue});
        let browser =
            || crate::server::sidebar_call(&app, "/api/commands", body.clone(), true, true);
        let auto = || s.dispatch(&app, "session.send", &send);
        let next = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<_>| rx.try_recv();
        if user_first {
            // Git verification yields with no admission locks held.
            let (result, response) = tokio::join!(biased;auto(),browser());
            assert_eq!(response.status(), 200);
            assert_eq!(result, Err("STALE"));
        } else {
            // The browser is waiting when Forge takes the shared lock.
            // Run the RPC on another thread so both contenders can progress.
            let rpc = {
                let (app, args, send) = (app.clone(), args.clone(), send.clone());
                tokio::task::spawn_blocking(move || {
                    tokio::runtime::Handle::current().block_on(async {
                        scope(&app, &args)
                            .dispatch(&app, "session.send", &send)
                            .await
                    })
                })
            };
            timeout(Duration::from_secs(10), app.forge.admitting.notified())
                .await
                .unwrap();
            assert_eq!(browser().await.status(), 200);
            let receipt = rpc.await.unwrap().unwrap();
            let (id, done) = timeout(Duration::from_secs(10), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(receipt["commandId"], id);
            assert_eq!(
                s.dispatch(&app, "session.send", &send).await.unwrap(),
                receipt
            );
            assert_eq!(
                app.receipt(&input.id).unwrap().phase,
                deck2_shared::Phase::Queued
            );
            assert!(next(&mut rx).is_err());
            done.send(()).unwrap();
        }
        let (id, done) = timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(id, input.id);
        assert_eq!(browser().await.status(), 200);
        // Interactive work also owns this root through process drain.
        app.change(&id, |r| r.phase = deck2_shared::Phase::Completed)
            .unwrap();
        let view = s
            .dispatch(&app, "session.get", &json!({"sessionId":input.session}))
            .await
            .unwrap();
        assert_eq!(view["activeAttempt"]["stopped"], false);
        assert_eq!(view["canSubmit"], false);
        done.send(()).unwrap();
        tokio::task::yield_now().await;
        assert_eq!(
            app.receipt(&id).unwrap().phase,
            deck2_shared::Phase::Completed
        );
        assert!(next(&mut rx).is_err());
        assert_eq!(
            app.store.lock().unwrap().all().unwrap().len(),
            if user_first { 1 } else { 2 }
        );
    }
}

#[tokio::test]
async fn send_refuses_pending_steering() {
    let (_temp, app, args, mut send, mut rx) = bound().await;
    let s = scope(&app, &args);
    let turn = s.dispatch(&app, "session.send", &send).await.unwrap();
    let id = turn["commandId"].as_str().unwrap();
    finish(&app, &mut rx, id).await;
    let mut r = app.store.lock().unwrap().get(id).unwrap().unwrap();
    r.steering.push(serde_json::from_value(json!({"id":"steer001","text":"new","session":r.session,"threadId":"t","expectedTurnId":"a","state":"accepted","admittedMs":1})).unwrap());
    app.store.lock().unwrap().save(&mut r).unwrap();
    send["key"] = json!("next");
    send["kind"] = json!("followup");
    send["expectedLastCommandId"] = json!(id);
    assert!(s.dispatch(&app, "session.send", &send).await.is_err());
}

#[tokio::test]
async fn browser_starts_after_branch_change_and_without_forge() {
    for loaded in [true, false] {
        let (temp, app, args, send, _rx) = bound().await;
        let (app, mut rx) = if loaded {
            assert!(
                std::process::Command::new("/usr/bin/git")
                    .current_dir(args["worktreePath"].as_str().unwrap())
                    .env_clear()
                    .args(["branch", "-m", "different"])
                    .status()
                    .unwrap()
                    .success()
            );
            assert_eq!(
                scope(&app, &args)
                    .dispatch(&app, "session.send", &send)
                    .await,
                Err("UNSAFE")
            );
            (app, _rx)
        } else {
            close_store(&app);
            let app = App::new(
                Store::open(&temp.path().join("deck/db"), &app.project).unwrap(),
                "127.0.0.1:32123".into(),
                app.binary.clone(),
                None,
                "admin-sentinel".into(),
                "recover".into(),
            );
            let rx = workers(&app);
            (app, rx)
        };
        let input = user(&send);
        let body = json!({"api":input.api,"id":input.id,"session":input.session,"prompt":input.prompt,"mode":input.mode,"queue":false});
        assert_eq!(
            crate::server::sidebar_call(&app, "/api/commands", body, true, true)
                .await
                .status(),
            200
        );
        finish(&app, &mut rx, &input.id).await;
    }
}

#[tokio::test]
async fn send_operation_failure_rolls_back_and_followup_tracks_previous_turn() {
    let (_temp, app, args, mut send, mut rx) = bound().await;
    let s = scope(&app, &args);
    app.store.lock().unwrap().conn.execute_batch("CREATE TEMP TRIGGER fail_send BEFORE INSERT ON forge_operations BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
    assert_eq!(
        s.dispatch(&app, "session.send", &send).await,
        Err("STORAGE")
    );
    {
        let store = app.store.lock().unwrap();
        assert!(store.all().unwrap().is_empty());
        store.conn.execute_batch("DROP TRIGGER fail_send").unwrap();
        assert!(app.active.lock().unwrap().is_empty());
        assert!(app.auth_scope.lock().unwrap().is_none());
    }
    let first = s.dispatch(&app, "session.send", &send).await.unwrap();
    let id = first["commandId"].as_str().unwrap();
    finish(&app, &mut rx, id).await;
    send["key"] = json!("turn:w:fix:1");
    send["kind"] = json!("followup");
    send["expectedLastCommandId"] = json!(id);
    let second = s.dispatch(&app, "session.send", &send).await.unwrap();
    assert_ne!(first, second);
    let view = s
        .dispatch(
            &app,
            "session.get",
            &json!({"sessionId":send["sessionId"],"commandId":id}),
        )
        .await
        .unwrap();
    assert_eq!(view["command"]["phase"], "completed");
    assert_eq!(view["lastCommandId"], second["commandId"]);
    assert_eq!(view["activeAttempt"]["stopped"], false);
}

#[tokio::test]
async fn send_follows_new_commits_but_not_rewritten_history_or_revoked_authority() {
    let (_temp, app, args, mut send, mut rx) = bound().await;
    let s = scope(&app, &args);
    let first = s.dispatch(&app, "session.send", &send).await.unwrap();
    finish(&app, &mut rx, first["commandId"].as_str().unwrap()).await;
    send["key"] = json!("turn:w:fix:1");
    send["kind"] = json!("followup");
    send["expectedLastCommandId"] = first["commandId"].clone();
    let git = |list: &[&str]| {
        let output = std::process::Command::new("/usr/bin/git")
            .current_dir(args["worktreePath"].as_str().unwrap())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args([
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "user.name=test",
            ])
            .args(list)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    let base = args["baseOid"].as_str().unwrap();
    let unrelated = git(&["commit-tree", "HEAD^{tree}", "-m", "unrelated"]);
    git(&["update-ref", "HEAD", &unrelated]);
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("UNSAFE"));
    let next = git(&["commit-tree", "HEAD^{tree}", "-p", base, "-m", "next"]);
    git(&["update-ref", "HEAD", &next]);
    let authorize = |enabled: i64| {
        app.store
            .lock()
            .unwrap()
            .conn
            .execute("UPDATE forge_authorizations SET enabled=?1", [enabled])
            .unwrap();
    };
    authorize(0);
    assert_eq!(
        s.dispatch(&app, "session.send", &send).await,
        Err("UNAUTHORIZED")
    );
    assert_eq!(app.store.lock().unwrap().all().unwrap().len(), 1);
    authorize(1);
    // Restoring authority does not revive the old revision.
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("STALE"));
    let id = send["sessionId"].as_str().unwrap();
    let revision = app.store.lock().unwrap().forge_contract_revision(id);
    send["expectedContractRevision"] = json!(revision.unwrap());
    s.dispatch(&app, "session.send", &send).await.unwrap();
}

#[tokio::test]
async fn ordinary_workers() {
    let Some(home) = std::env::var_os("DECK2_FORGE_TEST_HOME").map(PathBuf::from) else {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let home = dir.path();
        crate::test_python::write_script(
            &home.join("codex"),
            include_str!("../../tests/fake_session_native.py"),
        );
        crate::test_python::write_script(
            &home.join("opencode"),
            include_str!("../../tests/fake_connected_opencode.py"),
        );
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "forge::tests::ordinary_workers", "--nocapture"])
            .env_clear()
            .env("XDG_DATA_HOME", home.join("data"))
            .env("HOME", home)
            .env("DECK2_FORGE_TEST_HOME", home)
            .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    for (runner, model, log, method) in [
        ("codex", "gpt-6.1-sol", "native-protocol", "turn/start"),
        (
            "opencode",
            "a/model/revision",
            "opencode-wire",
            "session/prompt",
        ),
    ] {
        let (_temp, app, _, args) = authorized_runner(runner, model);
        let mut send = create_bound(&app, &args, false).await;
        if runner == "codex" {
            send["instructions"] = json!("Native command");
        }
        let s = scope(&app, &args);
        app.store.lock().unwrap().conn.execute_batch("CREATE TEMP TRIGGER fail_send BEFORE INSERT ON forge_operations BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
        assert_eq!(
            s.dispatch(&app, "session.send", &send).await,
            Err("STORAGE")
        );
        assert!(app.active.lock().unwrap().is_empty());
        app.store
            .lock()
            .unwrap()
            .conn
            .execute_batch("DROP TRIGGER fail_send")
            .unwrap();
        let first = s.dispatch(&app, "session.send", &send).await.unwrap();
        assert_eq!(
            s.dispatch(&app, "session.send", &send).await.unwrap(),
            first
        );
        let id = first["commandId"].as_str().unwrap();
        if runner == "codex" {
            timeout(Duration::from_secs(15), async {
                loop {
                    let r = app.receipt(id).unwrap();
                    assert_ne!(r.phase, deck2_shared::Phase::Failed, "{}", r.detail);
                    if r.decisions
                        .iter()
                        .any(|d| d.state == deck2_shared::DecisionState::Pending)
                    {
                        break;
                    }
                    sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            let view = s
                .dispatch(
                    &app,
                    "session.get",
                    &json!({"sessionId":send["sessionId"],"commandId":id}),
                )
                .await
                .unwrap();
            assert_eq!(view["phase"], "waiting_approval");
            assert_eq!(view["command"]["phase"], "waiting_approval");
            assert_eq!(view["canSubmit"], false);
            app.active.lock().unwrap()[id].send(true).unwrap();
        }
        timeout(Duration::from_secs(15), async {
            while app.active.lock().unwrap().contains_key(id) {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let r = app.receipt(id).unwrap();
        if runner == "opencode" {
            assert_eq!(r.phase, deck2_shared::Phase::Completed, "{}", r.detail);
        }
        assert_eq!(
            s.dispatch(&app, "session.send", &send).await.unwrap(),
            first
        );
        assert_eq!(
            fs::read_to_string(home.join(log))
                .unwrap()
                .lines()
                .filter(|line| serde_json::from_str::<Value>(line).unwrap()["method"] == method)
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn pinned_approvals_and_existing_project_trust() {
    for trusted in [true, false] {
        let (_temp, app, _, args) = authorized();
        let root = args["worktreePath"].as_str().unwrap();
        {
            let mut store = app.store.lock().unwrap();
            store.register_project(root).unwrap();
            store.set_trust(root, trusted).unwrap();
            store.conn.execute_batch("INSERT INTO meta VALUES('forge-approvals:A:1','yolo');
                UPDATE forge_profiles SET active_name=NULL;
                INSERT INTO forge_profiles SELECT id,2,name,members,created_ms,NULL,name FROM forge_profiles WHERE id='A';").unwrap();
        }
        let send = create_bound(&app, &args, false).await;
        let store = app.store.lock().unwrap();
        assert!(store.trusted_project(root).unwrap());
        let session = store
            .session_by_id(send["sessionId"].as_str().unwrap())
            .unwrap();
        assert_eq!(session.contract.unwrap().approvals, "yolo");
    }
}

async fn configure(app: &App, body: Value) -> Result<Value> {
    settings::handle(app, serde_json::from_value(body).unwrap()).await
}

fn settings_fixture() -> (tempfile::TempDir, App, PathBuf, Value) {
    let (temp, app, state) = fixture_with_store(true);
    checkout(&app, &state);
    fs::write(state.join("mode"), "settings").unwrap();
    let gh = state.join("gh");
    fs::write(&gh, include_bytes!("../../tests/fake_settings_gh.py")).unwrap();
    fs::set_permissions(gh, fs::Permissions::from_mode(0o700)).unwrap();
    forge_profiles::fixture_inventory(
        &app,
        json!({"runners":[{"runnerId":"codex","available":true,"models":[{"modelId":"gpt-5","thinkingLevels":[]},{"modelId":"second","thinkingLevels":[]}]}]}),
    );
    let body = json!({"action":"enable","expectedRevision":0,"repository":"team/demo","label":"approved","target":"main","members":{"lead":{"runnerId":"codex","modelId":"gpt-5"},"quality":{"runnerId":"codex","modelId":"second"}},"approvals":"yolo","instructions":"Check the queue"});
    (temp, app, state, body)
}

#[tokio::test]
async fn settings_roundtrip_offline_and_stale() {
    let (_temp, app, state, mut body) = settings_fixture();
    let saved = configure(&app, body.clone()).await.unwrap();
    // Emulate the protocol 1 metadata and digest, including defaulted policy.
    {
        let mut old: Value =
            serde_json::from_slice(&fs::read(state.join("config")).unwrap()).unwrap();
        let c = &mut old["config"];
        c["allowedUserIds"] = json!(["U_old"]);
        c["reviewers"] = json!([]);
        c["expectedChecks"] = json!([]);
        c["allowNoChecks"] = json!(false);
        c["reviewTimeoutMinutes"] = json!(60);
        let store = app.store.lock().unwrap();
        store
            .conn
            .execute(
                "UPDATE forge_authorizations SET config_digest=?1",
                [crate::tasks::digest(c.to_string().as_bytes())],
            )
            .unwrap();
        store.conn.execute("UPDATE meta SET value=json_set(value,'$.people',json('[\"legacy\"]'),'$.ids',json('[\"U_old\"]')) WHERE key LIKE 'forge-settings:%'",[]).unwrap();
    }
    let read = configure(&app, Value::Null).await.unwrap();
    assert_eq!(read["enabled"], true);
    assert_eq!(read["members"], saved["members"]);
    let (session, _) = coordinator::prepare(&app, &[]).unwrap();
    assert_eq!(json!(session.contract.unwrap().members), saved["members"]);
    assert_eq!(read["members"]["quality"]["modelId"], "second");
    assert_eq!(read["members"]["architect"]["modelId"], "gpt-5");
    assert_eq!(saved["enabled"], true);
    assert_eq!(saved["approvals"], "yolo");
    assert_eq!(saved["instructions"], body["instructions"]);
    assert!(saved.get("people").is_none());
    assert!(matches!(
        configure(&app, body.clone()).await,
        Err(Error::Stale)
    ));
    body["expectedRevision"] = json!(2);
    body["approvals"] = json!("relay");
    let changed = configure(&app, body).await.unwrap();
    assert_eq!(changed["approvals"], "relay");
    {
        let store = app.store.lock().unwrap();
        let (id, revision): (String, i64) = store
            .conn
            .query_row(
                "SELECT profile,profile_revision FROM forge_authorizations",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(revision, 2);
        assert_eq!(
            store.forge_profile(&id, 1).unwrap().unwrap().approvals,
            "yolo"
        );
    }
    fs::remove_file(state.join("gh")).unwrap();
    let off = configure(&app, json!({"action":"disable","expectedRevision":4}))
        .await
        .unwrap();
    assert_eq!(off["enabled"], false);
    assert_eq!(off["revision"], 5);
}

#[tokio::test]
async fn settings_recover_after_interrupted_writes() {
    for (mode, enabled) in [
        ("config.set", false),
        ("before-enable", false),
        ("enabled.set", true),
    ] {
        let (_temp, app, state, body) = settings_fixture();
        fs::write(state.join("interrupt"), mode).unwrap();
        assert!(configure(&app, body).await.is_err());
        let saved = configure(&app, Value::Null).await.unwrap();
        assert_eq!(saved["enabled"], enabled);
        let store = app.store.lock().unwrap();
        let parent = store.project_by_id(&projects::id(&app.project)).unwrap();
        let host = storage::Marker::current(&store.conn).unwrap().host;
        assert_eq!(
            Scope::work_revision(&store, &parent, &host).is_ok(),
            enabled
        );
    }
}

#[tokio::test]
async fn settings_gh_failures_do_not_write() {
    let (_temp, app, state, mut body) = settings_fixture();
    let error = state.join("gh-error");
    fs::write(&error, "gh auth login").unwrap();
    assert!(matches!(
        configure(&app, body.clone()).await,
        Err(Error::SignIn)
    ));
    fs::write(&error, "connection failed").unwrap();
    assert!(matches!(
        configure(&app, body.clone()).await,
        Err(Error::GithubUnavailable)
    ));
    fs::write(&error, "not found").unwrap();
    assert!(matches!(
        configure(&app, body.clone()).await,
        Err(Error::Repository)
    ));
    fs::remove_file(error).unwrap();
    let choices = configure(&app, json!({"action":"lookup","repository":"team/demo"}))
        .await
        .unwrap();
    assert_eq!(choices["viewerLogin"], "signed-in");
    body["label"] = json!("missing");
    assert!(matches!(
        configure(&app, body.clone()).await,
        Err(Error::Label)
    ));
    fs::remove_file(state.join("gh")).unwrap();
    assert!(matches!(configure(&app, body).await, Err(Error::GhMissing)));
    assert!(!state.join("config").exists());
}

#[tokio::test]
async fn settings_refuse_untrusted_and_execution_projects() {
    let (_temp, app, _state, body) = settings_fixture();
    app.store
        .lock()
        .unwrap()
        .set_trust(&app.project, false)
        .unwrap();
    assert!(matches!(
        configure(&app, body.clone()).await,
        Err(Error::Restricted)
    ));
    let (_other, mut app, _, args) = authorized();
    create_bound(&app, &args, false).await;
    app.project = args["worktreePath"].as_str().unwrap().into();
    assert!(matches!(
        configure(&app, body).await,
        Err(Error::Restricted)
    ));
}

#[tokio::test]
async fn settings_reauthorization_fences_old_grants_preserves_session() {
    let (temp, app, state, args) = authorized();
    fs::write(state.join("mode"), "settings").unwrap();
    let send = create_bound(&app, &args, false).await;
    let id = send["sessionId"].as_str().unwrap();
    let previous = app.store.lock().unwrap().session_by_id(id).unwrap();
    close_store(&app);
    fs::remove_file(temp.path().join("deck/.db.forge")).unwrap();
    let db = temp.path().join("deck/db");
    *app.store.lock().unwrap() = Store::open(&db, &app.project).unwrap();
    let warning = configure(&app, Value::Null).await.unwrap();
    assert_eq!(warning["uncertain"], true);
    let mut new = args.clone();
    new["key"] = json!("new");
    assert_eq!(
        scope(&app, &args)
            .dispatch(&app, "session.create", &new)
            .await,
        Err("UNKNOWN_OUTCOME")
    );
    let action = json!({"action":"reauthorize","host":warning["host"]});
    configure(&app, action.clone()).await.unwrap();
    assert!(matches!(configure(&app, action).await, Err(Error::Stale)));
    close_store(&app);
    *app.store.lock().unwrap() = Store::open(&db, &app.project).unwrap();
    let store = app.store.lock().unwrap();
    let marker = storage::Marker::current(&store.conn).unwrap();
    assert!(!marker.uncertain);
    assert_ne!(marker.host, warning["host"]);
    let parent = store.project_by_id(&projects::id(&app.project)).unwrap();
    assert!(Scope::work_revision(&store, &parent, &marker.host).is_err());
    assert_eq!(json!(store.session_by_id(id).unwrap()), json!(previous));
}

#[tokio::test]
async fn settings_read_keeps_session_revisions_but_changes_advance_them() {
    let (_temp, app, state, args) = authorized();
    fs::write(state.join("mode"), "settings").unwrap();
    let send = create_bound(&app, &args, false).await;
    let id = send["sessionId"].as_str().unwrap();
    let revision = || {
        let store = app.store.lock().unwrap();
        store.forge_contract_revision(id).unwrap()
    };
    // The first read withdraws a grant this Forge never confirmed.
    let before = revision();
    configure(&app, Value::Null).await.unwrap();
    let settled = revision();
    assert!(settled > before);
    for _ in 0..2 {
        configure(&app, Value::Null).await.unwrap();
    }
    assert_eq!(revision(), settled);
}

#[tokio::test]
async fn settings_origin_and_forge_compare_failure() {
    let (_temp, app, state, body) = settings_fixture();
    assert!(
        std::process::Command::new("/usr/bin/git")
            .current_dir(&app.project)
            .args(["remote", "add", "origin", "git@github.com:team/demo.git"])
            .status()
            .unwrap()
            .success()
    );
    let data = configure(&app, Value::Null).await.unwrap();
    assert_eq!(data["repository"], "team/demo");
    let choices = configure(&app, json!({"action":"lookup","repository":"team/demo"}))
        .await
        .unwrap();
    assert_eq!(choices["target"], "main");
    assert_eq!(choices["labels"][0]["name"], "approved");
    fs::write(state.join("interrupt"), "stale").unwrap();
    assert!(matches!(configure(&app, body).await, Err(Error::Stale)));
    assert!(!state.join("config").exists());
}

#[tokio::test]
async fn settings_missing_binary_does_not_change_authorization() {
    let (_temp, app, _, _) = authorized();
    let binary = &app.forge.development.get().unwrap().binary;
    fs::remove_file(binary).unwrap();
    assert!(matches!(
        configure(&app, json!({"action":"disable","expectedRevision":1})).await,
        Err(Error::Unavailable)
    ));
    let store = app.store.lock().unwrap();
    let parent = store.project_by_id(&projects::id(&app.project)).unwrap();
    let marker = storage::Marker::current(&store.conn).unwrap();
    assert_eq!(Scope::work_revision(&store, &parent, &marker.host), Ok(1));
}
mod autonomy;
mod tools_test;

#[test]
fn origin_suggests_the_repository_for_every_remote_forge_accepts() {
    for url in [
        "https://github.com/owner/repo.git",
        "git@github.com:owner/repo.git",
        "ssh://git@github.com/owner/repo",
        // SSH aliases select one of several GitHub accounts in ~/.ssh/config.
        "git@github-personal:owner/repo.git",
        "ssh://git@github-personal/owner/repo.git",
    ] {
        assert_eq!(
            super::github::origin(url).as_deref(),
            Some("owner/repo"),
            "{url}"
        );
    }
    for url in [
        "git@gitlab.com:owner/repo.git",
        "https://gitlab.com/owner/repo.git",
        "https://github-personal/owner/repo.git",
        "git@-oProxyCommand:owner/repo.git",
        "git@github-personal:owner/group/repo.git",
        "/srv/git/owner/repo.git",
    ] {
        assert_eq!(super::github::origin(url), None, "{url}");
    }
}

#[test]
fn installed_forge_rejects_conflicts_before_creating_state() {
    let temp = tempfile::tempdir().unwrap();
    let deck = temp.path().join("deck");
    fs::create_dir(&deck).unwrap();
    let state = temp.path().join("forge");
    let binary = deck.join("binary");
    fs::write(&binary, "").unwrap();
    assert!(Launch::resolve(&deck, &deck, &state, &binary, true).is_err());
    assert!(!state.exists());
    let nested = deck.join("forge");
    assert!(Launch::resolve(&deck, &deck, &nested, Path::new("/usr/bin/true"), true).is_err());
    assert!(!nested.exists());
}

#[test]
fn protocol_two_shared_vectors() {
    let mut requests = std::collections::HashMap::new();
    for line in include_str!("../../tests/protocol-v2.jsonl").lines() {
        let msg: Value = serde_json::from_str(line).unwrap();
        let id = msg["id"].as_str().unwrap().to_string();
        if msg.get("op").is_some() {
            requests.insert(id, msg);
            continue;
        }
        let req = requests.remove(&id).unwrap();
        if msg["ok"] != true {
            continue;
        }
        wire::response(&msg, &id).unwrap();
        let result = &msg["result"];
        match req["op"].as_str().unwrap() {
            "hello" => wire::hello(result, req["args"]["nonce"].as_str().unwrap()).unwrap(),
            "run" => {
                assert!(wire::run(result));
                let mut invalid = result.clone();
                invalid["assignedToViewer"] = json!(-1);
                assert!(!wire::run(&invalid));
            }
            op @ ("config.get" | "host.rebind") => {
                assert!(settings::valid(op, result, &req["args"]))
            }
            "work.inspect" => assert!(wire::inspect(result, &req["args"]["workId"]), "{id}"),
            op @ ("work.list" | "work.context" | "issue.create" | "work.decide") => {
                assert!(tools::valid(op, result, &req["args"]), "{id}")
            }
            _ => {}
        }
    }
    assert!(requests.is_empty());
}
