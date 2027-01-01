use super::{project_tools::commit_shared_image, *};
use crate::Store;
use deck2_shared::Phase;

fn delegate_tool(inventory: &Value) -> &Value {
    inventory
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "deck_delegate")
        .unwrap()
}

#[tokio::test]
async fn codex_advertises_admitted_new_task_roles() {
    let (_dir, _app, bridge) = fixture().await;
    let inventory = bridge.inventory();
    let schema = &delegate_tool(&inventory)["inputSchema"];
    assert_eq!(
        schema["properties"]["agent"]["examples"],
        json!(["apply-deep"])
    );
}

// The startup prompt and authenticated bridge both use the admitted assignments.
// Fresh tasks use configured roles; the schema leaves continuation ownership to the host.
#[tokio::test]
async fn lead_roster_and_delegate_inventory_follow_admitted_assignments() {
    use deck2_shared::{MemberAssignment, NativeBinding, NativeRunner, RunnerBinding};

    let (_dir, app, bridge) = fixture().await;
    drop(bridge);
    let id = "coordination-root";
    let mut receipt = app.receipt(id).unwrap();
    let specialists = &crate::session_contract::MEMBERS[1..];
    let role_body = crate::session_roles::Role::packaged_instructions("lead").unwrap();
    let runners = [
        ("codex", NativeRunner::Codex),
        (crate::claude::RUNNER, NativeRunner::Claude),
        (crate::agy::RUNNER, NativeRunner::Agy),
    ];
    for (runner, native_runner) in runners {
        for assigned in [specialists, &["investigate", "apply-deep"][..], &[]] {
            let snapshot = receipt.configuration.as_mut().unwrap();
            let contract = snapshot.session_contract.as_mut().unwrap();
            contract.members.retain(|id, _| id == "lead");
            contract.members.get_mut("lead").unwrap().runner_id = runner.into();
            contract.members.insert(
                "setup".into(),
                MemberAssignment {
                    runner_id: "codex".into(),
                    model_id: "fixture/retired".into(),
                    thinking: None,
                },
            );
            for (idx, &role) in assigned.iter().enumerate() {
                contract.members.insert(
                    role.into(),
                    MemberAssignment {
                        runner_id: runners[idx % runners.len()].0.into(),
                        model_id: format!("fixture/{role}"),
                        thinking: None,
                    },
                );
            }
            let instructions = match native_runner {
                NativeRunner::Codex => {
                    crate::session_roles::lead_instructions(&role_body, contract)
                }
                NativeRunner::Claude => crate::claude::lead_instructions(contract).unwrap(),
                NativeRunner::Agy => crate::agy::lead_instructions(contract).unwrap(),
                _ => unreachable!(),
            };
            crate::session_skills::assert_single_index(&instructions);
            for &role in specialists {
                let prefix = format!("- {role} (");
                let row = instructions.lines().find(|line| line.starts_with(&prefix));
                if let Some(index) = assigned.iter().position(|&id| id == role) {
                    let assigned_runner = runners[index % runners.len()].0;
                    let prefix = format!(r#"- {role} ("{assigned_runner}/fixture/{role}") — "#);
                    let purpose = row.unwrap().strip_prefix(&prefix).unwrap();
                    assert!(!purpose.trim().is_empty());
                } else {
                    assert!(row.is_none(), "{runner}: unassigned {role}");
                }
            }
            assert!(
                !instructions
                    .lines()
                    .any(|line| line.starts_with("- lead ("))
            );
            assert!(
                !instructions
                    .lines()
                    .any(|line| line.starts_with("- setup ("))
            );
            assert_eq!(
                instructions.contains("## Configured members for new tasks"),
                !assigned.is_empty()
            );

            // Bridge advertisement only needs the recorded native transport.
            snapshot.native = Some(NativeBinding {
                runner: native_runner,
                protocol: "fixture".into(),
                version: "fixture".into(),
                executable: RunnerBinding {
                    path: "/fixture".into(),
                    executable: "fixture".into(),
                    ownership: "fixture".into(),
                    model: None,
                    qualification: "fixture".into(),
                    catalog: None,
                },
                storage: "fixture".into(),
                configuration: "fixture".into(),
                role: "fixture".into(),
            });
            app.store.lock().unwrap().save(&mut receipt).unwrap();
            let bridge = Bridge::start(&app, id).await.unwrap();
            let inventory = bridge.inventory();
            let delegate = delegate_tool(&inventory);
            let schema = &delegate["inputSchema"];
            let agent = &schema["properties"]["agent"];
            let description = agent["description"].as_str().unwrap();
            assert!(
                !description
                    .split(|c: char| !c.is_ascii_alphabetic() && c != '-')
                    .any(|word| word == "setup")
            );
            for &role in specialists {
                let advertised = description
                    .split(|c: char| !c.is_ascii_alphabetic() && c != '-')
                    .any(|word| word == role);
                assert_eq!(advertised, assigned.contains(&role));
            }
            if native_runner == NativeRunner::Agy {
                // Full-roster serialized tool size from the compact schema in 95c02a8c.
                assert!(delegate.to_string().len() <= 1035);
                assert!(schema.get("allOf").is_none());
                assert_eq!(agent["type"], "string");
            } else {
                assert_eq!(agent["examples"], json!(assigned));
                assert_eq!(
                    schema["allOf"][0]["if"],
                    json!({"not": {"required": ["continueTaskId"]}})
                );
                let new_owner = &schema["allOf"][0]["then"]["properties"]["agent"];
                if assigned.is_empty() {
                    assert_eq!(*new_owner, json!(false));
                } else {
                    assert_eq!(new_owner["enum"], json!(assigned));
                }
            }
        }
    }
}
#[test]
fn original_coordination_and_request_relay_are_callable_by_their_roles() {
    let lead = tools(false);
    let member = tools(true);
    for name in [
        "deck_task_wait",
        "deck_share_image",
        "deck_decision_open",
        "deck_decision_list",
        "deck_decision_revise",
        "deck_decision_resolve",
        "deck_approve",
    ] {
        assert!(
            lead.as_array().unwrap().iter().any(|t| t["name"] == name),
            "missing {name}"
        );
    }
    assert!(
        member
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "deck_approve")
    );
    assert!(
        !member
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "deck_delegate")
    );
}
// Protects usable exact handoff references through the authenticated member
// bridge, without granting unrelated reads, mutations or Lead retrieval proof.
#[tokio::test]
async fn member_reads_only_assigned_sources_and_own_predecessors() {
    let (_d, app, _lead) = fixture().await;
    let (source, unrelated, worker, attempt, text) = {
        let mut store = app.store.lock().unwrap();
        let mut ids = Vec::new();
        let text = "界".repeat(10000);
        for (i, prompt) in ["Source", "Unrelated", "Worker"].iter().enumerate() {
            let result = crate::session_tasks::tool(
                &mut store,
                "coordination-root",
                "deck_delegate",
                &json!({"agent":"apply-deep","task":prompt}),
                &format!("read-source-{i}"),
            )
            .unwrap();
            let id = result["taskId"].as_str().unwrap().to_string();
            let mut t = store.task(&id).unwrap();
            t.attempts[0].phase = Phase::Completed;
            t.attempts[0].settled_ms = Some(crate::now());
            t.attempts[0].report = Some(deck2_shared::TaskReport {
                attempt: t.attempts[0].id.clone(),
                text: text.clone(),
                digest: crate::tasks::digest(text.as_bytes()),
            });
            store.save_normal_task(&t).unwrap();
            ids.push(id);
        }
        crate::session_tasks::tool(&mut store,"coordination-root","deck_delegate",&json!({"agent":"apply-deep","continueTaskId":ids[2],"task":"Review assigned source","sourceTasks":[{"taskId":ids[0],"attempt":1}]}),"read-worker-next").unwrap();
        let t = store.task(&ids[2]).unwrap();
        (
            ids[0].clone(),
            ids[1].clone(),
            ids[2].clone(),
            t.attempts[1].id.clone(),
            text,
        )
    };
    let member = Bridge::start_member(&app, &worker, &attempt).await.unwrap();
    let calls: i64 = app
        .store
        .lock()
        .unwrap()
        .conn
        .query_row("SELECT COUNT(*) FROM task_calls", [], |r| r.get(0))
        .unwrap();
    for id in [&source, &worker] {
        let response = call(
            member.config.clone(),
            "deck_task_result",
            json!({"taskId":id,"attempt":1}),
        )
        .await;
        assert_eq!(
            response["result"]["isError"], false,
            "assigned report unavailable: {response}"
        );
        let report: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(report["result"]["text"], text);
        assert_eq!(report["attempt"], 1);
    }
    for args in [
        json!({"taskId":unrelated,"attempt":1}),
        json!({"taskId":source}),
        json!({"taskId":source,"attempt":2}),
        json!({"taskId":worker,"attempt":2}),
    ] {
        let response = call(member.config.clone(), "deck_task_result", args).await;
        assert!(
            response.get("error").is_some() || response["result"]["isError"] == true,
            "{response}"
        );
    }
    let denied = call(
        member.config.clone(),
        "deck_task_cancel",
        json!({"taskId":worker,"attempt":2}),
    )
    .await;
    assert!(denied.get("error").is_some());
    assert_eq!(
        app.store
            .lock()
            .unwrap()
            .conn
            .query_row("SELECT COUNT(*) FROM task_calls", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        calls,
        "member read cannot create Lead retrieval receipts"
    );
    app.store
        .lock()
        .unwrap()
        .revoke_session_grants("coordination-session")
        .unwrap();
    let revoked = call(
        member.config.clone(),
        "deck_task_result",
        json!({"taskId":source,"attempt":1}),
    )
    .await;
    assert!(revoked.get("error").is_some());
}

pub(crate) async fn fixture() -> (tempfile::TempDir, App, Bridge) {
    let d = tempfile::tempdir().unwrap();
    let store = Store::open_memory(d.path().to_str().unwrap()).unwrap();
    fixture_with_store(d, store).await
}

async fn fixture_with_store(
    d: tempfile::TempDir,
    mut store: Store,
) -> (tempfile::TempDir, App, Bridge) {
    store.register_codex("a".repeat(64)).unwrap();
    let c=serde_json::from_value(json!({"api":deck2_shared::API,"id":"coordination-session","title":"Session","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"apply-deep":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
    store.create_session(&c).unwrap();
    let c=serde_json::from_value(json!({"api":deck2_shared::API,"id":"coordination-root","session":"coordination-session","mode":"session_v1","prompt":"Coordinate fixture"})).unwrap();
    let mut r = store.admit(&c).unwrap();
    r.phase = Phase::Running;
    r.thread = Some("thread".into());
    r.turn = Some("turn".into());
    r.dispatch_ms = Some(crate::now());
    store.save(&mut r).unwrap();
    let app = App::with_browser_cookie(
        store,
        "127.0.0.1:32123".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
        FIXTURE_COOKIE.into(),
    );
    let b = Bridge::start(&app, "coordination-root").await.unwrap();
    (d, app, b)
}
pub(crate) async fn call(config: Value, name: &str, args: Value) -> Value {
    reqwest::Client::new().post(config["url"].as_str().unwrap()).header("authorization",config["http_headers"]["Authorization"].as_str().unwrap()).json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).send().await.unwrap().json().await.unwrap()
}
const FIXTURE_COOKIE: &str = "share-image-fixture-browser";
const SHARE_TOOL: &str = "deck_share_image";

fn screenshot() -> Vec<u8> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[61, 161, 104], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    png
}

fn share_result(body: &Value) -> Value {
    assert_eq!(body["result"]["isError"], false, "{body}");
    serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn share_error(body: &Value) -> &str {
    assert_eq!(body["result"]["isError"], true, "{body}");
    body["result"]["content"][0]["text"].as_str().unwrap()
}

#[tokio::test]
async fn lead_image_shares_project_retry_and_retention() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let store = Store::open(&db, dir.path().to_str().unwrap()).unwrap();
    let (dir, app, lead) = fixture_with_store(dir, store).await;
    let root = "coordination-root";
    let session = "coordination-session";
    let source = dir.path().join("shot.png");
    let png = screenshot();
    std::fs::write(&source, &png).unwrap();
    let args = json!({"path":"./shot.png","requestId":"shot-1","caption":"Settings <preview>"});
    assert!(lead.coordination_permitted(SHARE_TOOL, &args));
    {
        let store = app.store.lock().unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER reject_share BEFORE INSERT ON lead_image_shares
             BEGIN SELECT RAISE(ABORT,'test fault'); END;",
            )
            .unwrap();
    }
    let failed = call(lead.config.clone(), SHARE_TOOL, args.clone()).await;
    assert!(share_error(&failed).contains("Cannot record Lead image share"));
    {
        let store = app.store.lock().unwrap();
        assert_eq!(
            store
                .conn
                .query_row("SELECT COUNT(*) FROM images", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            0
        );
        store
            .conn
            .execute_batch("DROP TRIGGER reject_share")
            .unwrap();
    }
    let router = crate::server::router(app.clone());
    let get = |path: &str| {
        Request::builder()
            .uri(path)
            .header("host", &app.host)
            .header("cookie", format!("deck2_32123={FIXTURE_COOKIE}"))
            .body(Body::empty())
            .unwrap()
    };
    let bootstrap = router
        .clone()
        .oneshot(get("/api/workspace?transport=events"))
        .await
        .unwrap();
    let cursor = bootstrap.headers()["x-deck-workspace-cursor"]
        .to_str()
        .unwrap()
        .to_owned();
    let before: Value =
        serde_json::from_slice(&bootstrap.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(before["receipts"][0]["leadImages"], json!([]));
    let path = format!("/api/workspace/events?after={cursor}");
    let mut updates = router
        .clone()
        .oneshot(get(&path))
        .await
        .unwrap()
        .into_body();
    assert_eq!(
        updates.frame().await.unwrap().unwrap().into_data().unwrap(),
        ": ready\n\n"
    );

    // Concurrent identical calls publish one image, using exact argument
    // identity even after the project file is removed.
    let (first, concurrent) = tokio::join!(
        call(lead.config.clone(), SHARE_TOOL, args.clone()),
        call(lead.config.clone(), SHARE_TOOL, args.clone()),
    );
    let result = share_result(&first);
    assert_eq!(share_result(&concurrent), result);
    let id = result["imageId"].as_str().unwrap();
    std::fs::remove_file(source).unwrap();
    assert_eq!(
        share_result(&call(lead.config.clone(), SHARE_TOOL, args.clone()).await),
        result
    );
    let mut changed = args.clone();
    changed["caption"] = json!("Different caption");
    let conflict = call(lead.config.clone(), SHARE_TOOL, changed).await;
    assert!(share_error(&conflict).contains("conflicts"));

    let expected = json!([{
        "imageId": id, "caption": "Settings <preview>", "mime": "image/png", "width": 1, "height": 1
    }]);
    let update = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let frame = updates.frame().await.unwrap().unwrap().into_data().unwrap();
            if !frame.starts_with(b"event: heartbeat") {
                break frame;
            }
        }
    })
    .await
    .unwrap();
    let payload: Value = serde_json::from_str(
        std::str::from_utf8(&update)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        payload["collections"]["receipts"]["changed"][0]["leadImages"],
        expected
    );
    let response = router
        .oneshot(get(&format!("/api/sessions/{session}/images/{id}")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        png.as_slice()
    );

    let projected = crate::server::project_workspace(&app).unwrap();
    assert_eq!(projected["receipts"][0]["leadImages"], expected);
    assert_eq!(projected["receipts"][0]["attachments"], json!([]));

    let mut store = app.store.lock().unwrap();
    assert_eq!(store.image(session, id).unwrap().1, png);
    assert!(store.image(&store.session, id).is_err());
    assert!(store.remove_image(session, id).is_err());
    assert!(store.command_images(session, &[id.into()]).is_err());
    assert!(
        store
            .conn
            .execute("DELETE FROM images WHERE id=?1", [id])
            .is_err()
    );
    let mut receipt = store.get(root).unwrap().unwrap();
    assert!(receipt.lead_images.is_empty());
    receipt.text = "Subsequent native output".into();
    receipt.phase = Phase::Completed;
    store.save(&mut receipt).unwrap();
    assert_eq!(
        store.lead_image_projection(Some(root)).unwrap()[root][0].image_id,
        id
    );
    crate::images::inspect(&store.conn).unwrap();
    let reopened = Store::open(&db, dir.path().to_str().unwrap()).unwrap();
    let (schema, revision) = reopened.schema_identity().unwrap();
    assert_eq!(schema, 18);
    assert!(revision >= 1);
    assert_eq!(store.schema_identity().unwrap(), (schema, revision));
    assert_eq!(
        reopened.lead_image_projection(Some(root)).unwrap()[root][0].image_id,
        id
    );
    drop(reopened);
    store
        .conn
        .execute(
            "UPDATE lead_image_shares SET attempt='wrong' WHERE image_id=?1",
            [id],
        )
        .unwrap();
    assert!(crate::images::inspect(&store.conn).is_err());
    store
        .conn
        .execute(
            "UPDATE lead_image_shares SET attempt=?1 WHERE image_id=?2",
            rusqlite::params![receipt.attempt, id],
        )
        .unwrap();

    store.remove_session(session).unwrap();
    for table in ["lead_image_shares", "images"] {
        let count: u32 = store
            .conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE session=?1"),
                [session],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
}

#[tokio::test]
async fn lead_image_shares_deny_members_and_recheck_revocation_at_commit() {
    let (dir, app, lead) = fixture().await;
    std::fs::write(dir.path().join("shot.png"), screenshot()).unwrap();
    let args = json!({"path":"shot.png","requestId":"shot-1"});
    let (task, attempt) = {
        let mut store = app.store.lock().unwrap();
        let task = crate::session_tasks::tool(
            &mut store,
            "coordination-root",
            "deck_delegate",
            &json!({"agent":"apply-deep","task":"Inspect fixture"}),
            "share-image-member",
        )
        .unwrap()["taskId"]
            .as_str()
            .unwrap()
            .to_owned();
        let attempt = store.task(&task).unwrap().attempts[0].id.clone();
        (task, attempt)
    };
    let member = Bridge::start_member(&app, &task, &attempt).await.unwrap();
    assert!(
        !member
            .inventory()
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == SHARE_TOOL)
    );
    assert!(!member.coordination_permitted(SHARE_TOOL, &args));
    let response = call(member.config.clone(), SHARE_TOOL, args.clone()).await;
    assert_eq!(
        response["error"]["message"],
        "Unknown or unadvertised session tool"
    );

    let request = crate::images::ShareImage::parse(&args).unwrap();
    let png = screenshot();
    let metadata = crate::images::validate(&png).unwrap();
    app.store
        .lock()
        .unwrap()
        .revoke_session_grants("coordination-session")
        .unwrap();
    // File decoding succeeded before revocation. Publication still has to
    // pass the live authority check while holding the Store through commit.
    assert!(
        commit_shared_image(
            &lead.scope,
            &app,
            &request,
            &request.fingerprint(),
            Ok((metadata, png))
        )
        .is_err()
    );
    let response = call(lead.config.clone(), SHARE_TOOL, args).await;
    assert_eq!(response["error"], "Attempt authority revoked");
    let store = app.store.lock().unwrap();
    assert!(store.lead_image_projection(None).unwrap().is_empty());
    assert_eq!(
        store
            .conn
            .query_row("SELECT COUNT(*) FROM images", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn lead_image_shares_confine_paths_and_enforce_image_limits() {
    let (dir, app, lead) = fixture().await;
    let outside = tempfile::tempdir().unwrap();
    let external = outside.path().join("shot.png");
    let png = screenshot();
    std::fs::write(&external, &png).unwrap();
    std::fs::write(dir.path().join("not-an-image"), b"text").unwrap();
    std::fs::create_dir(dir.path().join("directory")).unwrap();
    std::os::unix::fs::symlink(&external, dir.path().join("link.png")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("linked-directory")).unwrap();
    std::fs::File::create(dir.path().join("oversize.png"))
        .unwrap()
        .set_len(crate::images::MAX_IMAGE as u64 + 1)
        .unwrap();
    let wide = dir.path().join("too-wide.png");
    let mut encoded = Vec::new();
    use image::ImageEncoder;
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(&vec![0; 16_385], 16_385, 1, image::ExtendedColorType::L8)
        .unwrap();
    std::fs::write(wide, encoded).unwrap();
    // PNG header declares 8000 × 5001. Its compressed data only encodes one
    // pixel, so a dimension error must precede an attempt to decode the body.
    use base64::Engine;
    let too_many_pixels = base64::engine::general_purpose::STANDARD.decode(
        "iVBORw0KGgoAAAANSUhEUgAAH0AAABOJCAIAAAB41B+rAAAADElEQVR4nGOwXZgBAAJlAUcFrSSjAAAAAElFTkSuQmCC",
    ).unwrap();
    std::fs::write(dir.path().join("too-many-pixels.png"), too_many_pixels).unwrap();
    let over_pixels = call(
        lead.config.clone(),
        SHARE_TOOL,
        json!({"path":"too-many-pixels.png","requestId":"over-pixels"}),
    )
    .await;
    assert!(share_error(&over_pixels).contains("40 megapixels"));
    for (index, path) in [
        external.to_str().unwrap(),
        "../shot.png",
        "directory/../shot.png",
        "link.png",
        "linked-directory/shot.png",
        "directory",
        "not-an-image",
        "oversize.png",
        "too-wide.png",
    ]
    .into_iter()
    .enumerate()
    {
        let rejected = call(
            lead.config.clone(),
            SHARE_TOOL,
            json!({"path":path,"requestId":format!("invalid-{index}")}),
        )
        .await;
        assert!(!share_error(&rejected).is_empty(), "{path}");
    }
    assert!(
        app.store
            .lock()
            .unwrap()
            .lead_image_projection(None)
            .unwrap()
            .is_empty()
    );

    let file = dir.path().join("shot.png");
    let mut padded = png.clone();
    padded.resize(crate::images::MAX_IMAGE, 0);
    std::fs::write(&file, &padded).unwrap();
    for index in 0..4 {
        let result = call(
            lead.config.clone(),
            SHARE_TOOL,
            json!({"path":"shot.png","requestId":format!("large-{index}")}),
        )
        .await;
        share_result(&result);
    }
    std::fs::write(&file, &png).unwrap();
    let over_bytes = call(
        lead.config.clone(),
        SHARE_TOOL,
        json!({"path":"shot.png","requestId":"over-bytes"}),
    )
    .await;
    assert!(share_error(&over_bytes).contains("20 MiB"));

    // A separate turn has its own 8-image budget.
    let second = {
        let mut store = app.store.lock().unwrap();
        let mut prior = store.get("coordination-root").unwrap().unwrap();
        prior.phase = Phase::Completed;
        store.save(&mut prior).unwrap();
        let input = serde_json::from_value(json!({"api":deck2_shared::API,"id":"next-image-turn","session":"coordination-session","mode":"session_v1","prompt":"Share screenshots"})).unwrap();
        store.admit(&input).unwrap()
    };
    let bridge = Bridge::start(&app, &second.id).await.unwrap();
    for index in 0..8 {
        let result = call(
            bridge.config.clone(),
            SHARE_TOOL,
            json!({"path":"shot.png","requestId":format!("small-{index}")}),
        )
        .await;
        share_result(&result);
    }
    let over_count = call(
        bridge.config.clone(),
        SHARE_TOOL,
        json!({"path":"shot.png","requestId":"over-count"}),
    )
    .await;
    assert!(share_error(&over_count).contains("8 images"));
    let store = app.store.lock().unwrap();
    assert_eq!(
        store.lead_image_projection(None).unwrap()[&second.id].len(),
        8
    );
    crate::images::inspect(&store.conn).unwrap();
}

// Protects live host identity, configured membership and exact policy scope.
// Oracle: intrinsic coordination has no grant prerequisite; revoked/foreign
// authority and member delegation cannot qualify; protected relays still wait.
#[tokio::test]
async fn intrinsic_coordination_keeps_host_and_member_boundaries() {
    let (_dir, app, bridge) = fixture().await;
    assert!(bridge.coordination_permitted(
        "deck_delegate",
        &json!({"agent":"apply-deep","task":"First"})
    ));
    for (name, args) in [
        ("deck_delegate", json!({"agent":"lead"})),
        ("deck_delegate", json!({"agent":"quality"})),
        ("deck_delegate", json!({"agent":"spoof"})),
        ("deck_exec", json!({})),
        ("deck_decision_resolve", json!({})),
        ("send_message", json!({})),
    ] {
        assert!(
            !bridge.coordination_permitted(name, &args),
            "{name}: {args}"
        );
    }
    for name in [
        "deck_task_list",
        "deck_task_result",
        "deck_task_integrate",
        "deck_task_wait",
        "deck_task_cancel",
        "deck_session_history",
        "deck_approve",
    ] {
        assert!(bridge.coordination_permitted(name, &json!({})), "{name}");
    }
    let task = {
        let mut store = app.store.lock().unwrap();
        crate::session_tasks::tool(
            &mut store,
            "coordination-root",
            "deck_delegate",
            &json!({"agent":"apply-deep","task":"Report"}),
            "intrinsic-task",
        )
        .unwrap()["taskId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let attempt = app.store.lock().unwrap().task(&task).unwrap().attempts[0]
        .id
        .clone();
    let member = Bridge::start_member(&app, &task, &attempt).await.unwrap();
    assert!(!member.coordination_permitted("deck_delegate", &json!({"agent":"apply-deep"})));
    let denied = call(
        member.config.clone(),
        "deck_delegate",
        json!({"agent":"apply-deep","task":"Bypass"}),
    )
    .await;
    assert!(denied.get("error").is_some());
    // Relay invocation itself is intrinsic; its requested effect is not.
    let pending_effect = tokio::spawn(call(
        member.config.clone(),
        "deck_approve",
        json!({"tool_name":"command","input":{"command":"touch protected"}}),
    ));
    // The relay requires a running member with native correlation.
    // The unstarted member has no such authority and must fail closed.
    assert!(pending_effect.await.unwrap()["result"]["isError"] == true);
    let request = tokio::spawn(call(
        bridge.config.clone(),
        "deck_approve",
        json!({"tool_name":"command","input":{"command":"touch protected"}}),
    ));
    let d = pending(&app).await;
    assert_eq!(d.state, deck2_shared::DecisionState::Pending);
    assert_eq!(d.native.as_ref().unwrap().method, "deck/approve");
    let bad = deck2_shared::Resolve {
        api: deck2_shared::API,
        command_id: "wrong-revision".into(),
        expected_revision: d.revision + 1,
        response: deck2_shared::DecisionResponse::AllowOnce,
    };
    assert!(app.store.lock().unwrap().resolve(&d.id, &bad).is_err());
    app.store
        .lock()
        .unwrap()
        .revoke_session_grants("coordination-session")
        .unwrap();
    assert!(!bridge.coordination_permitted("deck_task_list", &json!({})));
    assert!(
        !member.coordination_permitted("deck_task_result", &json!({"taskId":task,"attempt":1}))
    );
    let denied = call(bridge.config.clone(), "deck_task_list", json!({})).await;
    assert!(denied.get("error").is_some());
    let result = request.await.unwrap();
    let body: Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["behavior"], "deny");
}

// Protects report treatment as a ledger-only, idempotent operation. Oracle:
// exact retrieved evidence required; one treatment on exact replay; no consent
// records, filesystem merge or command execution implied by adoption.
#[tokio::test]
async fn intrinsic_result_recording_preserves_exact_once_report_contract() {
    let (_dir, app, bridge) = fixture().await;
    let (task, attempt) = {
        let mut store = app.store.lock().unwrap();
        let args = json!({"agent":"apply-deep","task":"Report"});
        let value = crate::session_tasks::tool(
            &mut store,
            "coordination-root",
            "deck_delegate",
            &args,
            "same-invocation",
        )
        .unwrap();
        let retry = crate::session_tasks::tool(
            &mut store,
            "coordination-root",
            "deck_delegate",
            &args,
            "same-invocation",
        )
        .unwrap();
        assert_eq!(value, retry);
        assert!(
            crate::session_tasks::tool(
                &mut store,
                "coordination-root",
                "deck_delegate",
                &json!({"agent":"apply-deep","task":"Changed"}),
                "same-invocation"
            )
            .is_err()
        );
        let id = value["taskId"].as_str().unwrap().to_string();
        let mut t = store.task(&id).unwrap();
        let a = &mut t.attempts[0];
        a.phase = Phase::Completed;
        a.settled_ms = Some(crate::now());
        a.report = Some(deck2_shared::TaskReport {
            attempt: a.id.clone(),
            text: "Exact report".into(),
            digest: crate::tasks::digest(b"Exact report"),
        });
        store.save_normal_task(&t).unwrap();
        (id, 1)
    };
    let report = call(
        bridge.config.clone(),
        "deck_task_result",
        json!({"taskId":task,"attempt":attempt}),
    )
    .await;
    assert_eq!(report["result"]["isError"], false, "{report}");
    let report: Value =
        serde_json::from_str(report["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let args = json!({"taskId":task,"attempt":attempt,"commandId":"intrinsic-integrate","state":"integrated","note":"Reviewed exact evidence","evidenceSeqs":report["evidenceSeqs"]});
    let _personality_guard = crate::lead_personality::lock_for_test();
    for mode in [crate::lead_personality::Mode::Teacher, crate::lead_personality::Mode::Pragmatic, crate::lead_personality::Mode::ExtremeSaver] {
        {
            let store = app.store.lock().unwrap();
            crate::lead_personality::apply_for_test(&store, mode);
        }
        let r = call(bridge.config.clone(), "deck_task_integrate", args.clone()).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
    }
    let store = app.store.lock().unwrap();
    assert_eq!(store.task(&task).unwrap().attempts[0].treatments.len(), 1);
    assert!(
        store
            .get("coordination-root")
            .unwrap()
            .unwrap()
            .decisions
            .is_empty()
    );
}

// Distinct historical results stay bounded and validate without a current catalog match.
#[tokio::test]
async fn skill_search_history_is_bounded_and_checks_ownership() {
    let (_dir, app, bridge) = fixture().await;
    let store = app.store.lock().unwrap();
    let scope = &bridge.scope;
    for malformed in [Value::Null, json!({"candidates":[{}]})] {
        assert!(crate::session_skills::record_search(
            &store.conn,
            &scope.session,
            &scope.root,
            &scope.attempt,
            &malformed,
        )
        .is_err());
    }
    for i in 0..40 {
        crate::session_skills::record_search(
            &store.conn,
            &scope.session,
            &scope.root,
            &scope.attempt,
            &json!({"candidates":[{"name":format!("retired-{i}")}]}),
        )
        .unwrap();
    }
    let rows: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM session_events WHERE kind LIKE 'instruction:search:%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 32);
    crate::session_tasks::inspect_events(&store.conn).unwrap();
    store
        .conn
        .execute(
            "UPDATE session_events SET attempt='wrong' WHERE kind LIKE 'instruction:search:%'",
            [],
        )
        .unwrap();
    assert!(crate::session_tasks::inspect_events(&store.conn).is_err());
}

// Protects optional search evidence and mandatory delivery receipts under the same write failure.
#[tokio::test]
async fn skill_receipt_failure_only_blocks_delivery() {
    let (_dir, app, bridge) = fixture().await;
    app.store
        .lock()
        .unwrap()
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER reject_receipt BEFORE INSERT ON session_events
             WHEN NEW.kind LIKE 'instruction:%' BEGIN SELECT RAISE(ABORT, 'synthetic'); END;",
        )
        .unwrap();
    let invoke = |name, args: &Value| {
        coordination::call_store_tool(&bridge.scope, &app, name, args, &Value::Null)
    };
    let query = json!({"query":"verification"});
    let expected = crate::session_skills::call("deck_skill_search", &query).unwrap();
    assert_eq!(invoke("deck_skill_search", &query).unwrap(), expected);
    assert!(invoke("deck_skill_load", &json!({"skill":"deck-verification"})).is_err());
}

// protects: authenticated attempt delivery and revocation, including ledger validation.
// Oracle: selected resources are returned only to the live authenticated
// attempt, with exact delivery evidence; revocation ends even read access.
#[tokio::test]
async fn selected_skill_delivery_is_attempt_scoped_and_revoked_live() {
    let (_dir, app, bridge) = fixture().await;
    let found = call(
        bridge.config.clone(),
        "deck_skill_search",
        json!({"query":"verification","limit":2}),
    )
    .await;
    assert!(found.get("error").is_none(), "{found}");
    let response: Value =
        serde_json::from_str(found["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let names: Vec<_> = response["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| &v["name"])
        .collect();
    assert!(!names.is_empty());
    let empty = call(
        bridge.config.clone(),
        "deck_skill_search",
        json!({"query":"privatezzz"}),
    )
    .await;
    assert_eq!(empty["result"]["isError"], false);
    {
        let store = app.store.lock().unwrap();
        let mut stmt = store
            .conn
            .prepare(
                "SELECT body FROM session_events WHERE session=?1 AND task=?2 AND attempt=?3
             AND kind LIKE 'instruction:search:%' ORDER BY seq",
            )
            .unwrap();
        let bodies: Vec<Value> = stmt
            .query_map(
                rusqlite::params![
                    bridge.scope.session,
                    bridge.scope.root,
                    bridge.scope.attempt
                ],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
            .map(|s| serde_json::from_str(&s.unwrap()).unwrap())
            .collect();
        assert_eq!(
            bodies,
            [json!({"candidates":names}), json!({"candidates":[]})]
        );
        let mut view = json!({});
        crate::session_skills::DeliveryProjection::read(&store.conn)
            .unwrap()
            .attach(
                &bridge.scope.session,
                &bridge.scope.root,
                &bridge.scope.attempt,
                &mut view,
            );
        assert!(view.get("skillsLoaded").is_none());
    }
    let loaded = call(
        bridge.config.clone(),
        "deck_skill_load",
        json!({"skill":"deck-verification"}),
    )
    .await;
    let content = loaded["result"]["content"][0]["text"].as_str().unwrap();
    let value: Value = serde_json::from_str(content).unwrap();
    assert_eq!(
        value["sha256"],
        crate::tasks::digest(value["content"].as_str().unwrap().as_bytes())
    );
    let count:i64=app.store.lock().unwrap().conn.query_row("SELECT COUNT(*) FROM session_events WHERE session='coordination-session' AND task='coordination-root' AND kind LIKE 'instruction:delivery:%'",[],|r|r.get(0)).unwrap();
    assert_eq!(count, 1);
    assert!(
        crate::session_tasks::inspect_events(&app.store.lock().unwrap().conn).is_ok(),
        "Delivered resource provenance must survive event-ledger validation on reopen"
    );
    {
        let store = app.store.lock().unwrap();
        let body: String = store
            .conn
            .query_row(
                "SELECT body FROM session_events WHERE kind LIKE 'instruction:delivery:%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE session_events SET body='{}' WHERE kind LIKE 'instruction:delivery:%'",
                [],
            )
            .unwrap();
        assert!(
            crate::session_tasks::inspect_events(&store.conn).is_err(),
            "Unknown/corrupt delivery cannot become accepted history"
        );
        store
            .conn
            .execute(
                "UPDATE session_events SET body=?1 WHERE kind LIKE 'instruction:delivery:%'",
                [body],
            )
            .unwrap();
    }
    let invalid = call(
        bridge.config.clone(),
        "deck_skill_load",
        json!({"skill":"deck-verification","resource":"../config.toml"}),
    )
    .await;
    assert!(invalid["result"]["isError"] == true || invalid.get("error").is_some());
    app.store
        .lock()
        .unwrap()
        .revoke_session_grants("coordination-session")
        .unwrap();
    let revoked = call(
        bridge.config.clone(),
        "deck_skill_search",
        json!({"query":"security"}),
    )
    .await;
    assert!(revoked.get("error").is_some(), "{revoked}");
    assert_eq!(
        app.store
            .lock()
            .unwrap()
            .conn
            .query_row(
                "SELECT COUNT(*) FROM session_events WHERE kind LIKE 'instruction:search:%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    let after = call(
        bridge.config.clone(),
        "deck_skill_load",
        json!({"skill":"deck-verification"}),
    )
    .await;
    assert!(after.get("error").is_some(), "{after}");
}
// protects: Q91-02 distinct same-content resources retain exact attempt
// provenance across reopen; historical delivery keys remain readable.
// Oracle: resource identity includes its exact path, independently of bytes.
#[tokio::test]
async fn same_content_resource_deliveries_survive_reopen_with_legacy_ledger() {
    let (dir, app, bridge) = fixture().await;
    let paths = [
        "examples/event-stream.dataflow.json",
        "test/fixtures/v1-baseline/event-stream.dataflow.json",
    ];
    // Replay historical delivery metadata only. The retired skill cannot load today.
    let hash = crate::tasks::digest(b"same bytes");
    let deliveries = paths.map(|resource| json!({
        "skill":"archify", "resource":resource, "source":format!("deck/skills/external/archify/{resource}"),
        "sha256":hash, "bytes":10, "version":1
    }));
    let denied = call(
        bridge.config.clone(),
        "deck_skill_load",
        json!({"skill":"archify","resource":paths[0]}),
    )
    .await;
    assert_eq!(denied["result"]["isError"], true);
    // Seed a genuine pre-correction record, retaining its body and key.
    let historical =
        crate::session_skills::call("deck_skill_load", &json!({"skill":"deck-verification"}))
            .unwrap();
    let legacy_kind = format!(
        "instruction:delivery:deck-verification:{}",
        historical["sha256"].as_str().unwrap()
    );
    let legacy_body=json!({"skill":historical["skill"],"resource":historical["resource"],"source":historical["source"],"sha256":historical["sha256"],"bytes":historical["bytes"],"version":historical["version"],"delivery":"live scoped tool result; compliance unproven"}).to_string();
    let db = dir.path().join("reopen.sqlite");
    let attempt = app.receipt("coordination-root").unwrap().attempt;
    {
        let store = app.store.lock().unwrap();
        store
            .conn
            .execute(
                "INSERT INTO session_events(session,task,attempt,kind,body) VALUES(?1,?2,?3,?4,?5)",
                rusqlite::params![
                    "coordination-session",
                    "coordination-root",
                    attempt,
                    legacy_kind,
                    legacy_body
                ],
            )
            .unwrap();
    }
    // Repeating either exact resource must remain idempotent.
    for delivery in deliveries.iter().chain(&deliveries) {
        record_skill_delivery(&bridge.scope, &app, &app.store.lock().unwrap(), delivery).unwrap();
    }
    app.store
        .lock()
        .unwrap()
        .conn
        .backup("main", &db, None)
        .unwrap();
    drop(bridge);
    drop(app);
    let store = Store::open(&db, dir.path().to_str().unwrap()).unwrap();
    let mut receipt = json!({});
    crate::session_skills::DeliveryProjection::read(&store.conn)
        .unwrap()
        .attach(
            "coordination-session",
            "coordination-root",
            &attempt,
            &mut receipt,
        );
    assert_eq!(
        receipt["skillsLoaded"],
        json!([{"name":"archify","references":paths},{"name":"deck-verification","references":[]}])
    );
    let mut query=store.conn.prepare("SELECT body FROM session_events WHERE kind LIKE 'instruction:delivery:%' AND json_extract(body,'$.skill')='archify' ORDER BY json_extract(body,'$.resource')").unwrap();
    let recorded = query
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| serde_json::from_str::<Value>(&r.unwrap()).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        recorded.len(),
        2,
        "distinct resource paths must not collapse"
    );
    for (record, resource) in recorded.iter().zip(paths) {
        assert_eq!(record["resource"], resource);
        assert_eq!(record["sha256"], hash);
    }
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT body FROM session_events WHERE kind=?1",
                [legacy_kind],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        legacy_body
    );
}
// Protects exact receipt and attempt attribution across live updates and reopen.
#[tokio::test]
async fn packaged_skill_projection_keeps_receipts_and_retries_distinct() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn next_delta(stream: &mut Body) -> Value {
        loop {
            let frame = stream.frame().await.unwrap().unwrap().into_data().unwrap();
            let frame = std::str::from_utf8(&frame).unwrap();
            if let Some(data) = frame.lines().find_map(|line| line.strip_prefix("data: ")) {
                return serde_json::from_str(data).unwrap();
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let project = dir.path().to_str().unwrap();
    let store = Store::open(&db, project).unwrap();
    let (dir, app, lead) = fixture_with_store(dir, store).await;
    let root = "coordination-root";
    let (task, first) = {
        let mut store = app.store.lock().unwrap();
        let delegated = crate::session_tasks::tool(
            &mut store,
            root,
            "deck_delegate",
            &json!({"agent":"apply-deep","task":"Inspect fixture"}),
            "skill-projection-first",
        )
        .unwrap();
        let task = delegated["taskId"].as_str().unwrap().to_owned();
        let first = store.task(&task).unwrap().attempts[0].id.clone();
        (task, first)
    };
    let member = Bridge::start_member(&app, &task, &first).await.unwrap();
    for _ in 0..2 {
        let search = call(
            member.config.clone(),
            "deck_skill_search",
            json!({"query":"security"}),
        )
        .await;
        assert_eq!(search["result"]["isError"], false);
    }
    let searches = app.store.lock().unwrap().conn.query_row(
        "SELECT COUNT(*) FROM session_events WHERE task=?1 AND attempt=?2 AND kind LIKE 'instruction:search:%'",
        rusqlite::params![task, first], |row| row.get::<_, i64>(0)
    ).unwrap();
    assert_eq!(searches, 1);
    let initial = crate::server::project_workspace(&app).ok().unwrap();
    assert!(initial["receipts"][0]["skillsLoaded"].is_null());
    assert!(initial["tasks"][0]["attempts"][0]["skillsLoaded"].is_null());
    let router = crate::server::router(app.clone());
    let get = |path: &str| {
        Request::builder()
            .uri(path)
            .header("host", &app.host)
            .header("cookie", format!("deck2_32123={FIXTURE_COOKIE}"))
            .body(Body::empty())
            .unwrap()
    };
    let bootstrap = router
        .clone()
        .oneshot(get("/api/workspace?transport=events"))
        .await
        .unwrap();
    let cursor = bootstrap.headers()["x-deck-workspace-cursor"]
        .to_str()
        .unwrap();
    let mut stream = router
        .clone()
        .oneshot(get(&format!("/api/workspace/events?after={cursor}")))
        .await
        .unwrap()
        .into_body();
    let lead_skills = json!([{"name":"deck-verification","references":[]}]);
    let reference = "examples.md";
    let second_reference = "frameworks.md";
    let member_skills = json!([{"name":"idea-refine","references":[reference, second_reference]}]);
    for (config, args) in [
        (&lead.config, json!({"skill":"deck-verification"})),
        (
            &member.config,
            json!({"skill":"idea-refine","resource":reference}),
        ),
        (
            &member.config,
            json!({"skill":"idea-refine","resource":second_reference}),
        ),
        (
            &member.config,
            json!({"skill":"idea-refine","resource":reference}),
        ),
    ] {
        let result = call(config.clone(), "deck_skill_load", args).await;
        assert_eq!(result["result"]["isError"], false, "{result}");
    }
    let final_live = crate::server::project_workspace(&app).ok().unwrap();
    assert_eq!(final_live["receipts"][0]["skillsLoaded"], lead_skills);
    assert_eq!(
        final_live["tasks"][0]["attempts"][0]["skillsLoaded"],
        member_skills
    );
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let (mut lead_seen, mut member_seen) = (false, false);
        while !lead_seen || !member_seen {
            let delta = next_delta(&mut stream).await;
            lead_seen |= delta["collections"]["receipts"]["changed"][0]["skillsLoaded"] == lead_skills;
            member_seen |= delta["collections"]["tasks"]["changed"][0]["attempts"][0]["skillsLoaded"] == member_skills;
        }
    }).await.expect("skill deliveries must publish through workspace SSE");

    // Task-only workspace updates must retain the existing delivery projection.
    {
        let store = app.store.lock().unwrap();
        let mut record = store.task(&task).unwrap();
        record.attempts[0].phase = Phase::Running;
        store.save_task(&record).unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let delta = next_delta(&mut stream).await;
            let attempt = &delta["collections"]["tasks"]["changed"][0]["attempts"][0];
            if attempt["phase"] == "running" {
                assert_eq!(attempt["skillsLoaded"], member_skills);
                break;
            }
        }
    })
    .await
    .expect("task-only workspace update must publish");

    let second = {
        let mut store = app.store.lock().unwrap();
        let mut record = store.task(&task).unwrap();
        record.attempts[0].phase = Phase::Completed;
        record.attempts[0].settled_ms = Some(crate::now());
        store.save_normal_task(&record).unwrap();
        let retried = crate::session_tasks::tool(
            &mut store,
            root,
            "deck_delegate",
            &json!({"agent":"apply-deep","task":"Continue fixture","continueTaskId":task}),
            "skill-projection-second",
        )
        .unwrap();
        assert_eq!(retried["attempt"], 2);
        store.task(&task).unwrap().attempts[1].id.clone()
    };
    let retry = Bridge::start_member(&app, &task, &second).await.unwrap();
    let result = call(
        retry.config.clone(),
        "deck_skill_load",
        json!({"skill":"deck-verification"}),
    )
    .await;
    assert_eq!(result["result"]["isError"], false, "{result}");
    // Use the legacy key and a skill absent from the current package to
    // prove that the persisted evidence alone drives historical display.
    {
        let store = app.store.lock().unwrap();
        let attempt = store.get(root).unwrap().unwrap().attempt;
        let hash = "a".repeat(64);
        let kind = format!("instruction:delivery:retired-fixture-skill:{hash}");
        let body = json!({
            "skill":"retired-fixture-skill", "resource":"SKILL.md", "version":1,
            "source":"deck/skills/external/retired-fixture-skill/SKILL.md", "sha256":hash, "bytes":5
        });
        assert_eq!(
            store
                .conn
                .execute(
                    "INSERT INTO session_events(session,task,attempt,kind,body)
             VALUES('coordination-session',?1,?2,?3,?4)",
                    rusqlite::params![root, attempt, kind, body.to_string()],
                )
                .unwrap(),
            1
        );
    }
    drop(stream);
    drop(router);
    drop(retry);
    drop(member);
    drop(lead);
    drop(app);
    let reopened = Store::open(&db, dir.path().to_str().unwrap()).unwrap();
    let app = App::new(
        reopened,
        "127.0.0.1:32123".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    let historical = crate::server::project_workspace(&app).ok().unwrap();
    assert_eq!(historical["receipts"][0]["id"], root);
    assert_eq!(
        historical["receipts"][0]["skillsLoaded"],
        json!([
            {"name":"deck-verification","references":[]},
            {"name":"retired-fixture-skill","references":[]}
        ])
    );
    assert_eq!(historical["tasks"][0]["attempts"][0]["id"], first);
    assert_eq!(
        historical["tasks"][0]["attempts"][0]["skillsLoaded"],
        member_skills
    );
    assert_eq!(historical["tasks"][0]["attempts"][1]["id"], second);
    assert_eq!(
        historical["tasks"][0]["attempts"][1]["skillsLoaded"],
        lead_skills
    );
}

async fn pending(app: &App) -> deck2_shared::Decision {
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let Some(d) = app
                .receipt("coordination-root")
                .unwrap()
                .decisions
                .into_iter()
                .find(|d| d.state == deck2_shared::DecisionState::Pending)
            {
                return d;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}
// The retained transport supplies provenance, never grants. The ordinary
// per-attempt bridge must still cancel pending approvals on grant revocation.
#[tokio::test]
async fn retained_transport_preserves_live_revocation_and_approval_cancellation() {
    let (_dir, app, bridge) = fixture().await;
    let transport = crate::native::transport::Transport::start().await.unwrap();
    transport.bind(&bridge.config);
    transport.arm("thread");
    transport.observe(
        &json!({"method":"turn/started","params":{"threadId":"thread","turn":{"id":"turn"}}}),
    );
    transport.confirm("thread", "turn");
    let send = |call: &str, name: &str, args: Value| {
        transport.observe(&json!({"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"type":"mcpToolCall","id":call,"server":"deck-session","tool":name,"arguments":args}}}));
        reqwest::Client::new().post(transport.config["url"].as_str().unwrap())
            .header("authorization",transport.config["http_headers"]["Authorization"].as_str().unwrap())
            .json(&json!({"jsonrpc":"2.0","id":call,"method":"tools/call","params":{"name":name,"arguments":args,"_meta":{"threadId":"thread","sessionId":"thread","callId":call,"x-codex-turn-metadata":{"thread_id":"thread","session_id":"thread","turn_id":"turn"}}}}))
            .send()
    };
    let initial = send("history", "deck_task_list", json!({})).await.unwrap();
    assert!(initial.status().is_success());
    assert_ne!(
        initial.json::<Value>().await.unwrap()["result"]["isError"],
        true
    );
    let approval = send(
        "approval",
        "deck_approve",
        json!({"tool_name":"fixture","input":{}}),
    );
    tokio::pin!(approval);
    let decision = tokio::select! {
        d = pending(&app) => d,
        _ = &mut approval => panic!("approval completed before a user decision"),
    };
    app.store
        .lock()
        .unwrap()
        .revoke_session_grants("coordination-session")
        .unwrap();
    let response = approval.await.unwrap().json::<Value>().await.unwrap();
    let answer = response["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(answer).unwrap()["behavior"],
        "deny"
    );
    assert_ne!(
        app.receipt("coordination-root")
            .unwrap()
            .decisions
            .iter()
            .find(|d| d.id == decision.id)
            .unwrap()
            .state,
        deck2_shared::DecisionState::Delivered
    );
    assert_eq!(
        send("late", "deck_task_list", json!({}))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    transport.deactivate();
}
#[tokio::test]
async fn waiting_releases_store_and_retrieves_exact_report_without_self_authority() {
    let (_dir, app, bridge) = fixture().await;
    let task = crate::session_tasks::tool(
        &mut app.store.lock().unwrap(),
        "coordination-root",
        "deck_delegate",
        &json!({"agent":"apply-deep","task":"Fixture report"}),
        "wait-delegate",
    )
    .unwrap()["taskId"]
        .as_str()
        .unwrap()
        .to_string();
    let wait_config = bridge.config.clone();
    let id = task.clone();
    let waiting = tokio::spawn(async move {
        call(
            wait_config,
            "deck_task_wait",
            json!({"taskIds":[id],"timeoutSec":1}),
        )
        .await
    });
    tokio::task::yield_now().await;
    {
        let store = app.store.lock().unwrap();
        let mut task = store.task(&task).unwrap();
        let a = &mut task.attempts[0];
        a.phase = Phase::Completed;
        a.report = Some(deck2_shared::TaskReport {
            attempt: a.id.clone(),
            digest: crate::tasks::digest(b"Report"),
            text: "Report".into(),
        });
        store.save_normal_task(&task).unwrap();
    }
    let result = waiting.await.unwrap();
    assert_eq!(result["result"]["isError"], false);
    let report: Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(report["tasks"][0]["result"]["text"], "Report");
    assert_eq!(
        call(
            bridge.config.clone(),
            "deck_task_wait",
            json!({"taskIds":["unknown"],"timeoutSec":0})
        )
        .await["result"]["isError"],
        true
    );
    let approval = tokio::spawn(call(
        bridge.config.clone(),
        "deck_approve",
        json!({"tool_name":"fixture","input":{"path":"one"}}),
    ));
    let d = pending(&app).await;
    let response = deck2_shared::Resolve {
        api: deck2_shared::API,
        command_id: "wrong-revision".into(),
        expected_revision: d.revision + 1,
        response: deck2_shared::DecisionResponse::AllowOnce,
    };
    assert!(app.store.lock().unwrap().resolve(&d.id, &response).is_err());
    app.store
        .lock()
        .unwrap()
        .revoke_session_grants("coordination-session")
        .unwrap();
    let denied = approval.await.unwrap();
    let denied: Value =
        serde_json::from_str(denied["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(denied["behavior"], "deny");
    assert!(!app.receipt("coordination-root").unwrap().decisions[0].grant_consumed);
}
#[tokio::test]
async fn question_relay_answers_never_grant_permissions_and_preserve_duplicate_prompts() {
    let (_dir, app, bridge) = fixture().await;
    let question = |text: &str, multiple: bool| json!({"question":text,"header":"Scope","options":[{"label":"A"},{"label":"B"}],"multiSelect":multiple});
    let approval = tokio::spawn(call(
        bridge.config.clone(),
        "deck_approve",
        json!({"tool_name":"AskUserQuestion","input":{"questions":[question("Scope?",true),question("Scope?",false),question("Scope? (2)",false)]}}),
    ));
    let d = pending(&app).await;
    let mut response = deck2_shared::Resolve {
        api: deck2_shared::API,
        command_id: "question-response".into(),
        expected_revision: d.revision,
        response: deck2_shared::DecisionResponse::AllowOnce,
    };
    assert!(app.store.lock().unwrap().resolve(&d.id, &response).is_err());
    response.response =
        deck2_shared::DecisionResponse::Answers(std::collections::BTreeMap::from([
            ("q1".into(), vec!["A".into(), "B".into()]),
            ("q2".into(), vec!["Other".into()]),
            ("q3".into(), vec!["A".into()]),
        ]));
    app.store.lock().unwrap().resolve(&d.id, &response).unwrap();
    let value = approval.await.unwrap();
    assert_eq!(value["result"]["isError"], false);
    let value: Value =
        serde_json::from_str(value["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(value["behavior"], "allow");
    assert_eq!(value["updatedInput"]["answers"]["Scope?"], "A, B");
    assert_eq!(value["updatedInput"]["answers"]["Scope? (3)"], "Other");
    assert_eq!(value["updatedInput"]["answers"]["Scope? (2)"], "A");
    assert!(!app.receipt("coordination-root").unwrap().decisions[0].grant_consumed);
}
// A wall-clock rollback must not resurrect an already delivered session
// grant. Exercise the real relay, then model its persisted delivery time
// being ahead of the clock used for revocation.
#[tokio::test]
async fn revocation_does_not_reuse_grants_delivered_before_clock_rollback() {
    let (_dir, app, bridge) = fixture().await;
    let approval = tokio::spawn(call(
        bridge.config.clone(),
        "deck_approve",
        json!({"tool_name":"fixture","input":{"path":"one"}}),
    ));
    let d = pending(&app).await;
    {
        let mut store = app.store.lock().unwrap();
        store
            .resolve(
                &d.id,
                &deck2_shared::Resolve {
                    api: deck2_shared::API,
                    command_id: "grant-before-rollback".into(),
                    expected_revision: d.revision,
                    response: deck2_shared::DecisionResponse::AllowSession,
                },
            )
            .unwrap();
    }
    let response = approval.await.unwrap();
    let response: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(response["behavior"], "allow");
    let mut store = app.store.lock().unwrap();
    let mut receipt = store.get("coordination-root").unwrap().unwrap();
    receipt.decisions[0].delivered_ms = Some(crate::now() + 60_000);
    let decision = receipt.decisions[0].clone();
    store.save(&mut receipt).unwrap();
    assert!(
        store.session_grant(&decision).unwrap(),
        "initial session grant was not established"
    );
    store.revoke_session_grants("coordination-session").unwrap();
    assert!(
        !store.session_grant(&decision).unwrap(),
        "revocation reused a grant whose delivery timestamp is ahead of wall time"
    );
    let input=serde_json::from_value(json!({"api":deck2_shared::API,"id":"grant-after-rollback","session":"coordination-session","prompt":"Explicit next input","mode":"session_v1","queue":true})).unwrap();
    store.admit(&input).unwrap();
    let mut next = decision.clone();
    next.command = "grant-after-rollback".into();
    assert!(
        !store.session_grant(&next).unwrap(),
        "freshly admitted authority reused a grant from before revocation"
    );
}
#[tokio::test]
async fn relay_response_is_bound_to_request_turn_and_revoked_credentials() {
    let (_dir, app, bridge) = fixture().await;
    let approval = tokio::spawn(call(
        bridge.config.clone(),
        "deck_approve",
        json!({"tool_name":"fixture","input":{"path":"one"}}),
    ));
    let d = pending(&app).await;
    let response = deck2_shared::Resolve {
        api: deck2_shared::API,
        command_id: "correct-response".into(),
        expected_revision: d.revision,
        response: deck2_shared::DecisionResponse::AllowOnce,
    };
    {
        let mut store = app.store.lock().unwrap();
        store.resolve(&d.id, &response).unwrap();
        let mut r = store.get("coordination-root").unwrap().unwrap();
        r.turn = Some("changed-turn".into());
        store.save(&mut r).unwrap();
    }
    assert_eq!(approval.await.unwrap()["result"]["isError"], true);
    app.change("coordination-root", |r| r.cancel_requested = true)
        .unwrap();
    let response = reqwest::Client::new()
        .post(bridge.config["url"].as_str().unwrap())
        .header(
            "authorization",
            bridge.config["http_headers"]["Authorization"]
                .as_str()
                .unwrap(),
        )
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}
#[tokio::test]
async fn credentials_are_attempt_scoped_and_revoked_at_settlement() {
    let d = tempfile::tempdir().unwrap();
    let app = App::new(
        Store::open_memory(d.path().to_str().unwrap()).unwrap(),
        "127.0.0.1:32123".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    let c=serde_json::from_value(json!({"api":deck2_shared::API,"id":"session-mcp-test","title":"Session","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
    app.store.lock().unwrap().create_session(&c).unwrap();
    let submit=serde_json::from_value(json!({"api":deck2_shared::API,"id":"command-mcp-test","session":"session-mcp-test","mode":"session_v1","prompt":"Inspect"})).unwrap();
    app.store.lock().unwrap().admit(&submit).unwrap();
    let one = Bridge::start(&app, "command-mcp-test").await.unwrap();

    let client = reqwest::Client::new();
    let call = |spec: &Value, token: String, name: &str| {
        client
            .post(spec["url"].as_str().unwrap())
            .header("authorization", token)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":name}))
            .send()
    };
    let token = one.config["http_headers"]["Authorization"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        call(&one.config, token.clone(), "tools/list")
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let two = Bridge::start(&app, "command-mcp-test").await.unwrap();
    assert_eq!(
        call(&one.config, token.clone(), "tools/list")
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&two.config, token.clone(), "tools/list")
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let mut codebase = two.config.clone();
    codebase["url"] = json!(
        codebase["url"]
            .as_str()
            .unwrap()
            .replace("/mcp", "/codebase")
    );
    assert_eq!(
        call(&codebase, token.clone(), "tools/list")
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let current = two.config["http_headers"]["Authorization"]
        .as_str()
        .unwrap()
        .to_string();
    let unavailable = call(&codebase, current.clone(), "tools/list")
        .await
        .unwrap();
    assert_eq!(unavailable.status(), StatusCode::OK);
    let reply = unavailable.json::<Value>().await.unwrap();
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["error"]["code"], -32000);

    let unknown_tool = call(&two.config, current.clone(), "tools/call")
        .await
        .unwrap();
    assert_eq!(unknown_tool.status(), StatusCode::OK);
    let reply = unknown_tool.json::<Value>().await.unwrap();
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["error"]["code"], -32601);
    app.change("command-mcp-test", |r| r.phase = Phase::Completed)
        .unwrap();
    assert_eq!(
        call(&codebase, current, "tools/list")
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&one.config, token, "tools/list")
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
}
#[tokio::test]
async fn bash_cannot_bypass_the_native_adapter_through_generic_relay() {
    let (_dir, app, bridge) = fixture().await;
    let response = call(
        bridge.config.clone(),
        "deck_approve",
        json!({
            "tool_name":"Bash","input":{"command":"git status","dangerouslyDisableSandbox":true},
        }),
    )
    .await;
    assert_eq!(response["result"]["isError"], true);
    assert!(
        app.receipt("coordination-root")
            .unwrap()
            .decisions
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_native_requests_share_the_receipt_limit() {
    const LIMIT: usize = 64;
    const REQUESTS: usize = LIMIT + 4;
    let (_dir, app, bridge) = fixture().await;
    let root = app.receipt("coordination-root").unwrap();
    let start = std::sync::Arc::new(tokio::sync::Barrier::new(REQUESTS));
    let requests: Vec<_> = (0..REQUESTS)
        .map(|i| {
            let value = json!({"id":i,"method":"item/commandExecution/requestApproval",
                "params":{"threadId":"thread","turnId":"turn","itemId":format!("item-{i}"),"command":"fixture"}});
            // All native callers can prepare from a receipt read before any inserts.
            let decision = crate::codex_protocol::native_decision(
                &root,
                &root.generation,
                "thread",
                "turn",
                &value,
            )
            .unwrap();
            let (app, start) = (app.clone(), start.clone());
            tokio::spawn(async move {
                start.wait().await;
                crate::codex_protocol::record_decision(&app, decision).unwrap()
            })
        })
        .collect();
    let mut outcomes = Vec::new();
    for request in requests {
        outcomes.push(request.await.unwrap());
    }
    let reviewed = app.receipt(&root.id).unwrap().decisions;
    assert_eq!(
        reviewed.len(),
        LIMIT,
        "in-flight requests recorded on the receipt"
    );
    for (i, denial) in outcomes.into_iter().enumerate() {
        let item = format!("item-{i}");
        let recorded = reviewed.iter().any(|d| d.item == item);
        match denial {
            None => assert!(recorded, "request {i} has neither a decision nor a denial"),
            Some(reason) => {
                assert!(!recorded);
                assert!(reason.contains("in-flight permission requests"));
            }
        }
    }

    let args = json!({"tool_name":"mcp__foreign__lookup","input":{},"tool_use_id":"next"});
    let relay = || bridge.approve_claude_mcp(&app, &args, None);
    let budget = std::time::Duration::from_secs(2);
    let denial = tokio::time::timeout(budget, relay())
        .await
        .unwrap()
        .unwrap_err();
    assert!(denial.contains("in-flight permission requests"));

    app.change(&root.id, |r| {
        r.decisions[0].state = deck2_shared::DecisionState::Invalidated;
    })
    .unwrap();
    let reply = relay();
    let review = async {
        loop {
            if let Some(d) = app.receipt(&root.id).unwrap().decisions.get(LIMIT) {
                app.store
                    .lock()
                    .unwrap()
                    .resolve(
                        &d.id,
                        &deck2_shared::Resolve {
                            api: deck2_shared::API,
                            command_id: uuid::Uuid::new_v4().to_string(),
                            expected_revision: d.revision,
                            response: deck2_shared::DecisionResponse::AllowOnce,
                        },
                    )
                    .unwrap();
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    let (reply, ()) = tokio::time::timeout(budget, async { tokio::join!(reply, review) })
        .await
        .expect("a settled request must free a slot for the relay");
    assert_eq!(reply, Ok(()));
}

// Protects "Any" for every Claude Bash use (user decision) on the real relay
// path. Oracle: a reviewed unclassifiable command carries a session scope
// with Any; visible protected Git carries none and needs a fresh decision.
// Fails if the relay drops the material a scope is built from.
#[tokio::test]
async fn claude_bash_review_offers_any_except_for_visible_protected_git() {
    let (_dir, app, bridge) = fixture().await;
    let project = {
        let mut s = app.store.lock().unwrap();
        s.select_project_folder_with_trust(&app.project, true)
            .unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        s.execution_project(&r.session).unwrap()
    };
    let ordinary = json!({"tool_name":"Bash","input":{"command":"curl https://fixture.invalid"},"tool_use_id":"ordinary"});
    assert!(
        bridge
            .approve_claude_bash(&app, &project, &ordinary)
            .await
            .is_ok()
    );
    assert!(
        app.receipt("coordination-root")
            .unwrap()
            .decisions
            .is_empty()
    );
    for (n, (command, any)) in [
        ("printf '%s' 'git reset --hard'", false),
        ("echo ready >> notes.md", true),
        ("printf '%s' 'git reset --hard'", false),
        ("git stash", false),
    ]
    .into_iter()
    .enumerate()
    {
        let args = json!({"tool_name":"Bash","input":{"command":command},"tool_use_id":format!("bash-{n}")});
        let review = async {
            let d = pending(&app).await;
            let view = crate::execution_view::decision(&d);
            let option = d
                .native
                .as_ref()
                .unwrap()
                .permission
                .as_ref()
                .and_then(|p| p.options.iter().find(|o| o.kind == "bash_any"));
            assert_eq!(option.is_some(), any, "{command}: {view}");
            if !any {
                assert_eq!(view["responses"], json!(["allow_once", "deny"]));
            }
            let response = if any {
                deck2_shared::DecisionResponse::AllowSession
            } else {
                deck2_shared::DecisionResponse::Deny
            };
            app.store
                .lock()
                .unwrap()
                .resolve_scope(
                    &d.id,
                    &deck2_shared::Resolve {
                        api: deck2_shared::API,
                        command_id: format!("bash-scope-{n}"),
                        expected_revision: d.revision,
                        response,
                    },
                    option.map(|o| o.id.as_str()),
                )
                .unwrap();
        };
        let approval = bridge.approve_claude_bash(&app, &project, &args);
        tokio::pin!(approval);
        tokio::select! {
            result = &mut approval => {
                panic!("Bash returned before the request could be reviewed: {result:?}");
            }
            () = review => {}
        }
        assert_eq!(approval.await.is_ok(), any);
    }
}

#[tokio::test]
async fn quality_regression_user_mcp_public_name_reaches_review() {
    let (_dir, app, bridge) = fixture().await;
    let args = json!({
        "tool_name":"mcp__fixture__secret_status", "input":{"clientSecret":"FIXTURE_SENTINEL"},
        "tool_use_id":"public-name",
    });
    let approval = bridge.approve_claude_mcp(&app, &args, None);
    tokio::pin!(approval);
    let decision = tokio::select! {
        result = &mut approval => panic!("MCP returned before review: {result:?}"),
        decision = pending(&app) => decision,
    };
    let view = crate::execution_view::decision(&decision);
    assert_eq!(view["details"]["tool"], "mcp__fixture__secret_status");
    assert!(!view.to_string().contains("FIXTURE_SENTINEL"));
    app.store
        .lock()
        .unwrap()
        .resolve(
            &decision.id,
            &deck2_shared::Resolve {
                api: deck2_shared::API,
                command_id: "deny-public-mcp-fixture".into(),
                expected_revision: decision.revision,
                response: deck2_shared::DecisionResponse::Deny,
            },
        )
        .unwrap();
    assert!(approval.await.is_err());
}

// Real authenticated relay requests may overlap. Delivered explicit consent
// releases a matching pending request, while nested material IDs remain bound.
#[tokio::test]
async fn external_path_history_survives_reopen_without_relay_authority() {
    let (dir, app, bridge) = fixture().await;
    let input = json!({"path":"/tmp/fixture","kind":"file","access":"read"});
    let args = json!({"tool_name":"view_file","input":input,"tool_use_id":"old"});
    let call = tokio::spawn(call(bridge.config.clone(), "deck_approve", args));
    let d = pending(&app).await;
    app.store.lock().unwrap().resolve(&d.id, &deck2_shared::Resolve {
        api: deck2_shared::API,
        command_id: "fixture-grant".into(),
        expected_revision: d.revision,
        response: deck2_shared::DecisionResponse::AllowSession,
    }).unwrap();
    call.await.unwrap();

    let copy = dir.path().join("history.db");
    {
        let mut store = app.store.lock().unwrap();
        let mut r = store.get(&d.command).unwrap().unwrap();
        let native = r.decisions[0].native.as_mut().unwrap();
        let target = json!({"path":input["path"],"kind":"file","access":"read","device":1,"inode":2});
        native.identity = Some(format!("external-path-v1:{target}"));
        native.permission.as_mut().unwrap().material = json!({"category":"external_path","target":target});
        store.save(&mut r).unwrap();
        store.conn.execute("VACUUM INTO ?1", [copy.to_str().unwrap()]).unwrap();
    }
    let reopened = Store::open(&copy, &app.project).unwrap();
    let r = reopened.get(&d.command).unwrap().unwrap();
    assert_eq!(r.decisions.len(), 1);
    let old = &r.decisions[0];
    assert_eq!(old.id, d.id);
    assert!(old.delivered_ms.is_some());
    assert!(!reopened.permission_current(old).unwrap());
    assert!(reopened.permission_scope(old).unwrap().is_none());
    assert!(reopened.grant_source(&d).unwrap().is_none());
    let mut unbound = old.clone();
    unbound.native.as_mut().unwrap().permission = None;
    assert!(!reopened.permission_current(&unbound).unwrap());
}

#[tokio::test]
async fn general_relay_scope_reuses_delivered_consent_with_truthful_provenance() {
    let (_dir, app, bridge) = fixture().await;
    let args = json!({"tool_name":"fixture-effect","input":{"resource_id":"one","action":"read"},"tool_use_id":"first"});
    let first = tokio::spawn(call(bridge.config.clone(), "deck_approve", args.clone()));
    let d = pending(&app).await;
    let mut next = args.clone();
    next["tool_use_id"] = json!("second");
    let second = tokio::spawn(call(bridge.config.clone(), "deck_approve", next));
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if app.receipt("coordination-root").unwrap().decisions.len() == 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    app.store
        .lock()
        .unwrap()
        .resolve(
            &d.id,
            &deck2_shared::Resolve {
                api: deck2_shared::API,
                command_id: "relay-explicit-session".into(),
                expected_revision: 1,
                response: deck2_shared::DecisionResponse::AllowSession,
            },
        )
        .unwrap();
    for running in [first, second] {
        let response = tokio::time::timeout(std::time::Duration::from_secs(3), running)
            .await
            .unwrap()
            .unwrap();
        let body: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(body["behavior"], "allow");
    }
    let r = app.receipt("coordination-root").unwrap();
    assert_eq!(
        r.decisions[0]
            .native
            .as_ref()
            .unwrap()
            .resolution_provenance,
        Some(deck2_shared::PermissionProvenance::User)
    );
    assert_eq!(
        r.decisions[1]
            .native
            .as_ref()
            .unwrap()
            .resolution_provenance,
        Some(deck2_shared::PermissionProvenance::ReusedGrant {
            source_decision: d.id
        })
    );
    for n in 2..65 {
        let mut reused = args.clone();
        reused["tool_use_id"] = json!(format!("reused-{n}"));
        let response = call(bridge.config.clone(), "deck_approve", reused).await;
        let body: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap_or_else(|_| panic!("Reuse {n} did not receive a decision: {response}"));
        assert_eq!(body["behavior"], "allow", "reuse {n}: {response}");
    }
    let mut changed = args;
    changed["input"]["resource_id"] = json!("two");
    let third = tokio::spawn(call(bridge.config.clone(), "deck_approve", changed));
    let pending = pending(&app).await;
    app.store
        .lock()
        .unwrap()
        .resolve(
            &pending.id,
            &deck2_shared::Resolve {
                api: deck2_shared::API,
                command_id: "relay-changed-resource-denied".into(),
                expected_revision: 1,
                response: deck2_shared::DecisionResponse::Deny,
            },
        )
        .unwrap();
    let response = third.await.unwrap();
    let body: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["behavior"], "deny");
}

// Protects authenticated member reads. Ordinary project text is visible, while
// state, links, unrelated targets and access after revocation must fail.
#[tokio::test]
async fn member_inspection_binds_project_and_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let state = root.join("custom-state");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(state.join("launcher.json"), "private").unwrap();
    let mut store = Store::open(&state.join("host.db"), root.to_str().unwrap()).unwrap();
    store.set_trust(root.to_str().unwrap(), true).unwrap();
    let (_dir, app, lead) = fixture_with_store(dir, store).await;
    let (task, attempt) = {
        let mut store = app.store.lock().unwrap();
        let request = crate::session_tasks::tool(
            &mut store, "coordination-root", "deck_delegate",
            &json!({"agent":"apply-deep","task":"Inspect this folder"}), "inspect-member",
        ).unwrap();
        let task = store.task(request["taskId"].as_str().unwrap()).unwrap();
        (task.id, task.attempts[0].id.clone())
    };
    let member = Bridge::start_member(&app, &task, &attempt).await.unwrap();
    std::fs::write(root.join("source file"), "one\ntwo\n").unwrap();
    std::os::unix::fs::symlink("source file", root.join("link")).unwrap();
    // Ordinary project evidence must not require shell access or a runner-specific grant.
    assert!(member.inventory().as_array().unwrap().iter().any(|t| t["name"] == "deck_git_inspect"));
    assert!(!lead.inventory().as_array().unwrap().iter().any(|t| t["name"] == "deck_git_inspect"));
    let name = "deck_project_inspect";
    let query = json!({"command":"grep","path":"source file","pattern":"two"});
    let inspect = |args| call(member.config.clone(), name, args);
    // Equivalent project paths must not force members to fall back to a shell.
    for path in ["./source file".to_owned(), root.join("source file").display().to_string()] {
        let response = inspect(json!({"command":"cat","path":path})).await;
        assert_eq!(share_result(&response)["lines"][0]["text"], "one");
    }
    let found = inspect(query.clone()).await;
    assert_eq!(share_result(&found)["lines"][0], json!({"line":2,"text":"two"}));
    let listed = share_result(&inspect(json!({"command":"ls","path":"."})).await);
    assert!(listed["entries"].as_array().unwrap().contains(&json!("source file")));
    assert!(!listed["entries"].as_array().unwrap().contains(&json!("link")));
    assert!(!listed["entries"].as_array().unwrap().contains(&json!("custom-state")));
    for args in [
        json!({"command":"cat","path":root.join("custom-state/launcher.json")}),
        json!({"command":"cat","path":root.join("../source file")}),
        json!({"command":"cat","path":root.join("link")}),
        json!({"command":"cat","path":"./.env"}),
        json!({"command":"cat","path":"custom-state/launcher.json"}),
        json!({"command":"ls","path":"custom-state"}),
        json!({"command":"cat","path":"../source file"}),
        json!({"command":"cat","path":"link"}),
        json!({"command":"cat","path":".env"}),
        json!({"command":"bash","path":"source file"}),
        json!({"command":"cat","path":"source file","exec":true}),
    ] {
        assert_eq!(inspect(args).await["result"]["isError"], true);
    }
    assert!(call(lead.config.clone(), name, query.clone()).await.get("error").is_some());
    app.store.lock().unwrap().set_trust(root.to_str().unwrap(), false).unwrap();
    let git_revoked = call(member.config.clone(), "deck_git_inspect", json!({})).await;
    assert!(git_revoked.get("error").is_some() || git_revoked["result"]["isError"] == true);
    let revoked = inspect(query).await;
    assert!(revoked.get("error").is_some() || revoked["result"]["isError"] == true);
}
