use super::*;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

struct ReviewFixture {
    dir: tempfile::TempDir,
    app: App,
}

impl ReviewFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = App::new(
            Store::open_memory(dir.path().to_str().unwrap()).unwrap(),
            "127.0.0.1:1234".into(),
            "/missing".into(),
            None,
            "admin".into(),
            "recover".into(),
        );
        let fixture = Self { dir, app };
        fixture.session("review-session");
        fixture
    }

    fn session(&self, id: &str) {
        self.app
            .store
            .lock()
            .unwrap()
            .create_session(
                &serde_json::from_value(json!({"api": API, "id": id, "title": "Review fixture"}))
                    .unwrap(),
            )
            .unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        git_at(self.dir.path(), args)
    }

    fn write(&self, path: &str, data: impl AsRef<[u8]>) {
        std::fs::write(self.dir.path().join(path), data).unwrap();
    }

    fn init(&self) {
        self.git(&["init", "-q", "-b", "main"]);
    }

    async fn response(&self, session: &str, query: &str, authenticated: bool) -> Response {
        let mut request = axum::http::Request::builder()
            .uri(format!("/api/sessions/{session}/review/{query}"))
            .header("host", &self.app.host);
        if authenticated {
            request = request.header(
                "cookie",
                format!("{}={}", self.app.cookie_name, self.app.cookie),
            );
        }
        router(self.app.clone())
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn request(
        &self,
        session: &str,
        query: &str,
        authenticated: bool,
    ) -> (StatusCode, serde_json::Value) {
        let response = self.response(session, query, authenticated).await;
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    async fn get(&self, query: &str) -> serde_json::Value {
        let (status, body) = self.request("review-session", query, true).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        body
    }

    async fn problem(&self, query: &str, status: StatusCode, code: &str) {
        let actual = self.request("review-session", query, true).await;
        assert_eq!(actual.0, status, "{query}: {}", actual.1);
        assert_eq!(actual.1["code"], code);
    }
}

fn git_at(dir: &std::path::Path, args: &[&str]) -> String {
    let result = std::process::Command::new("/usr/bin/git")
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=Review",
            "-c",
            "user.email=review@example.test",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_string()
}

fn row<'a>(tree: &'a serde_json::Value, path: &str) -> &'a serde_json::Value {
    tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == path)
        .unwrap_or_else(|| panic!("missing {path}: {tree}"))
}

fn parameter<'a>(body: &'a serde_json::Value, key: &str) -> &'a str {
    body[key].as_str().unwrap()
}

