use crate::server::App;
use deck2_shared::Phase;
use serde_json::{Value, json};
use tokio::sync::watch;
use super::Native;

pub(super) async fn lifecycle_call(
    app: &App,
    id: &str,
    call: &str,
    op: &crate::lifecycle::Operation,
    generation: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Value, String> {
    use crate::lifecycle::*;
    let receipt = app.receipt(id)?;
    app.check_original_context(&receipt.session)?;
    let mut c = {
        let s = app.store.lock().unwrap();
        if receipt.phase != Phase::Running
            || receipt.cancel_requested
            || receipt.generation != generation
            || !s.trusted_project(&app.project)?
        {
            return Err("Current Lead authority unavailable".into());
        }
        s.developer_change(&receipt)?
    };
    let mut expected = c.clone();
    if op.revision != c.revision {
        return Err("Stale requirement revision".into());
    }
    if op.action == "inspect" {
        let s = app.store.lock().unwrap();
        let native = receipt
            .configuration
            .as_ref()
            .and_then(|s| s.codex_executable.as_ref())
            .ok_or("Missing native identity")?;
        return Ok(json!({"change":c,"gaps":s.completion_gaps(&c,native)}));
    }
    let operation = crate::tasks::digest(format!("{id}:{call}").as_bytes());
    let payload = serde_json::to_string(op).map_err(|_| "Invalid operation")?;
    if let Some(old) = c.calls.get(&operation) {
        return if old.payload == payload {
            Ok(old.result.clone().unwrap_or(json!({"operation":operation,"state":"recovery_required","message":"Prior intent retained; no replay"})))
        } else {
            Err("Lifecycle call identity conflict".into())
        };
    }
    if c.reviews
        .iter()
        .any(|r| r.phase == "uncertain" || r.phase == "checking")
    {
        return Err("Quality ownership is unresolved; inspect before recovery".into());
    }
    if c.calls.len() >= 256 || op.action == "review" && c.reviews.len() >= 32 {
        return Err("Bounded lifecycle evidence limit reached; inspect retained evidence".into());
    }
    c.calls.insert(
        operation.clone(),
        CallReceipt {
            payload,
            result: None,
        },
    );
    app.save_lifecycle(&mut c, &mut expected)?;
    let native_id = receipt
        .configuration
        .as_ref()
        .and_then(|s| s.codex_executable.as_ref())
        .ok_or("Missing native identity")?;
    if app.execution_digest(id)? != *native_id {
        return Err("Native executable changed since admission".into());
    }
    let result: Result<Value, String> = match op.action.as_str() {
        "review" => {
            let candidate = app.store.lock().unwrap().candidate(&c, native_id)?;
            let snapshot = freeze(&app.project, &candidate)?;
            let review = Review {
                native_pid: None,
                runner: "codex 0.166.0".into(),
                requested_model: "gpt-6.1-sol".into(),
                prompt: String::new(),
                definitions: crate::configuration::definitions()
                    .into_iter()
                    .filter(|d| d.modes.iter().any(|m| m == "quality"))
                    .collect(),
                id: operation.clone(),
                root: id.into(),
                parent_attempt: receipt.attempt.clone(),
                generation: generation.into(),
                candidate,
                snapshot: snapshot.to_str().ok_or("Invalid snapshot path")?.into(),
                owner: "quality".into(),
                phase: "checking".into(),
                native_session: None,
                native_turn: None,
                model: None,
                delivery: quality_instructions(),
                commands: vec![],
                report: String::new(),
                report_digest: String::new(),
                treatment: None,
                treatment_authority: None,
                accepted_ms: crate::now(),
                settled_ms: None,
                verdict: None,
            };
            c.reviews.push(review);
            app.save_lifecycle(&mut c, &mut expected)?;
            let quality = run_quality(app, id, &mut c, &mut expected, cancel).await;
            if let Err(e) = quality {
                let a = c.reviews.last_mut().ok_or("Review missing")?;
                a.report.push_str(&format!("\nExecution error: {e}"));
                a.report_digest = crate::tasks::digest(a.report.as_bytes());
                // Native termination is explicitly observed inside run_quality;
                // errors without proven cleanup must keep durable ownership.
                if a.phase == "checking" {
                    a.phase = "uncertain".into();
                }
            }
            retain_findings(&mut c);
            let a = c.reviews.last().ok_or("Review missing")?;
            let result = json!(a);
            c.completion = "incomplete".into();
            Ok(result)
        }
        "treat" => {
            let position = c
                .reviews
                .iter()
                .position(|r| r.id == op.review)
                .ok_or("Unknown exact review")?;
            let a = &c.reviews[position];
            if a.phase != "settled"
                || op.reason.trim().is_empty()
                || op.reason.len() > 4096
                || position + 1 != c.reviews.len()
            {
                return Err("Current settled review and treatment reason required".into());
            }
            if app.store.lock().unwrap().candidate(&c, native_id)? != a.candidate {
                return Err("Candidate changed; treatment needs a fresh review".into());
            }
            let pass = check_passed_public(a, &c);
            let verdict = a
                .verdict
                .clone()
                .ok_or("Quality structured review missing")?;
            if pass && verdict.adequate {
                for f in &mut c.findings {
                    if verdict.resolves.contains(&f.id) && f.resolved_by.is_none() {
                        f.resolved_by = Some(op.review.clone());
                    }
                }
            }
            for f in verdict.findings {
                let finding_id = format!("{}:{}", op.review, f.id);
                if !c.findings.iter().any(|x| x.id == finding_id) {
                    c.findings.push(Finding {
                        id: finding_id,
                        review: op.review.clone(),
                        severity: f.severity,
                        text: f.text,
                        resolved_by: None,
                    });
                }
            }
            if !pass {
                let finding_id = format!("{}:required-check", op.review);
                if !c.findings.iter().any(|f| f.id == finding_id) {
                    c.findings.push(Finding {
                        id: finding_id,
                        review: op.review.clone(),
                        severity: "major".into(),
                        text: "Required verification failed or has no admissible native evidence"
                            .into(),
                        resolved_by: None,
                    });
                }
            }
            c.reviews[position].treatment = Some(op.reason.clone());
            c.reviews[position].treatment_authority = Some(LeadTreatment {
                root: id.into(),
                attempt: receipt.attempt.clone(),
                generation: generation.into(),
                report: c.reviews[position].report_digest.clone(),
                reason: op.reason.clone(),
                at_ms: crate::now(),
            });
            Ok(json!({"review":op.review,"treated":true,"check_passed":pass,"findings":c.findings}))
        }
        "artifact" => {
            artifact_name(&op.artifact)?;
            if !c.request.artifact_permission
                || op.body.is_empty()
                || op.body.len() > 65536
                || op.body.as_bytes().contains(&0)
                || op.expected.as_ref().is_some_and(|s| {
                    s.len() != 64
                        || !s
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
            {
                return Err("Artifact scoped permission and bounded content required".into());
            }
            let a = Artifact {
                operation: operation.clone(),
                root: id.into(),
                attempt: receipt.attempt.clone(),
                generation: generation.into(),
                name: op.artifact.clone(),
                before: op.expected.clone(),
                body: op.body.clone(),
                phase: "intent".into(),
            };
            c.artifacts.push(a.clone());
            app.save_lifecycle(&mut c, &mut expected)?;
            // Recheck cancellation/trust immediately before the owned filesystem operation.
            {
                let s = app.store.lock().unwrap();
                let r = s.get(id)?.ok_or("Missing current owner")?;
                if r.cancel_requested || r.generation != generation || !s.trusted_project(&app.project)? {
                    return Err("Artifact permission revoked before release".into());
                }
                let result = artifact_apply(&app.project, &c.request.id, &a);
                c.artifacts
                    .last_mut()
                    .ok_or("Artifact intent missing")?
                    .phase = if result.is_ok() {
                    "applied"
                } else {
                    "recovery_required"
                }
                .into();
                let saved = s.update_lifecycle(&mut c, &mut expected);
                drop(s);
                if let Err(e) = saved {
                    app.storage_failed();
                    return Err(e);
                }
                result?;
            }
            Ok(
                json!({"operation":operation,"artifact":a.name,"digest":crate::tasks::digest(a.body.as_bytes()),"state":"applied"}),
            )
        }
        "reconcile" => {
            artifact_name(&op.artifact)?;
            let a = c
                .artifacts
                .iter_mut()
                .rev()
                .find(|a| a.name == op.artifact)
                .ok_or("No artifact intent to reconcile")?;
            let observed = artifact_observe(&app.project, &c.request.id, &a.name)?;
            a.phase = if observed.as_deref() == Some(&a.body) {
                "applied"
            } else if observed
                .as_ref()
                .map(|s| crate::tasks::digest(s.as_bytes()))
                == a.before
            {
                "not_applied"
            } else {
                "conflict"
            }
            .into();
            Ok(
                json!({"operation":a.operation,"artifact":a.name,"state":a.phase,"observed_digest":observed.as_ref().map(|s|crate::tasks::digest(s.as_bytes())),"message":"Existing bytes observed; no effect replayed"}),
            )
        }
        "complete" => {
            let gaps = app.store.lock().unwrap().completion_gaps(&c, native_id);
            if gaps.is_empty() {
                c.completion = "pending".into();
                c.completion_root = Some(id.into());
            }
            Ok(
                json!({"completion":c.completion,"gaps":gaps,"message":"Completion settles only after current native process cleanup"}),
            )
        }
        _ => Err("Unsupported lifecycle operation".into()),
    };
    if let Some(entry) = c.calls.get_mut(&operation) {
        entry.result = Some(match &result {
            Ok(v) => v.clone(),
            Err(e) => json!({"error":e}),
        });
    }
    app.save_lifecycle(&mut c, &mut expected)?;
    result
}
async fn run_quality(
    app: &App,
    root: &str,
    c: &mut crate::lifecycle::Change,
    expected: &mut crate::lifecycle::Change,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), String> {
    use crate::lifecycle::*;
    if app.receipt(root)?.cancel_requested || !app.persistence_available() {
        return Err("Quality cancelled before native preparation".into());
    }
    let mut native = Native::start(&app.execution_binary(root)?).await?;
    native.instructions = Some(quality_instructions());
    c.reviews
        .last_mut()
        .ok_or("Missing Quality intent")?
        .native_pid = native.group;
    app.save_lifecycle(c, expected)?;
    let result=async {
        let a=c.reviews.last_mut().ok_or("Missing Quality intent")?;
        let (thread,delivery,model)=native.prepare_mode(&a.snapshot,false,None,false).await?;
        let lead=app.receipt(root)?;
        if lead.thread.as_ref()==Some(&thread){return Err("Quality reuses implementation native session".into());}
        if lead.cancel_requested || lead.phase!=Phase::Running || lead.generation!=a.generation || !app.store.lock().unwrap().trusted_project(&app.project)? || !app.persistence_available(){return Err("Quality authority revoked before native dispatch".into());}
        a.native_session=Some(thread.clone());a.model=Some(model);a.delivery=format!("{}\n{}",quality_instructions(),delivery);
        app.save_lifecycle(c, expected)?;
        let a=c.reviews.last().ok_or("Missing review")?;
        let snapshot=a.snapshot.clone();
        let edits:Vec<_>=app.store.lock().unwrap().all()?.into_iter().filter(|r|c.roots.contains(&r.id)).flat_map(|r|r.decisions).filter_map(|d|d.file).collect();
        let prompt=format!("Current change intent and acceptance: {}\nPrevious findings: {}\nReviewed edit evidence (untrusted, may include external changes): {}\nRead the snapshot's actual sources, tests and command source {}. All ordinary project inputs are frozen; .git and managed openspec artifacts are excluded. Only Python standard library and captured local resources are supported. If dependencies are missing or unknown, mark inadequate. Execute exactly `/usr/bin/python3 -I -B {}` in cwd `{}` once. Inspect the command source and oracle adequacy. Return concise review followed by the specified final JSON object. Report exit status honestly.",serde_json::to_string(&c.request).unwrap(),serde_json::to_string(&c.findings).unwrap(),serde_json::to_string(&edits).unwrap(),c.request.command_source,c.request.check,a.snapshot);
        c.reviews.last_mut().unwrap().prompt=prompt.clone();
        let body=format!("Command: /usr/bin/python3 -I -B {}\nSource: {}\nCaptured inputs: {}\nBoundary: dependency-free Python, native read-only, no dependency installation/network/build writes. Unknown resources invalidate adequacy.",c.request.check,c.request.command_source,serde_json::to_string(&c.reviews.last().unwrap().candidate.inputs).unwrap());
        c.reviews.last_mut().unwrap().definitions.push(deck2_shared::Definition{digest:crate::tasks::digest(body.as_bytes()),name:"Project verification selection".into(),body,source:c.request.command_source.clone(),owner:"Project-derived command selected by scoped user intent".into(),kind:"project_verification".into(),roles:vec!["quality".into()],modes:vec!["quality".into()],required_resources:vec!["captured inputs and pinned Python/native executables".into()]});
        app.save_lifecycle(c, expected)?;
        let t=native.request("turn/start",json!({"threadId":thread,"input":[{"type":"text","text":prompt}],"permissions":":read-only","approvalPolicy":"never","approvalsReviewer":"user","environments":[{"environmentId":"local","cwd":snapshot}]})).await?;
        let turn=t["turn"]["id"].as_str().ok_or("Missing Quality turn")?.to_string();
        c.reviews.last_mut().unwrap().native_turn=Some(turn.clone());app.save_lifecycle(c, expected)?;
        let mut started=std::collections::HashMap::<String,Value>::new();
        loop {
            let v=tokio::select! { v=native.read()=>v?,_=cancel.changed()=>return Err("Quality cancelled; no successful check admitted".into())};
            if app.receipt(root)?.cancel_requested{return Err("Parent cancelled during Quality".into());}
            if v.get("id").is_some() && v.get("method").is_some(){return Err("Quality requested an unsupported effect; no grant released".into());}
            if v["method"].as_str().is_some_and(|m|m.starts_with("item/")) && (v["params"]["threadId"]!=thread || v["params"]["turnId"]!=turn){return Err("Foreign Quality event".into());}
            if v["method"]=="item/started" && v["params"]["item"]["type"]=="commandExecution" {
                let item=&v["params"]["item"];let id=item["id"].as_str().ok_or("Missing native command identity")?;
                if started.insert(id.into(),item.clone()).is_some(){return Err("Duplicate native command identity".into());}
            }
            if let Some(e)=command_event(&v,&thread,&turn)? {
                let begin=started.remove(&e.item).ok_or("Native command completion has no observed start")?;
                if begin["command"]!=e.command || begin["cwd"]!=e.cwd || c.reviews.last().unwrap().commands.iter().any(|x|x.item==e.item){return Err("Conflicting native command provenance".into());}
                if c.reviews.last().unwrap().commands.len()>=32{return Err("Quality command evidence limit exceeded".into());}
                c.reviews.last_mut().unwrap().commands.push(e);app.save_lifecycle(c, expected)?;
            }
            if v["method"]=="item/agentMessage/delta" {
                let delta=v["params"]["delta"].as_str().ok_or("Malformed Quality text")?;let a=c.reviews.last_mut().unwrap();
                if a.report.len()+delta.len()>65536{return Err("Quality report limit exceeded".into());}a.report.push_str(delta);
            }
            if v["method"]=="turn/completed" {
                if v["params"]["turn"]["id"]!=turn || v["params"]["turn"]["status"]!="completed" || !started.is_empty(){return Err("Quality incomplete or command result missing".into());}
                let a=c.reviews.last_mut().unwrap();
                let text=a.report.trim().trim_end_matches("```").trim();
                for (at,ch) in text.char_indices(){if ch=='{' && let Ok(verdict)=serde_json::from_str::<Verdict>(&text[at..]) {
                    validate_verdict(&verdict)?;
                    a.verdict=Some(verdict);break;
                }}
                return Ok(());
            }
        }
    }.await;
    let result = result.and_then(|()| {
        let a = c.reviews.last().ok_or("Missing review")?;
        if crate::lifecycle::inventory(&a.snapshot)? != a.candidate.inputs {
            return Err("Frozen candidate changed during independent review".into());
        }
        Ok(())
    });
    let stopped = native.terminate().await;
    finish_quality(app, root, c, expected, &result, &stopped)?;
    stopped?;
    result
}
pub(super) fn finish_quality(
    app: &App,
    root: &str,
    c: &mut crate::lifecycle::Change,
    expected: &mut crate::lifecycle::Change,
    result: &Result<(), String>,
    stopped: &Result<(), String>,
) -> Result<(), String> {
    let cancelled = app.receipt(root)?.cancel_requested;
    let a = c.reviews.last_mut().ok_or("Missing review")?;
    a.report_digest = crate::tasks::digest(a.report.as_bytes());
    a.phase = if stopped.is_err() {
        "uncertain"
    } else if cancelled {
        "cancelled"
    } else if result.is_ok() {
        "settled"
    } else {
        "failed"
    }
    .into();
    if stopped.is_ok() {
        a.settled_ms = Some(crate::now());
    }
    app.save_lifecycle(c, expected)
}
