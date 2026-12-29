use super::*;
use crate::Store;
use std::{fs, os::unix::fs::PermissionsExt};
use tokio::time::{sleep, timeout};

fn fixture() -> (tempfile::TempDir, App, PathBuf) {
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
    let mut store = Store::open_memory(project).unwrap();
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
        "/missing".into(),
        None,
        "admin-sentinel".into(),
        "recover".into(),
    );
    let default = base.join("default");
    assert!(Launch::development(&deck, &deck, &state, &binary).is_none());
    assert!(Launch::development(&deck, &default, &deck, &binary).is_none());
    let launch = Launch::development(&deck, &default, &state, &binary).unwrap();
    app.install_development(launch);
    assert!(app.forge.development.get().is_some());
    (temp, app, state)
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
        "version",
        "late",
        "error",
        "crash",
    ] {
        fs::write(state.join("mode"), mode).unwrap();
        let expected = match mode {
            "late" => Error::Timeout,
            "version" => Error::Incompatible,
            "error" => Error::Unavailable,
            "crash" => Error::Crashed,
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
            json!({"protocol":1,"version":"1","nonce":h["args"]["nonce"],"features":["status"]});
        wire::send(
            &mut tx,
            json!({"v":1,"id":h["id"],"ok":true,"result":result}),
        )
        .await
        .unwrap();
        let s = wire::read(&mut rx).await.unwrap();
        sleep(Duration::from_secs(9)).await;
        let req =
            json!({"v":1,"id":"f1","op":"session.get","args":{"sessionId":"s"},"cap":s["cap"]});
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
    let (temp, app, state) = fixture();
    let args = checkout(&app, &state);
    let mut store = Store::open(&temp.path().join("deck/db"), &app.project).unwrap();
    store.set_trust(&app.project, true).unwrap();
    store.provision_forge().unwrap();
    let parent = store.project_by_id(&projects::id(&app.project)).unwrap();
    let host = storage::Marker::current(&store.conn).unwrap().host;
    let members: serde_json::Map<_, _> = crate::session_contract::MEMBERS
        .iter()
        .map(|id| {
            (
                id.to_string(),
                json!({"runnerId":"claude","modelId":"test"}),
            )
        })
        .collect();
    store
        .conn
        .execute(
            "INSERT INTO forge_profiles VALUES('A',1,'A',?1,0,NULL,'A')",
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
    *app.store.lock().unwrap() = store;
    forge_profiles::fixture_inventory(
        &app,
        json!({"runners":[{"runnerId":"claude","available":true,"models":[{"modelId":"test"}]}]}),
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
    assert_eq!(session.project.root, args["worktreePath"]);
    assert_eq!(session.contract.unwrap().members["lead"].model_id, "test");
    {
        let store = app.store.lock().unwrap();
        assert!(!store.trusted_project(&session.project.root).unwrap());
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