#[tokio::test]
async fn review_routes_compare_final_worktree_and_version_selected_content() {
    let f = ReviewFixture::new();
    f.init();
    for (name, text) in [
        ("cancel", "same\n"),
        ("removed-index", "same\n"),
        ("edit", "old\n"),
        ("moved", "unique\n"),
        ("tracked-move", "different\n"),
        ("mode", "mode\n"),
    ] {
        f.write(name, text);
    }
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "base"]);
    let base = f.git(&["rev-parse", "HEAD"]);
    f.git(&["checkout", "-qb", "upstream"]);
    f.write("upstream-only", "upstream\n");
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "upstream"]);
    f.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    f.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    f.git(&["checkout", "-q", "main"]);
    f.write("local-only", "local\n");
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "local"]);
    f.write("cancel", "away\n");
    f.git(&["add", "cancel"]);
    f.write("cancel", "same\n");
    f.git(&["rm", "--cached", "removed-index"]);
    f.git(&["mv", "tracked-move", "staged-destination"]);
    std::fs::rename(f.dir.path().join("moved"), f.dir.path().join("destination")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        f.dir.path().join("mode"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    f.write("edit", "new\n");
    f.write(".empty", "");
    let index = std::fs::read(f.dir.path().join(".git/index")).unwrap();

    assert_eq!(
        f.request("review-session", "tree?view=changes", false)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let count = f.get("tree?view=changes&limit=0").await;
    assert_eq!(count["total"], 5, "{count}");
    assert_eq!(count["entries"], json!([]));
    let changes = f.get("tree?view=changes").await;
    assert_eq!(row(&changes, "destination")["oldPath"], "moved");
    assert_eq!(
        row(&changes, "staged-destination")["oldPath"],
        "tracked-move"
    );
    assert_eq!(row(&changes, ".empty")["detail"], "untracked");
    assert_eq!(row(&changes, "mode")["detail"], "mode");
    let diff = f.get("tree?view=diff").await;
    assert_eq!(diff["base"]["oid"], base);
    assert_eq!(diff["origin"]["source"], "symbolic");
    assert_eq!(diff["total"], 6, "{diff}");
    assert_eq!(row(&diff, "local-only")["status"], "A");
    let all = f.get("tree?view=all&q=REMOVED-INDEX").await;
    assert_eq!(all["matched"], 1);
    assert!(row(&all, "removed-index")["status"].is_null());

    let generation = parameter(&changes, "generation");
    let edit = parameter(row(&changes, "edit"), "id");
    let empty = parameter(row(&changes, ".empty"), "id");
    let file = format!("file?view=changes&generation={generation}&id={edit}");
    let first = f.get(&file).await;
    assert_eq!(first["before"]["text"], "old\n");
    assert_eq!(first["after"]["text"], "new\n");
    let known = format!("{file}&knownVersion={}", parameter(&first, "version"));
    assert_eq!(f.get(&known).await["kind"], "unchanged");
    f.write("edit", "two\n");
    let second = f.get(&known).await;
    assert_eq!(second["after"]["text"], "two\n");
    assert_ne!(second["version"], first["version"]);
    let stats = f
        .get(&format!(
            "stats?view=changes&generation={generation}&id={edit}&id={empty}"
        ))
        .await;
    assert_eq!(
        stats["items"][0]["stat"],
        json!({"kind":"lines","added":1,"deleted":1})
    );
    assert_eq!(
        stats["items"][1]["stat"],
        json!({"kind":"lines","added":0,"deleted":0})
    );
    let empty = f
        .get(&format!(
            "file?view=changes&generation={generation}&id={empty}"
        ))
        .await;
    assert_eq!(empty["before"]["kind"], "absent");
    assert_eq!(empty["after"]["text"], "");
    assert_eq!(
        std::fs::read(f.dir.path().join(".git/index")).unwrap(),
        index
    );
    f.session("other-session");
    assert_eq!(
        f.request("other-session", &file, true).await.1["code"],
        "review_stale"
    );
    f.write("edit", "old\n");
    f.problem(&file, StatusCode::CONFLICT, "review_stale").await;
}

#[tokio::test]
async fn review_all_pages_raw_paths_empty_directories_and_opaque_sides() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    let f = ReviewFixture::new();
    f.init();
    f.write("tracked", "before\n");
    f.write("gone", "gone\n");
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "base"]);
    f.write("tracked", "after\n");
    std::fs::remove_file(f.dir.path().join("gone")).unwrap();
    std::fs::create_dir_all(f.dir.path().join("one/empty")).unwrap();
    std::fs::create_dir(f.dir.path().join("one/ignored-empty")).unwrap();
    f.write("one/.gitignore", "ignored-empty/\nhidden\n");
    f.write("one/hidden", "ignored\n");
    f.write(".git/info/exclude", "local-only\n");
    f.write("local-only", "ignored\n");
    f.write(".gitignore", "tracked\n");
    f.write("Z-large", vec![b'x'; 1024 * 1024 + 1]);
    f.write("binary", b"abc\0def");
    f.write("encoding", b"\xff");
    let external = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(external.path(), "outside worktree").unwrap();
    symlink(external.path(), f.dir.path().join("link")).unwrap();
    f.write("raw-\n", "raw\n");
    #[cfg(target_os = "linux")]
    std::fs::write(
        f.dir
            .path()
            .join(std::ffi::OsStr::from_bytes(b"raw-\xff\n")),
        "raw\n",
    )
    .unwrap();
    let fifo = std::ffi::CString::new(f.dir.path().join("fifo").as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);

    let first = f.get("tree?view=all&limit=1").await;
    let generation = parameter(&first, "generation");
    let cursor = parameter(&first, "nextCursor");
    let second = f
        .get(&format!(
            "tree?view=all&limit=1&generation={generation}&cursor={cursor}"
        ))
        .await;
    assert_ne!(first["entries"][0]["id"], second["entries"][0]["id"]);
    f.problem(
        &format!("tree?view=all&generation={generation}&cursor={cursor}&q=one"),
        StatusCode::CONFLICT,
        "review_stale",
    )
    .await;
    f.problem(
        &format!("tree?view=all&generation={generation}&fresh=1"),
        StatusCode::BAD_REQUEST,
        "review_query",
    )
    .await;
    f.problem(
        "tree?view=all&limit=1001",
        StatusCode::BAD_REQUEST,
        "review_query",
    )
    .await;
    f.problem(
        "stats?view=all&generation=unknown",
        StatusCode::BAD_REQUEST,
        "review_query",
    )
    .await;
    f.problem(
        &format!("file?view=all&generation={generation}&id=unknown"),
        StatusCode::NOT_FOUND,
        "review_entry",
    )
    .await;
    assert_eq!(
        f.request("missing-session", "tree?view=all", true).await.1["code"],
        "session"
    );
    let filtered = f
        .get(&format!("tree?view=all&generation={generation}&q=z-LARGE"))
        .await;
    assert_eq!(filtered["matched"], 1);
    assert_eq!(filtered["total"], first["total"]);
    assert_eq!(filtered["entries"][0]["path"], "Z-large");

    let all = f
        .get(&format!("tree?view=all&generation={generation}"))
        .await;
    assert_eq!(row(&all, "one/empty")["kind"], "directory");
    assert_eq!(row(&all, "tracked")["status"], "M");
    assert!(all["entries"].as_array().unwrap().iter().all(|entry| {
        ![
            ".git",
            "gone",
            "local-only",
            "one/hidden",
            "one/ignored-empty",
        ]
        .contains(&entry["path"].as_str().unwrap())
    }));
    for (name, expected) in [
        ("binary", "binary"),
        ("encoding", "encoding"),
        ("Z-large", "tooLarge"),
        ("link", "symlink"),
        ("fifo", "special"),
        ("raw-\\u{a}", "text"),
        #[cfg(target_os = "linux")]
        ("raw-\\xff\\u{a}", "text"),
    ] {
        let entry = row(&all, name);
        let file = f
            .get(&format!(
                "file?view=all&generation={generation}&id={}",
                parameter(entry, "id")
            ))
            .await;
        assert!(file["before"].is_null(), "{name}: {file}");
        assert_eq!(file["after"]["kind"], expected, "{name}: {file}");
        if name == "link" {
            assert!(file["after"]["text"].is_null());
        }
    }
    let replacement = tempfile::tempdir().unwrap();
    let displaced = replacement.path().join("displaced");
    std::fs::rename(f.dir.path(), &displaced).unwrap();
    std::fs::create_dir(f.dir.path()).unwrap();
    f.problem(
        &format!("tree?view=all&generation={generation}"),
        StatusCode::CONFLICT,
        "project",
    )
    .await;
}

