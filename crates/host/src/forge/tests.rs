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
    assert!(app.forge.development.set(launch).is_ok());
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
            "p1",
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
