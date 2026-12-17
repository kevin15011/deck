use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

const SAMPLE: DigestSpec = DigestSpec {
    bytes: 3,
    sha: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
};
const CATALOG: Catalog<'static> = Catalog {
    weights: &SAMPLE,
    engine: &SAMPLE,
    license: &SAMPLE,
};

fn fixture(path: &Path) -> Directory {
    let root = Directory::open_root(path).unwrap();
    let models = root.directory("models", true).unwrap();
    models.write(MODEL, b"abc").unwrap();
    let engine = root.directory("engine", true).unwrap();
    engine.write("LICENSE.whisper.cpp", b"abc").unwrap();
    engine.write("whisper-cli", b"abc").unwrap();
    fs::set_permissions(
        path.join("engine/whisper-cli"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    root
}

#[test]
fn confirmed_assets_only_and_stale_replay() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("dictation");
    let root = fixture(&path);
    let app = application(&temp);
    root.write("settings.json", br#"{"language":"es","selected":null}"#)
        .unwrap();
    root.write("whisper-cli", b"abc").unwrap();
    let models = root.existing_dir("models").unwrap();
    models.write("compatible-model.bin", b"bad").unwrap();
    let preview = CATALOG.inspect(&app, &path, &root, None).unwrap();
    assert_eq!(preview["bytes"], 6);
    let token = preview["token"].as_str();
    assert!(path.join("engine/whisper-cli").exists());
    assert_eq!(
        CATALOG.inspect(&app, &path, &root, token).unwrap()["bytes"],
        0
    );
    assert_eq!(CATALOG.inspect(&app, &path, &root, token), Err(CHANGED));
    assert!(!path.join("engine/whisper-cli").exists());
    assert!(!path.join("models").join(MODEL).exists());
    assert!(path.join("engine/LICENSE.whisper.cpp").exists());
    assert!(path.join("whisper-cli").exists());
    assert!(path.join("models/compatible-model.bin").exists());
    assert_eq!(language(&path).as_deref(), Some("es"));
}

#[test]
fn revalidates_before_unlinking_anything() {
    for change in ["content", "replacement", "root", "link", "alias", "license"] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("dictation");
        let root = fixture(&path);
        let app = application(&temp);
        let model = path.join("models").join(MODEL);
        let other = temp.path().join("other");
        let preview = CATALOG.inspect(&app, &path, &root, None).unwrap();
        match change {
            "content" => fs::write(&model, b"xyz").unwrap(),
            "replacement" => {
                fs::rename(&model, &other).unwrap();
                root.existing_dir("models")
                    .unwrap()
                    .write(MODEL, b"abc")
                    .unwrap();
            }
            "root" => {
                fs::rename(&path, &other).unwrap();
                fixture(&path);
            }
            "link" => fs::hard_link(&model, &other).unwrap(),
            "alias" => {
                fs::rename(&model, &other).unwrap();
                symlink(&other, &model).unwrap();
            }
            _ => fs::write(path.join("engine/LICENSE.whisper.cpp"), b"xyz").unwrap(),
        }
        assert_eq!(
            CATALOG.inspect(&app, &path, &root, preview["token"].as_str()),
            Err(CHANGED),
            "{change}"
        );
        assert!(model.exists());
        assert!(path.join("engine/whisper-cli").exists());
    }
}

#[test]
fn historical_compatible_files_are_read_in_place_and_verified() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("dictation");
    let root = Directory::open_root(&path).unwrap();
    root.write(
        "settings-compatible.json",
        json!({"selected":ID,"language":"en"})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    let models = root.directory("models", true).unwrap();
    models.write("compatible-model.bin", b"abc").unwrap();
    assert_eq!(
        historical_detail(&root, &SAMPLE).unwrap(),
        json!({"selected":ID,"language":"en","modelDigest":SAMPLE.sha})
    );
    assert_eq!(language(&path).as_deref(), Some("en"));
    assert_eq!(language_in(&root).as_deref(), Some("en"));
    assert!(!path.join("settings.json").exists());
    assert!(!path.join("models").join(MODEL).exists());
    fs::write(path.join("models/compatible-model.bin"), b"xyz").unwrap();
    assert!(historical_detail(&root, &SAMPLE).is_err());
}

fn application(temp: &tempfile::TempDir) -> App {
    let app = App::with_browser_cookie(
        crate::Store::open_memory("/fixture").unwrap(),
        "localhost:8787".into(),
        "/bin/true".into(),
        None,
        "admin".into(),
        "recovery".into(),
        "legacy-fixture".into(),
    );
    *app.artifact_store.lock().unwrap() = Some(temp.path().to_owned());
    app
}

#[tokio::test]
async fn missing_assets_do_not_initialize_dictation_storage() {
    let temp = tempfile::tempdir().unwrap();
    let app = application(&temp);
    let path = temp.path().join("dictation");
    assert_eq!(preview(State(app.clone())).await.status(), StatusCode::OK);
    assert!(!path.exists());
    Directory::open_root(&path).unwrap();
    assert_eq!(preview(State(app)).await.status(), StatusCode::OK);
    assert_eq!(fs::read_dir(path).unwrap().count(), 0);
}

#[tokio::test]
async fn preview_respects_service_serial() {
    let temp = tempfile::tempdir().unwrap();
    let app = application(&temp);
    fixture(&temp.path().join("dictation"));
    let service = crate::dictation::service(&app).await.unwrap();
    let _serial = service.serial.lock().await;
    assert_eq!(
        preview(State(app)).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn cleanup_route_accepts_only_preview_token_and_uses_managed_root() {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;
    let temp = tempfile::tempdir().unwrap();
    let app = application(&temp);
    let path = temp.path().join("dictation");
    let root = fixture(&path);
    let router = crate::server::router(app);
    let post = |action: &str, body: Value| {
        let mut request = Request::post(format!("/api/dictation/legacy/{action}"))
            .header("host", "localhost:8787")
            .header("origin", "http://localhost:8787")
            .header("cookie", "deck2_8787=legacy-fixture")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(axum::extract::ConnectInfo(
            "127.0.0.1:12345".parse::<std::net::SocketAddr>().unwrap(),
        ));
        router.clone().oneshot(request)
    };
    let lock = lease(&root).unwrap();
    assert_eq!(
        post("preview", Value::Null).await.unwrap().status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    drop(lock);
    let result = post("preview", Value::Null).await.unwrap();
    assert_eq!(result.status(), StatusCode::OK);
    let preview: Value =
        serde_json::from_slice(&to_bytes(result.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(preview["bytes"], 0);
    assert_eq!(
        post("cleanup", json!({"token":preview["token"],"path":"/tmp"}))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post("cleanup", json!({"token":preview["token"]}))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert!(path.join("engine/whisper-cli").exists());
    assert!(path.join("models").join(MODEL).exists());
}

#[tokio::test]
async fn shutdown_and_revocation_stop_confirmed_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let app = application(&temp);
    let path = temp.path().join("dictation");
    let root = fixture(&path);
    let preview = CATALOG.inspect(&app, &path, &root, None).unwrap();
    let confirm = || CATALOG.inspect(&app, &path, &root, preview["token"].as_str());
    app.shutdown_requested
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(confirm(), Err("daemon-stopping"));
    app.shutdown_requested
        .store(false, std::sync::atomic::Ordering::SeqCst);

    let state = temp.path().join("state");
    let devices = Directory::open_root(&state).unwrap();
    let identity = web_identity::Identity {
        local_state: Some(state),
        ..Default::default()
    };
    let token = web_identity::token();
    let host = "127.0.0.1:3333";
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("host", host.parse().unwrap());
    headers.insert(
        "cookie",
        format!("{}={token}", web_identity::PAIRED_COOKIE)
            .parse()
            .unwrap(),
    );
    let data = json!([{"id":"paired-device","name":"Browser","createdAt":"2026-01-01T00:00:00Z","hash":web_identity::local_digest(&token,host)}]);
    devices
        .write("local-devices.json", data.to_string().as_bytes())
        .unwrap();
    let access = identity.access(&headers, None).unwrap();
    let authority = web_identity::RequestAuthority::new(identity, headers, None, access);
    fs::write(temp.path().join("state/local-devices.json"), "[]").unwrap();
    web_identity::request_scope(Some(authority), async {
        let result = tokio::task::spawn_blocking(web_identity::inherit_blocking(move || {
            CATALOG.inspect(&app, &path, &root, preview["token"].as_str())
        }))
        .await
        .unwrap();
        assert_eq!(result, Err("device-required"));
        assert_eq!(response(result).status(), StatusCode::FORBIDDEN);
    })
    .await;
    assert!(temp.path().join("dictation/models").join(MODEL).exists());
    assert!(temp.path().join("dictation/engine/whisper-cli").exists());
}

#[test]
fn disconnected_preview_keeps_shutdown_waiting_for_worker() {
    tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let temp = tempfile::tempdir().unwrap();
            let app = application(&temp);
            fixture(&temp.path().join("dictation"));
            crate::dictation::service(&app).await.unwrap();
            let (release, wait) = std::sync::mpsc::channel::<()>();
            let blocker = tokio::task::spawn_blocking(move || {
                let _ = wait.recv();
            });
            let mut pending = Box::pin(preview(State(app.clone())));
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(pending.as_mut().poll(&mut context).is_pending());
            drop(pending);
            app.shutdown_requested
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let mut close = Box::pin(crate::dictation::close(&app));
            assert!(close.as_mut().poll(&mut context).is_pending());
            drop(release);
            blocker.await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), close)
                .await
                .unwrap();
        });
}