#[tokio::test]
async fn review_handles_unborn_non_git_conflicts_and_origin_fallback() {
    let f = ReviewFixture::new();
    f.write(".gitignore", "hidden\n");
    f.write("hidden", "ignored");
    f.write(".dot", "dot");
    let all = f.get("tree?view=all").await;
    assert!(all["base"].is_null());
    assert_eq!(all["total"], 2);
    assert!(row(&all, ".dot")["status"].is_null());
    for view in ["changes", "diff"] {
        f.problem(
            &format!("tree?view={view}"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "no_repository",
        )
        .await;
    }

    f.init();
    f.git(&["add", ".dot"]);
    let unborn = f.get("tree?view=changes&fresh=1").await;
    assert!(unborn["head"].is_null());
    assert_eq!(unborn["base"], json!({"kind":"empty","oid":null}));
    assert_eq!(row(&unborn, ".dot")["status"], "A");
    f.problem(
        "tree?view=diff",
        StatusCode::UNPROCESSABLE_ENTITY,
        "no_head",
    )
    .await;
    f.git(&["commit", "-qm", "base"]);
    f.problem(
        "tree?view=diff",
        StatusCode::UNPROCESSABLE_ENTITY,
        "no_origin_default",
    )
    .await;
    f.git(&["checkout", "-qb", "other"]);
    f.write(".dot", "theirs\n");
    f.git(&["commit", "-qam", "theirs"]);
    f.git(&["update-ref", "refs/remotes/origin/master", "HEAD"]);
    f.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/absent",
    ]);
    f.git(&["checkout", "-q", "main"]);
    f.write(".dot", "ours\n");
    f.git(&["commit", "-qam", "ours"]);
    f.git(&["checkout", "--detach", "-q", "HEAD"]);
    let conflict = std::process::Command::new("/usr/bin/git")
        .current_dir(f.dir.path())
        .args([
            "-c",
            "user.name=x",
            "-c",
            "user.email=x@y",
            "merge",
            "other",
        ])
        .output()
        .unwrap();
    assert!(!conflict.status.success());
    let diff = f.get("tree?view=diff").await;
    assert_eq!(diff["origin"]["source"], "fallback");
    assert_eq!(diff["origin"]["ref"], "refs/remotes/origin/master");
    let entry = row(&diff, ".dot");
    assert_eq!(entry["status"], "U");
    assert_eq!(entry["detail"], "conflict");
    let generation = parameter(&diff, "generation");
    let id = parameter(entry, "id");
    let document = f
        .get(&format!("file?view=diff&generation={generation}&id={id}"))
        .await;
    assert_eq!(document["before"]["text"], "dot");
    assert!(
        document["after"]["text"]
            .as_str()
            .unwrap()
            .contains("<<<<<<<")
    );
    let stats = f
        .get(&format!("stats?view=diff&generation={generation}&id={id}"))
        .await;
    assert_eq!(
        stats["items"][0]["stat"],
        json!({"kind":"unavailable","reason":"conflict"})
    );
    f.git(&["merge", "--abort"]);
    f.problem(
        &format!("file?view=diff&generation={generation}&id={id}"),
        StatusCode::CONFLICT,
        "review_stale",
    )
    .await;
}

