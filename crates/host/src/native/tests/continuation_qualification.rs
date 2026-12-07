use super::*;
async fn answer(n: &mut Native, thread: &str, prompt: &str) -> String {
    n.request("turn/start",json!({"threadId":thread,"input":[{"type":"text","text":prompt}],"permissions":":read-only","approvalPolicy":"never","approvalsReviewer":"user"})).await.unwrap();
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let v = n.read().await.unwrap();
            assert!(
                !(v.get("id").is_some() && v.get("method").is_some()),
                "unexpected approval"
            );
            if v["method"] == "item/agentMessage/delta" {
                out.push_str(v["params"]["delta"].as_str().unwrap());
            }
            if v["method"] == "turn/completed" {
                assert_eq!(v["params"]["turn"]["status"], "completed");
                break;
            }
        }
    })
    .await
    .unwrap();
    out
}
#[tokio::test]
#[ignore = "Opt-in real owned native fixture; uses native authentication"]
async fn real_continuation() {
    let binary = Path::new("/home/kevin15011/.local/bin/codex");
    version(binary).await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let project = root.path().to_str().unwrap();
    let mut n = Native::start(binary).await.unwrap();
    let (thread, _, _) = n.prepare_mode(project, false, None, true).await.unwrap();
    let first=answer(&mut n,&thread,"Remember this conversation token: copper-otter-7319. Reply only remembered. Do not use tools.").await;
    assert!(first.to_lowercase().contains("remember"));
    drop(n);
    let mut n = Native::start(binary).await.unwrap();
    let (resumed, _, _) = n
        .prepare_mode(project, false, Some(&thread), true)
        .await
        .unwrap();
    assert_eq!(thread, resumed);
    let text=answer(&mut n,&thread,"What exact conversation token did I ask you to remember? Reply only with the token. Do not use tools.").await;
    assert!(text.contains("copper-otter-7319"), "{text}");
    assert!(n.request("turn/steer",json!({"threadId":thread,"expectedTurnId":"not-the-current-turn","clientUserMessageId":"deck2-owned-steer-probe","input":[{"type":"text","text":"Do not execute; invalid turn probe"}]})).await.is_err());
    drop(n);
    let mut n = Native::start(binary).await.unwrap();
    assert!(
        n.prepare_mode(
            project,
            false,
            Some(&uuid::Uuid::new_v4().to_string()),
            true
        )
        .await
        .is_err()
    );
    println!(
        "qualified Codex 0.166.0 cross-process owned resume: context, effective read-only/never/user, disabled MCP inventory; wrong-turn steering rejected; missing context rejected without fallback"
    );
}
