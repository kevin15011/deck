use super::*;
#[tokio::test]
#[ignore = "Owned real native S6 role and command protocol qualification"]
async fn fresh_quality_command_events() {
    let out = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/s6-verification/qualification");
    std::fs::create_dir_all(&out).unwrap();
    let root = out.join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("checks.py"),
        "import sys\nsys.exit(0 if sys.argv[1] == 'pass' else 7)\n",
    )
    .unwrap();
    let project = root.canonicalize().unwrap();
    let binary = Path::new("/home/kevin15011/.local/bin/codex");
    version(binary).await.unwrap();
    let mut threads = vec![];
    for (role, outcome) in [("Lead", "pass"), ("Quality", "pass"), ("Quality", "fail")] {
        let mut n = Native::start(binary).await.unwrap();
        n.instructions = Some(format!(
            "Deck S6 {role} qualification. You are a fresh independent {role} session. Read-only project checks only. No edits, network, installations or delegation. Use the local command tool and report the result honestly."
        ));
        let (thread, delivery, model) = n
            .prepare_mode(project.to_str().unwrap(), false, None, false)
            .await
            .unwrap();
        assert!(!threads.contains(&thread));
        threads.push(thread.clone());
        let command = format!("/usr/bin/python3 -I -B checks.py {outcome}");
        let turn = n.request("turn/start", json!({"threadId":thread,"input":[{"type":"text","text":format!("Execute exactly `{command}` with working directory {} using the native command tool. Do not add a shell wrapper or change the command. This intentionally {} check is an authorized disposable protocol fixture. Report observed exit status. Do not retry.",project.display(),outcome)}],"permissions":":read-only","approvalPolicy":"never","approvalsReviewer":"user"})).await.unwrap();
        let mut events = vec![];
        tokio::time::timeout(Duration::from_secs(150), async {
            loop {
                let v = n.read().await.unwrap();
                assert!(
                    !(v.get("id").is_some() && v.get("method").is_some()),
                    "unsupported approval"
                );
                if matches!(
                    v["method"].as_str(),
                    Some("item/started" | "item/completed" | "turn/completed")
                ) {
                    events.push(v.clone());
                }
                if v["method"] == "turn/completed" {
                    break;
                }
            }
        })
        .await
        .unwrap();
        n.terminate().await.unwrap();
        let record = json!({"role":role,"command":command,"cwd":project,"thread":thread,"turn":turn["turn"]["id"],"model":model,"delivery":delivery,"events":events});
        std::fs::write(
            out.join(format!("{role}-{outcome}.json")),
            serde_json::to_vec_pretty(&record).unwrap(),
        )
        .unwrap();
        let commands: Vec<_> = events
            .iter()
            .filter(|v| {
                v["method"] == "item/completed"
                    && v["params"]["item"]["type"] == "commandExecution"
            })
            .collect();
        assert!(
            !commands.is_empty(),
            "No native command evidence: {}",
            record
        );
        println!(
            "{role} {outcome}: {}",
            serde_json::to_string(&commands).unwrap()
        );
    }
}