#[tokio::test]
async fn review_linked_worktree_and_shallow_incomplete_ancestry() {
    let linked = ReviewFixture::new();
    let common = tempfile::tempdir().unwrap();
    let upstream = common.path();
    git_at(upstream, &["init", "-q", "-b", "main"]);
    std::fs::write(upstream.join("file"), "base\n").unwrap();
    git_at(upstream, &["add", "."]);
    git_at(upstream, &["commit", "-qm", "base"]);
    git_at(
        upstream,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    git_at(
        upstream,
        &[
            "worktree",
            "add",
            "--detach",
            linked.dir.path().to_str().unwrap(),
            "HEAD",
        ],
    );
    linked.write("file", "linked\n");
    let tree = linked.get("tree?view=diff").await;
    let generation = parameter(&tree, "generation");
    let id = parameter(row(&tree, "file"), "id");
    let file = linked
        .get(&format!("file?view=diff&generation={generation}&id={id}"))
        .await;
    assert_eq!(file["before"]["text"], "base\n");
    assert_eq!(file["after"]["text"], "linked\n");

    git_at(upstream, &["checkout", "-qb", "diverged"]);
    std::fs::write(upstream.join("file"), "other\n").unwrap();
    git_at(upstream, &["commit", "-qam", "other"]);
    git_at(upstream, &["checkout", "-q", "main"]);
    std::fs::write(upstream.join("file"), "main\n").unwrap();
    git_at(upstream, &["commit", "-qam", "main"]);
    let shallow = ReviewFixture::new();
    let remote = format!("file://{}", upstream.display());
    shallow.git(&["clone", "--depth=1", "--no-single-branch", &remote, "."]);
    shallow.git(&["checkout", "--detach", "-q", "origin/diverged"]);
    shallow
        .problem(
            "tree?view=diff",
            StatusCode::UNPROCESSABLE_ENTITY,
            "no_merge_base",
        )
        .await;
    assert_eq!(shallow.get("tree?view=changes").await["total"], 0);
}

#[tokio::test]
async fn review_admission_is_independent_and_retryable() {
    let f = ReviewFixture::new();
    let git_slot = f.app.git_review.gate.clone().try_acquire_owned().unwrap();
    let latest = f.get("tree?view=all").await;
    let gate = f.app.review_panel.occupy();
    let busy = f
        .response("review-session", "tree?view=all&fresh=1", true)
        .await;
    assert_eq!(busy.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(busy.headers()["retry-after"], "1");
    let body = busy.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["code"],
        "review_busy"
    );
    assert_eq!(
        f.get("tree?view=all").await["generation"],
        latest["generation"]
    );
    drop(gate);
    assert_ne!(
        f.get("tree?view=all&fresh=1").await["generation"],
        latest["generation"]
    );
    drop(git_slot);
    for query in [
        "tree?view=all&q=%ff",
        "tree?view=all&q=%xy",
        "tree?view=all&view=diff",
    ] {
        f.problem(query, StatusCode::BAD_REQUEST, "review_query")
            .await;
    }
}

#[tokio::test]
async fn review_rejects_ambiguous_ancestry_and_stales_after_baseline_moves() {
    let f = ReviewFixture::new();
    f.init();
    f.write("entry", "base\n");
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "base"]);
    let root = f.git(&["rev-parse", "HEAD"]);
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let left = f.git(&["commit-tree", &tree, "-p", &root, "-m", "left"]);
    let right = f.git(&["commit-tree", &tree, "-p", &root, "-m", "right"]);
    let local = f.git(&[
        "commit-tree",
        &tree,
        "-p",
        &left,
        "-p",
        &right,
        "-m",
        "left merge",
    ]);
    let remote = f.git(&[
        "commit-tree",
        &tree,
        "-p",
        &right,
        "-p",
        &left,
        "-m",
        "right merge",
    ]);
    f.git(&["update-ref", "refs/heads/main", &local]);
    f.git(&["update-ref", "refs/remotes/origin/main", &remote]);
    f.problem(
        "tree?view=diff",
        StatusCode::UNPROCESSABLE_ENTITY,
        "ambiguous_merge_base",
    )
    .await;

    f.git(&["update-ref", "refs/remotes/origin/main", &root]);
    f.write("entry", "edit\n");
    let diff = f.get("tree?view=diff&fresh=1").await;
    let generation = parameter(&diff, "generation");
    let id = parameter(row(&diff, "entry"), "id");
    f.git(&["update-ref", "refs/remotes/origin/main", &local]);
    f.problem(
        &format!("file?view=diff&generation={generation}&id={id}"),
        StatusCode::CONFLICT,
        "review_stale",
    )
    .await;
}

#[tokio::test]
async fn review_reconciles_recreated_rename_sources_and_index_stat_flags() {
    let f = ReviewFixture::new();
    f.init();
    f.write("source", "unique\n");
    f.write("duplicate-one", "duplicate\n");
    f.write("duplicate-two", "duplicate\n");
    f.write("flagged", "old\n");
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "base"]);
    f.git(&["mv", "source", "destination"]);
    f.write("source", "unique\n");
    f.git(&["update-index", "--assume-unchanged", "flagged"]);
    f.write("flagged", "new\n");
    std::fs::remove_file(f.dir.path().join("duplicate-one")).unwrap();
    std::fs::remove_file(f.dir.path().join("duplicate-two")).unwrap();
    f.write("untracked-duplicate", "duplicate\n");
    let changes = f.get("tree?view=changes").await;
    assert_eq!(changes["total"], 5);
    assert_eq!(row(&changes, "destination")["status"], "A");
    assert_eq!(row(&changes, "flagged")["status"], "M");
    assert_eq!(row(&changes, "duplicate-one")["status"], "D");
    assert_eq!(row(&changes, "duplicate-two")["status"], "D");
    assert_eq!(row(&changes, "untracked-duplicate")["status"], "U");
}

#[tokio::test]
async fn review_gitlinks_stay_opaque_and_type_changes_use_typed_sides() {
    use std::os::unix::fs::symlink;
    let f = ReviewFixture::new();
    f.init();
    f.write("type-change", "original\n");
    f.git(&["add", "type-change"]);
    let nested = f.dir.path().join("module");
    std::fs::create_dir(&nested).unwrap();
    git_at(&nested, &["init", "-q", "-b", "main"]);
    std::fs::write(nested.join("nested-file"), "nested\n").unwrap();
    git_at(&nested, &["add", "."]);
    git_at(&nested, &["commit", "-qm", "nested"]);
    let first = git_at(&nested, &["rev-parse", "HEAD"]);
    f.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{first},module"),
    ]);
    f.git(&["commit", "-qm", "base"]);
    std::fs::remove_file(f.dir.path().join("type-change")).unwrap();
    symlink("module/nested-file", f.dir.path().join("type-change")).unwrap();

    let tree = f.get("tree?view=all").await;
    assert_eq!(row(&tree, "module")["kind"], "gitlink");
    assert_eq!(tree["total"], 2);
    let generation = parameter(&tree, "generation");
    let id = parameter(row(&tree, "module"), "id");
    assert_eq!(
        f.get(&format!("file?view=all&generation={generation}&id={id}"))
            .await["after"]["kind"],
        "gitlink"
    );

    let tree = f.get("tree?view=changes").await;
    let entry = row(&tree, "type-change");
    assert_eq!(entry["status"], "M");
    assert_eq!(entry["detail"], "type");
    let generation = parameter(&tree, "generation");
    let id = parameter(entry, "id");
    let doc = f
        .get(&format!(
            "file?view=changes&generation={generation}&id={id}"
        ))
        .await;
    assert_eq!(doc["before"]["text"], "original\n");
    assert_eq!(doc["after"]["kind"], "symlink");
}

#[tokio::test]
async fn review_large_catalog_keeps_header_exact_and_searches_beyond_first_page() {
    let f = ReviewFixture::new();
    f.init();
    let source = f.dir.path().join("src");
    std::fs::create_dir(&source).unwrap();
    for i in 0..10_000 {
        std::fs::write(source.join(format!("file-{i:04}.txt")), "initial text\n").unwrap();
    }
    f.git(&["add", "."]);
    f.git(&["commit", "-qm", "catalog"]);
    for i in 9_900..10_000 {
        std::fs::write(source.join(format!("file-{i:04}.txt")), "changed text\n").unwrap();
    }

    let started = std::time::Instant::now();
    let count = f.get("tree?view=changes&limit=0").await;
    let changes_elapsed = started.elapsed();
    assert_eq!(count["total"], 100);
    assert_eq!(count["entries"], json!([]));

    let started = std::time::Instant::now();
    let all = f.get("tree?view=all&limit=1").await;
    let all_elapsed = started.elapsed();
    assert_eq!(all["total"], 10_001);
    assert_eq!(all["entries"][0]["path"], "src");

    let started = std::time::Instant::now();
    let filtered = f
        .get(&format!(
            "tree?view=all&limit=1&q=FILE-9999&generation={}",
            parameter(&all, "generation")
        ))
        .await;
    let filtered_elapsed = started.elapsed();
    assert_eq!(filtered["matched"], 1);
    assert_eq!(row(&filtered, "src/file-9999.txt")["status"], "M");
    eprintln!(
        "Review 10000 paths and 100 edits: Changes header {changes_elapsed:?}, All {all_elapsed:?}, cached search {filtered_elapsed:?}"
    );
}

impl ReviewFixture {
    fn set_review_trust(&self, trusted: bool) {
        let mut store = self.app.store.lock().unwrap();
        let project = store.session_project("review-session").unwrap();
        store.set_trust(&project.root, trusted).unwrap();
    }

    async fn save_review(&self, path: &str, content: &str, digest: &str) -> (StatusCode, Value) {
        let request = axum::http::Request::post("/api/sessions/review-session/review/save")
            .header("host", &self.app.host)
            .header("origin", format!("http://{}", self.app.host))
            .header(
                "cookie",
                format!("{}={}", self.app.cookie_name, self.app.cookie),
            )
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "path": path, "content": content, "baseDigest": digest
                })
                .to_string(),
            ))
            .unwrap();
        let response = router(self.app.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload = serde_json::from_slice(&body)
            .unwrap_or_else(|_| panic!("{path}: {status} {}", String::from_utf8_lossy(&body)));
        (status, payload)
    }
}

fn review_digest(bytes: impl AsRef<[u8]>) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

#[tokio::test]
async fn review_save_rejects_escapes_links_special_files_and_invalid_content() {
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };
    let f = ReviewFixture::new();
    f.set_review_trust(true);
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    std::fs::write(&victim, "original").unwrap();
    symlink(&victim, f.dir.path().join("file-link")).unwrap();
    symlink(outside.path(), f.dir.path().join("dir-link")).unwrap();
    let fifo = f.dir.path().join("fifo");
    let fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    f.write("regular", "original");
    f.write("binary", b"x\0y");
    f.write("large", vec![b'x'; 1024 * 1024 + 1]);
    let digest = review_digest("original");
    for (path, content, status, code) in [
        (
            victim.to_str().unwrap(),
            "replacement",
            StatusCode::BAD_REQUEST,
            "review_path",
        ),
        (
            "dir/../regular",
            "replacement",
            StatusCode::BAD_REQUEST,
            "review_path",
        ),
        (
            "../victim",
            "replacement",
            StatusCode::BAD_REQUEST,
            "review_path",
        ),
        (
            ".GIT/config",
            "replacement",
            StatusCode::BAD_REQUEST,
            "review_path",
        ),
        (
            "file-link",
            "replacement",
            StatusCode::UNPROCESSABLE_ENTITY,
            "review_target",
        ),
        (
            "dir-link/victim",
            "replacement",
            StatusCode::UNPROCESSABLE_ENTITY,
            "review_target",
        ),
        (
            "fifo",
            "replacement",
            StatusCode::UNPROCESSABLE_ENTITY,
            "review_target",
        ),
        (
            "missing",
            "replacement",
            StatusCode::UNPROCESSABLE_ENTITY,
            "review_target",
        ),
        (
            "binary",
            "replacement",
            StatusCode::UNPROCESSABLE_ENTITY,
            "review_text",
        ),
        (
            "regular",
            "x\0y",
            StatusCode::UNPROCESSABLE_ENTITY,
            "review_text",
        ),
        (
            "large",
            "replacement",
            StatusCode::PAYLOAD_TOO_LARGE,
            "review_size",
        ),
    ] {
        let result = f.save_review(path, content, &digest).await;
        assert_eq!(result.0, status, "{path} {}", result.1);
        assert_eq!(result.1["code"], code, "{path}");
    }
    let large_edit = "x".repeat(1024 * 1024 + 1);
    let result = f.save_review("regular", &large_edit, &digest).await;
    assert_eq!(result.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(result.1["code"], "review_size");
    assert_eq!(std::fs::read_to_string(victim).unwrap(), "original");
    assert_eq!(
        std::fs::read_to_string(f.dir.path().join("regular")).unwrap(),
        "original"
    );
    assert!(!f.dir.path().join("missing").exists());
}

#[tokio::test]
async fn review_save_refuses_ineligible_targets_in_writable_directories() {
    use std::os::unix::fs::PermissionsExt;

    let f = ReviewFixture::new();
    f.init();
    f.set_review_trust(true);
    f.write("read-only", "original");
    f.write("linked", "original");
    let root = f.dir.path();
    std::fs::set_permissions(
        root.join("read-only"),
        std::fs::Permissions::from_mode(0o444),
    )
    .unwrap();
    std::fs::hard_link(root.join("linked"), root.join("alias")).unwrap();

    let tree = f.get("tree?view=all").await;
    for path in ["read-only", "linked"] {
        let save = f
            .save_review(path, "replacement", &review_digest("original"))
            .await;
        assert_eq!(
            save.0,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{path}: {}",
            save.1
        );
        assert_eq!(
            std::fs::read_to_string(root.join(path)).unwrap(),
            "original"
        );
        let document = f
            .get(&format!(
                "file?view=all&generation={}&id={}",
                parameter(&tree, "generation"),
                parameter(row(&tree, path), "id")
            ))
            .await;
        assert_eq!(document["kind"], "document");
        assert!(document["edit"]["path"].is_null());
    }
}

// The route runs on a blocking worker. Only consume faults for this fixture.
type ReviewFault = (&'static str, &'static str);
type ReviewSchedule = (std::path::PathBuf, std::collections::VecDeque<ReviewFault>);
static REVIEW_WRITERS: std::sync::Mutex<std::collections::BTreeMap<(u64, u64), ReviewSchedule>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

impl crate::review_panel::Runtime {
    pub(crate) fn review_fault(
        dir: &std::fs::File,
        phase: &str,
        temp: &std::ffi::CStr,
    ) -> std::io::Result<()> {
        use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
        let mut writers = REVIEW_WRITERS.lock().unwrap();
        let meta = dir.metadata()?;
        let Some((root, queue)) = writers.get_mut(&(meta.dev(), meta.ino())) else {
            return Ok(());
        };
        let Some(&(when, action)) = queue.front() else {
            return Ok(());
        };
        if phase != when {
            return Ok(());
        }
        queue.pop_front();
        let target = root.join("draft");
        match action {
            "fail" => Err(std::io::ErrorKind::PermissionDenied.into()),
            "unreadable" => {
                std::fs::rename(root.join("binary"), target)?;
                Err(std::io::ErrorKind::PermissionDenied.into())
            }
            "sibling" => std::fs::rename(
                root.join("later"),
                root.join(std::ffi::OsStr::from_bytes(temp.to_bytes())),
            ),
            source => std::fs::rename(root.join(source), target),
        }
    }
}

#[tokio::test]
async fn review_save_preserves_replacement_after_final_check() {
    let race = ("exchange", "external");
    check_publication(&[race], "other writer", None).await;
    check_publication(
        &[race, ("exchange", "later")],
        "other writer",
        Some("later writer"),
    )
    .await;
}

#[tokio::test]
async fn review_save_rechecks_before_rollback() {
    check_publication(
        &[("exchange", "external"), ("verified", "later")],
        "later writer",
        Some("other writer"),
    )
    .await;
}

#[tokio::test]
async fn review_save_reports_failed_rollback() {
    check_publication(
        &[("exchange", "external"), ("exchange", "fail")],
        "mine",
        Some("other writer"),
    )
    .await;
}

#[tokio::test]
async fn review_save_reports_recovery_even_for_unreadable_target() {
    check_publication(
        &[("exchange", "external"), ("exchange", "unreadable")],
        "binary\0",
        Some("other writer"),
    )
    .await;
}

#[tokio::test]
async fn review_save_cleans_only_obsolete_base_after_replacement() {
    check_publication(&[("published", "later")], "later writer", None).await;
    check_publication(&[("verified", "sibling")], "mine", Some("later writer")).await;
}

#[tokio::test]
async fn review_save_succeeds_despite_cleanup_failure() {
    check_publication(&[("cleanup", "fail")], "mine", Some("base")).await;
}

async fn check_publication(events: &[ReviewFault], target: &str, sibling: Option<&str>) {
    use std::os::unix::fs::MetadataExt;
    let f = ReviewFixture::new();
    f.set_review_trust(true);
    let root = f.dir.path().join("nested");
    std::fs::create_dir(&root).unwrap();
    f.write("nested/draft", "base");
    f.write("nested/external", "other writer");
    f.write("nested/later", "later writer");
    f.write("nested/binary", "binary\0");
    let external = std::fs::metadata(root.join("external")).unwrap();
    let later = std::fs::metadata(root.join("later")).unwrap();
    let meta = root.metadata().unwrap();
    let key = (meta.dev(), meta.ino());
    REVIEW_WRITERS
        .lock()
        .unwrap()
        .insert(key, (root.clone(), events.iter().copied().collect()));

    let (status, body) = f
        .save_review("nested/draft", "mine", &review_digest("base"))
        .await;
    assert!(
        REVIEW_WRITERS
            .lock()
            .unwrap()
            .remove(&key)
            .unwrap()
            .1
            .is_empty()
    );
    let draft = root.join("draft");
    assert_eq!(
        std::fs::read_to_string(&draft).unwrap(),
        target,
        "{events:?}"
    );
    let retained: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".deck-review-")
        })
        .collect();
    assert_eq!(retained.len(), usize::from(sibling.is_some()), "{events:?}");
    if let Some(text) = sibling {
        assert_eq!(std::fs::read_to_string(&retained[0]).unwrap(), text);
    }
    for (source, text, meta) in [
        ("external", "other writer", external),
        ("later", "later writer", later),
    ] {
        if target == text || sibling == Some(text) {
            assert!(!root.join(source).exists());
            let path = if target == text { &draft } else { &retained[0] };
            assert_eq!(std::fs::metadata(path).unwrap().ino(), meta.ino());
        }
    }
    if sibling == Some("base") {
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["digest"], review_digest("mine"));
        return;
    }
    assert_eq!(status, StatusCode::CONFLICT);
    if target.contains('\0') {
        assert!(body["currentDigest"].is_null());
    } else {
        assert_eq!(body["currentDigest"], review_digest(target));
    }
    if sibling.is_some() {
        assert_eq!(body["code"], "review_recovery");
        let relative = retained[0]
            .strip_prefix(f.dir.path())
            .unwrap()
            .to_str()
            .unwrap();
        assert!(body["message"].as_str().unwrap().contains(relative));
    } else {
        assert_eq!(body["code"], "review_conflict");
    }
}

#[tokio::test]
async fn review_save_requires_trust_detects_conflicts_and_publishes_atomically() {
    use std::{
        io::Read,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    let f = ReviewFixture::new();
    let second_session = "second-review-session";
    f.session(second_session);
    f.init();
    let path = f.dir.path().join("draft");
    f.write("draft", "original\r\n");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o751)).unwrap();
    f.set_review_trust(false);
    let tree = f.get("tree?view=all").await;
    let generation = parameter(&tree, "generation");
    let id = parameter(row(&tree, "draft"), "id");
    let query = format!("file?view=all&generation={generation}&id={id}");
    let untrusted = f.get(&query).await;
    assert_eq!(untrusted["edit"]["reason"], "untrusted");
    let digest = review_digest("original\r\n");

    let denied = f.save_review("draft", "replacement", &digest).await;
    assert_eq!(denied.0, StatusCode::FORBIDDEN);
    assert_eq!(denied.1["code"], "review_untrusted");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\r\n");

    f.set_review_trust(true);
    let known = format!("{query}&knownVersion={}", parameter(&untrusted, "version"));
    let loaded = f.get(&known).await;
    assert_eq!(loaded["kind"], "unchanged");
    assert_eq!(loaded["edit"], json!({"path":"draft","baseDigest":digest}));
    let changes = f.get("tree?view=changes").await;
    let changes_file = f
        .get(&format!(
            "file?view=changes&generation={}&id={}",
            parameter(&changes, "generation"),
            parameter(row(&changes, "draft"), "id")
        ))
        .await;
    assert!(changes_file["edit"].is_null());

    let (status, other_tree) = f.request(second_session, "tree?view=all", true).await;
    assert_eq!(status, StatusCode::OK);
    let stale_generation = parameter(&other_tree, "generation");
    f.write("draft", "external edit\r\n");
    let conflict = f.save_review("draft", "replacement", &digest).await;
    let current = review_digest("external edit\r\n");
    assert_eq!(conflict.0, StatusCode::CONFLICT);
    assert_eq!(conflict.1["code"], "review_conflict");
    assert_eq!(conflict.1["currentDigest"], current);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external edit\r\n");

    let mut previous = std::fs::File::open(&path).unwrap();
    let replacement = format!("{}\n", "a".repeat(2000)).repeat(66);
    let saved = f.save_review("draft", &replacement, &current).await;
    assert_eq!(saved.0, StatusCode::OK, "{}", saved.1);
    assert_eq!(saved.1["digest"], review_digest(&replacement));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), replacement);
    let metadata = std::fs::metadata(&path).unwrap();
    assert_eq!(metadata.mode() & 0o7777, 0o751);
    assert_ne!(metadata.ino(), previous.metadata().unwrap().ino());
    let mut old_contents = String::new();
    previous.read_to_string(&mut old_contents).unwrap();
    assert_eq!(old_contents, "external edit\r\n");
    assert!(!std::fs::read_dir(f.dir.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".deck-review-")
    }));

    let stale = f
        .request(
            second_session,
            &format!("tree?view=all&generation={stale_generation}"),
            true,
        )
        .await;
    assert_eq!(stale.0, StatusCode::CONFLICT);
    assert_eq!(stale.1["code"], "review_stale");
    assert_ne!(f.get("tree?view=all").await["generation"], generation);
}
