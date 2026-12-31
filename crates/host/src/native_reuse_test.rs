    use super::*;
    use crate::Store;
    use deck2_shared::{API, Phase};
    use std::os::unix::fs::PermissionsExt;

    fn fixture() -> (tempfile::TempDir, App) { fixture_with_script(|script| script) }
    fn fixture_with_script(transform: impl FnOnce(String) -> String) -> (tempfile::TempDir, App) {
        fixture_with_store(transform, false)
    }
    fn fixture_with_store(transform: impl FnOnce(String) -> String, durable: bool) -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("codex");
        let script = include_str!("../tests/fake_session_native.py").replace(
            "if '--version' in sys.argv:",
            "if sys.argv[1:]==['update','--help']: print('Usage: codex update');sys.exit()\nif '--version' in sys.argv:",
        );
        let script = script.replace(
            "elif m in ['thread/start','thread/resume']:",
            "elif m in ['thread/start','thread/resume']:\n  thread=p.get('threadId') or ('normal-thread' if p['cwd']==str(root) else pathlib.Path(p['cwd']).name+'-thread')",
        );
        let script = script.replace("elif m=='turn/start':", "elif m=='turn/start':\n  thread=p['threadId']");
        let script = script.replace("  def tool(name,args):", "  if text=='Hold cancellation':continue\n  def tool(name,args):")
            .replace("elif m=='thread/unsubscribe':", "elif m=='turn/interrupt':\n  result(v,{})\n  out({'method':'turn/completed','params':{'threadId':p['threadId'],'turn':{'id':p['turnId'],'status':'interrupted'}}})\n elif m=='thread/unsubscribe':");
        // Hold a real wire reply after native has loaded the requested thread.
        let script = script.replace("  result(v,{'thread':", "  if (root/'hold-preparation').exists():\n   (root/'preparation-entered').touch()\n   while not (root/'release-preparation').exists():time.sleep(.005)\n   if (root/'crash-preparation').exists():sys.exit(0)\n  result(v,{'thread':");
        let script = script.replace("def result(v,r):out({'id':v['id'],'result':r})", "def result(v,r):\n if (root/'hold-method').exists() and v.get('method')==(root/'hold-method').read_text():\n  (root/'preparation-entered').touch()\n  while not (root/'release-preparation').exists():time.sleep(.005)\n out({'id':v['id'],'result':r})");
        std::fs::write(&binary, transform(script)).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(dir.path().join("startup-fixture"), "").unwrap();
        let project = dir.path().to_str().unwrap();
        let store = if durable {
            Store::open(&dir.path().join("turn-state.db"), project)
        } else {
            Store::open_memory(project)
        }.unwrap();
        let app = App::new(
            store,
            "127.0.0.1:32123".into(),
            binary,
            None,
            "admin".into(),
            "recover".into(),
        );
        *app.scope_root.lock().unwrap() = Some(dir.path().join("scope-locks"));
        *app.native_role_root.lock().unwrap() = dir.path().join("native-home");
        let command = serde_json::from_value(json!({"api":API,"id":"reuse-session","title":"Reuse","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
        app.store.lock().unwrap().create_session(&command).unwrap();
        (dir, app)
    }
    // Protects exclusive checkout of a retained session while its Native is
    // outside the idle view. Oracle: architect28 one lease per thread/session.
    #[tokio::test]
    async fn borrowed_thread_remains_owned_until_observed_settlement() {
        let (_dir, mut app) = fixture();
        let admitted = app.binary.clone();
        // The CLI default is a command name; a project's selection is a file.
        std::sync::Arc::get_mut(&mut app.inner).unwrap().binary = "codex".into();
        let first = turn(&app, "registry-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        let common = common_key(&app, &admitted).unwrap();
        let (key, group) = {
            let entries = app.native_reuse.idle.lock().unwrap();
            let entry = entries.last().expect("completed thread retained");
            (entry.key.clone(), process_key(&app, &common).unwrap())
        };
        let mut borrowed = take(&app, &key, &group, &common, "reuse-session", false).await.unwrap().native.unwrap();
        let duplicate = take(&app, &key, &group, &common, "reuse-session", false).await;
        let rejected = duplicate.is_err();
        drop(duplicate);
        borrowed.retire_thread().await.unwrap();
        app.retire_native().await.unwrap();
        assert!(rejected, "Borrowed session disappeared from ownership; a duplicate load was admitted");
    }
    fn add_project(app: &App, path: &Path, session: &str) -> App {
        std::fs::create_dir_all(path).unwrap();
        let mut s = app.store.lock().unwrap();
        let p = s.register_project(path.to_str().unwrap()).unwrap();
        let c = serde_json::from_value(json!({"api":API,"id":session,"title":session,"project_id":p.id,"members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
        s.create_session(&c).unwrap();
        drop(s);
        app.for_session(session).unwrap()
    }
    async fn turn(app: &App, id: &str) -> deck2_shared::Receipt { turn_for(app, id, "reuse-session").await }
    async fn turn_for(app: &App, id: &str, session: &str) -> deck2_shared::Receipt {
        let submit = serde_json::from_value(json!({"api":API,"id":id,"session":session,"prompt":"Remember and continue","mode":"session_v1"})).unwrap();
        app.store.lock().unwrap().admit(&submit).unwrap();
        let (_tx, rx) = watch::channel(false);
        super::super::run(app.clone(), id.into(), app.binary.clone(), rx).await;
        app.receipt(id).unwrap()
    }

    // Exercise a cold historical resume, a real delegated member, and the
    // next queued input through native dispatch and the production queue pump.
    #[tokio::test]
    async fn lead_reuses_loaded_resume_after_native_config_bookkeeping() {
        let (dir, app) = fixture_with_script(|script| {
            script.replace("  if not member and text.startswith('CONTINUE_MIXED '):", r#"  if member and 'Record native bookkeeping' in text:
   path=root/'.codex'/'config.toml'
   replacement=path.with_suffix('.new')
   replacement.write_text(path.read_text()+'\n[notice]\nfixture_seen = true\n')
   replacement.replace(path)
  if not member and text=='Delegate config bookkeeping':
   task=tool('deck_delegate',{'agent':'apply-deep','task':'Record native bookkeeping'})['taskId']
   waited=tool('deck_task_wait',{'taskIds':[task],'timeoutSec':8})
   assert not waited['timedOut'],waited
   report=tool('deck_task_result',{'taskId':task,'attempt':1})
   tool('deck_task_integrate',{'taskId':task,'attempt':1,'commandId':'bookkeeping-integrate','state':'integrated','note':'Fixture inspected','evidenceSeqs':report['evidenceSeqs']})
   (root/'bookkeeping-ready').touch()
   deadline=time.monotonic()+8
   while not (root/'bookkeeping-release').exists():
    assert time.monotonic()<deadline
    time.sleep(.005)
  if not member and text.startswith('CONTINUE_MIXED '):"#)
        });
        // In production the native home can also be an ancestor config path.
        let home = dir.path().join(".codex");
        *app.native_role_root.lock().unwrap() = home.clone();
        std::fs::create_dir(&home).unwrap();
        let config = home.join("config.toml");
        std::fs::write(&config, "approval_policy = 'on-request'\n").unwrap();
        {
            let mut store = app.store.lock().unwrap();
            let mut session = store.session_by_id("reuse-session").unwrap();
            let contract = session.contract.as_mut().unwrap();
            contract.members.insert("apply-deep".into(), contract.members["lead"].clone());
            store.save_session(&session).unwrap();
        }
        let history = turn(&app, "bookkeeping-history").await;
        assert_eq!(history.phase, Phase::Completed, "{}", history.detail);
        app.retire_native().await.unwrap();

        let submit = |id, prompt, queue| serde_json::from_value(json!({
            "api":API,"id":id,"session":"reuse-session","prompt":prompt,
            "mode":"session_v1","queue":queue
        })).unwrap();
        let first = "bookkeeping-first";
        let second = "bookkeeping-second";
        app.store.lock().unwrap().admit(&submit(first, "Delegate config bookkeeping", false)).unwrap();
        let (tx, rx) = watch::channel(false);
        app.active.lock().unwrap().insert(first.into(), tx);
        let worker = tokio::spawn(super::super::run(app.clone(), first.into(), app.binary.clone(), rx));
        tokio::time::timeout(Duration::from_secs(10), async {
            while !dir.path().join("bookkeeping-ready").exists() {
                let receipt = app.receipt(first).unwrap();
                assert!(receipt.phase.active(), "{}", receipt.detail);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        assert_eq!(app.store.lock().unwrap().admit(&submit(second, "Next user input", true)).unwrap().phase, Phase::Queued);
        std::fs::write(dir.path().join("bookkeeping-release"), "").unwrap();
        worker.await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !app.active.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();

        let first = app.receipt(first).unwrap();
        let second = app.receipt(second).unwrap();
        let previous_config = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!(
            "{previous_config}\n[projects.'{}']\ntrust_level = 'untrusted'\n",
            app.project
        )).unwrap();
        let changed = turn(&app, "bookkeeping-policy-changed").await;
        app.retire_native().await.unwrap();
        for receipt in [&first, &second, &changed] {
            assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
            assert_eq!(receipt.thread, history.thread);
        }
        assert_ne!(history.native_pid, first.native_pid);
        assert_eq!(first.configuration, second.configuration);
        assert_eq!(second.text, "Connected reply");
        assert_ne!(second.native_pid, changed.native_pid);
        let timings = [&first, &second, &changed].map(|r| r.startup_timing.as_ref().unwrap());
        eprintln!("Lead reuse fixture: {:?}", timings.map(|t| (&t.thread_method, t.mcp_inventory_passes, t.mcp_status_requests)));
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 5,
            "four Lead inputs and one delegated input dispatch exactly once each");
        assert_eq!(first.native_pid, second.native_pid, "bookkeeping alone discarded the loaded Lead process");
        assert_ne!(first.turn, second.turn);
        assert_eq!(timings.map(|t| (t.thread_method.as_str(), t.mcp_inventory_passes, t.mcp_status_requests)),
            [("thread/resume", 0, 0), ("retained", 0, 0), ("thread/resume", 0, 0)]);
    }

    #[tokio::test]
    async fn late_codex_events_cannot_interrupt_or_contaminate_the_next_turn() {
        let (dir, app) = fixture_with_script(|script| {
            script.replace("  def tool(name,args):", r#"  if turn_serial==1:
   out({'method':'item/started','params':{'threadId':thread,'turnId':turn,'item':{'id':'background','type':'commandExecution','status':'inProgress'}}})
  if turn_serial==3:
   def event(method, turn_id, **payload):
    out({'method':method,'params':{'threadId':thread,'turnId':turn_id,**payload}})
   event('item/agentMessage/delta',turn,itemId='live',delta='Keep this partial reply')
   event('item/commandExecution/outputDelta','normal-turn',itemId='background',delta='Old command output')
   event('item/completed','normal-turn',item={'id':'background','type':'commandExecution','status':'completed'})
   event('item/agentMessage/delta','normal-turn',itemId='live',delta='Foreign output')
   out({'method':'turn/completed','params':{'threadId':thread,'turn':{'id':'normal-turn','status':'interrupted'}}})
   out({'id':80,'method':'item/commandExecution/requestApproval','params':{'threadId':thread,'turnId':'normal-turn','itemId':'live','command':'echo foreign'}})
   out({'method':'item/agentMessage/delta','params':{'threadId':'sibling-thread','turnId':turn,'itemId':'live','delta':'Sibling output'}})
   event('item/agentMessage/delta',turn,itemId='live',delta=' and finish it')
   out({'method':'turn/completed','params':{'threadId':thread,'turn':{'id':turn,'status':'completed'}}})
   continue
  def tool(name,args):"#)
        });
        let first = turn(&app, "late-events-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        let between = turn(&app, "late-events-between").await;
        assert_eq!(between.phase, Phase::Completed, "{}", between.detail);
        let next = turn(&app, "late-events-next").await;
        app.retire_native().await.unwrap();
        assert_eq!(next.phase, Phase::Completed, "{}", next.detail);
        assert_eq!(next.text, "Keep this partial reply and finish it");
        assert_eq!(next.local_tool_calls, 0);
        assert!(next.decisions.is_empty());
        assert!(!dir.path().join("native-created.txt").exists());
        assert_eq!(app.receipt(&first.id).unwrap(), first);
    }

    // Run the real reader and persistence path against a second SQLite
    // writer. The fake runner emits ordered, distinguishable frames while
    // holding the write lock. A timer releases the lock even on a full pipe.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn health2_sqlite_stall_drains_ordered_burst_and_terminal_once() {
        let (dir, app) = fixture_with_store(|script| {
            script.replace("  def tool(name,args):", r#"  import sqlite3,threading
  locked=threading.Event()
  def hold_writer():
   db=sqlite3.connect(str(root/'turn-state.db'),timeout=3)
   db.execute('BEGIN IMMEDIATE')
   locked.set()
   time.sleep(.35)
   db.rollback()
   db.close()
  writer=threading.Thread(target=hold_writer)
  writer.start()
  assert locked.wait(4)
  for index in range(2048):
   if index==256:
    out({'method':'hook/completed','params':{'threadId':thread,'turnId':None}})
   out({'method':'item/agentMessage/delta','params':{'threadId':thread,'turnId':turn,'itemId':'reply','delta':str(index)+','}})
  out({'method':'turn/completed','params':{'threadId':thread,'turn':{'id':turn,'status':'completed'}}})
  writer.join()
  continue
  def tool(name,args):"#)
        }, true);
        let result = turn(&app, "sqlite-burst").await;
        assert_eq!(result.phase, Phase::Completed, "{}", result.detail);
        let expected = (0..2048).map(|i| format!("{i},")).collect::<String>();
        assert_eq!(result.text, expected);
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 1);
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn codex_failure_preserves_member_result_and_dispatches_next_input_once() {
        use std::fs;
        use std::sync::atomic::Ordering;

        for restart in [false, true] {
            let (dir, app) = fixture_with_store(|script| {
                script.replace("  turn='normal-turn' if turn_serial==1 else 'normal-turn-'+str(turn_serial)",
                    "  turn=str(os.getpid())+'-'+str(turn_serial)")
                .replace("   retrieved=json.loads(retrieved['content'][0]['text'])", r#"   retrieved=json.loads(retrieved['content'][0]['text'])
   ids={'threadId':thread,'turnId':turn}
   out({'method':'item/agentMessage/delta','params':dict(ids,delta='Reviewing result')})
   (root/'retrieved').touch()
   deadline=time.monotonic()+10
   while not (root/'release').exists():
    assert time.monotonic()<deadline
    time.sleep(.005)
   def failure(status):
    return {'message':'https://private.invalid/token','additionalDetails':'Bearer secret','codexErrorInfo':{'responseStreamDisconnected':{'httpStatusCode':status}}}
   out({'method':'error','params':dict(ids,willRetry=False,error=failure(429))})
   terminal=failure(503) if (root/'terminal').exists() else None
   out({'method':'turn/completed','params':{'threadId':thread,'turn':{'id':turn,'status':'failed','error':terminal}}})
   continue"#)
            }, true);
            let submit = |id, prompt, queue| serde_json::from_value(json!({
                "api":API,"id":id,"session":"reuse-session","prompt":prompt,
                "mode":"session_v1","queue":queue
            })).unwrap();
            let id = "delegate-before-failure";
            let queued = "continue-after-failure";
            {
                let mut store = app.store.lock().unwrap();
                let mut session = store.session_by_id("reuse-session").unwrap();
                let contract = session.contract.as_mut().unwrap();
                contract.members.insert("apply-deep".into(), contract.members["lead"].clone());
                store.save_session(&session).unwrap();
                store.admit(&submit(id, "Delegate fixture apply-deep member", false)).unwrap();
            }
            let (tx, rx) = watch::channel(false);
            app.active.lock().unwrap().insert(id.into(), tx);
            super::super::run(app.clone(), id.into(), app.binary.clone(), rx).await;
            assert_eq!(app.receipt(id).unwrap().phase, Phase::Completed);
            tokio::time::timeout(Duration::from_secs(15), async {
                while !dir.path().join("retrieved").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.unwrap();
            assert_eq!(app.store.lock().unwrap().admit(&submit(queued, "New queued input", true)).unwrap().phase, Phase::Queued);
            if restart {
                app.shutdown_requested.store(true, Ordering::SeqCst);
            } else {
                fs::write(dir.path().join("terminal"), "").unwrap();
            }
            fs::write(dir.path().join("release"), "").unwrap();
            let idle = |app: App| async move {
                tokio::time::timeout(Duration::from_secs(15), async {
                    while !app.active.lock().unwrap().is_empty() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await.unwrap();
            };
            let app = if restart {
                idle(app.clone()).await;
                assert_eq!(app.receipt(queued).unwrap().phase, Phase::Queued);
                let (project, host, binary) = (app.project.clone(), app.host.clone(), app.binary.clone());
                drop(app);
                let reopened = App::new(Store::open(&dir.path().join("turn-state.db"), &project).unwrap(),
                    host, binary, None, "admin".into(), "recover".into());
                *reopened.scope_root.lock().unwrap() = Some(dir.path().join("scope-locks"));
                *reopened.native_role_root.lock().unwrap() = dir.path().join("native-home");
                reopened.pump_queue();
                reopened
            } else { app };
            tokio::time::timeout(Duration::from_secs(15), async {
                while app.receipt(queued).unwrap().phase == Phase::Queued {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.unwrap();
            idle(app.clone()).await;
            let next = app.receipt(queued).unwrap();
            assert_eq!(next.phase, Phase::Completed, "{}", next.detail);
            let outcomes: Vec<_> = app.store.lock().unwrap().all().unwrap().into_iter()
                .filter(|r| r.continuation.is_some()).collect();
            let [failed] = outcomes.as_slice() else { panic!("expected one outcome") };
            assert_eq!(failed.phase, Phase::Failed);
            assert_eq!(failed.text, "Reviewing result");
            assert_eq!(failed.thread, next.thread);
            let task = app.store.lock().unwrap().task(&failed.continuation.as_ref().unwrap().task).unwrap();
            assert_eq!(task.attempts.len(), 1);
            assert_eq!(task.attempts[0].phase, Phase::Completed);
            assert!(task.attempts[0].report.is_some());
            app.pump_queue();
            idle(app.clone()).await;
            app.retire_native().await.unwrap();
            assert_eq!(fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 4);
            assert!(failed.detail.contains(if restart { "429" } else { "503" }), "{}", failed.detail);
            assert!(!failed.detail.contains(if restart { "503" } else { "429" }));
            assert!(!failed.detail.contains("private") && !failed.detail.contains("secret"));
        }
    }

    #[tokio::test]
    async fn codex_failure_rejects_unattributed_retry_and_sensitive_diagnostics() {
        let (_dir, app) = fixture_with_script(|script| script.replace("  def tool(name,args):", r#"  ids={'threadId':thread,'turnId':turn}
  error={'message':'Bearer secret','codexErrorInfo':{'httpConnectionFailed':{'httpStatusCode':403}}}
  for fields in [{'turnId':turn},{'threadId':thread},dict(ids,threadId='foreign'),dict(ids,turnId='foreign'),dict(ids,willRetry=True)]:
   out({'method':'error','params':dict({'willRetry':False,'error':error},**fields)})
  error={'message':'https://secret.invalid','codexErrorInfo':{'secret':{'httpStatusCode':418}}}
  out({'method':'turn/completed','params':{'threadId':thread,'turn':{'id':turn,'status':'failed','error':error}}})
  continue
  def tool(name,args):"#));
        let failed = turn(&app, "unknown-provider-failure").await;
        assert_eq!(failed.phase, Phase::Failed);
        for forbidden in ["403", "418", "secret", "authentication", "network"] {
            assert!(!failed.detail.contains(forbidden), "{}", failed.detail);
        }
    }

    #[tokio::test]
    async fn unknown_codex_turn_preserves_partial_output_and_dispatches_queued_input_once() {
        use std::sync::atomic::Ordering;

        for restart in [false, true] {
            let (dir, app) = fixture_with_store(|script| {
                script.replace(
                    "  turn='normal-turn' if turn_serial==1 else 'normal-turn-'+str(turn_serial)",
                    "  turn='wire-turn-'+str(os.getpid())+'-'+str(turn_serial)",
                ).replace("  def tool(name,args):", r#"  with (root/'wire-inputs').open('a') as f: f.write(text+'\n')
  if text=='Interrupted fixture input':
   out({'method':'item/agentMessage/delta','params':{'threadId':thread,'turnId':turn,'delta':'Partial reply'}})
   (root/'awaiting-conflict').touch()
   deadline=time.monotonic()+10
   while not (root/'release-conflict').exists():
    assert time.monotonic()<deadline
    time.sleep(.005)
   if (root/'terminal-conflict').exists():
    out({'method':'turn/completed','params':{'threadId':thread,'turn':{'id':'unacknowledged-turn','status':'completed'}}})
   else:
    out({'method':'item/agentMessage/delta','params':{'threadId':thread,'turnId':'unacknowledged-turn','delta':'Foreign reply'}})
   continue
  def tool(name,args):"#)
            }, true);
            let path = dir.path().join("turn-state.db");

            let submit = |id, prompt, queue| serde_json::from_value(json!({
                "api":API,"id":id,"session":"reuse-session","prompt":prompt,
                "mode":"session_v1","queue":queue
            })).unwrap();
            let interrupted = "interrupted-wire-turn";
            let queued = "queued-wire-turn";
            assert_eq!(
                app.store.lock().unwrap().admit(&submit(interrupted, "Interrupted fixture input", false)).unwrap().phase,
                Phase::Accepted,
            );
            let (tx, rx) = watch::channel(false);
            app.active.lock().unwrap().insert(interrupted.into(), tx);
            let worker = tokio::spawn(super::super::run(app.clone(), interrupted.into(), app.binary.clone(), rx));
            tokio::time::timeout(Duration::from_secs(10), async {
                while !dir.path().join("awaiting-conflict").exists() {
                    let running = app.receipt(interrupted).unwrap();
                    assert!(running.phase.active(), "{}", running.detail);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }).await.unwrap();
            assert_eq!(
                app.store.lock().unwrap().admit(&submit(queued, "New queued input", true)).unwrap().phase,
                Phase::Queued,
            );
            if restart {
                app.shutdown_requested.store(true, Ordering::SeqCst);
                std::fs::write(dir.path().join("terminal-conflict"), "").unwrap();
            }
            std::fs::write(dir.path().join("release-conflict"), "").unwrap();
            worker.await.unwrap();

            let app = if restart {
                assert_eq!(app.receipt(queued).unwrap().phase, Phase::Queued);
                let (project, host, binary) = (app.project.clone(), app.host.clone(), app.binary.clone());
                drop(app);
                let reopened = App::new(Store::open(&path, &project).unwrap(), host, binary,
                    None, "admin".into(), "recover".into());
                *reopened.scope_root.lock().unwrap() = Some(dir.path().join("scope-locks"));
                *reopened.native_role_root.lock().unwrap() = dir.path().join("native-home");
                reopened.pump_queue();
                reopened
            } else {
                app
            };
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    let next = app.receipt(queued).unwrap();
                    if next.phase == Phase::Completed {
                        if app.active.lock().unwrap().is_empty() {
                            break;
                        }
                        tokio::task::yield_now().await;
                        continue;
                    }
                    assert!(next.phase.active() || next.phase == Phase::Queued, "{}", next.detail);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.unwrap();
            let previous = app.receipt(interrupted).unwrap();
            let next = app.receipt(queued).unwrap();
            assert_eq!(previous.phase, Phase::Failed);
            assert!(previous.detail.contains("conflicting turn identity"), "{}", previous.detail);
            assert_eq!(previous.text, "Partial reply");
            assert!(previous.decisions.is_empty());
            assert_eq!(previous.thread, next.thread);
            let session = app.store.lock().unwrap().session_by_id("reuse-session").unwrap();
            assert_eq!(Some(session.native.unwrap().thread), previous.thread);
            assert_ne!(previous.turn, next.turn);
            assert_ne!(previous.native_pid, next.native_pid);
            assert_eq!(next.text, "Connected reply");
            app.pump_queue();
            assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 2);
            assert_eq!(
                std::fs::read_to_string(dir.path().join("wire-inputs")).unwrap().lines().collect::<Vec<_>>(),
                ["Interrupted fixture input", "New queued input"]
            );
            app.retire_native().await.unwrap();
        }
    }

    #[tokio::test]
    async fn retained_codex_reloads_after_same_metadata_agents_edit() {
        use std::fs::{self, FileTimes, OpenOptions};
        use std::os::unix::fs::MetadataExt;

        let (dir, app) = fixture();
        let agents = dir.path().join("AGENTS.md");
        fs::write(&agents, "Use alpha.\n").unwrap();
        let first = turn(&app, "agents-cold").await;
        let resume = turn(&app, "agents-load").await;
        let retained = turn(&app, "agents-unchanged").await;

        let before = fs::metadata(&agents).unwrap();
        fs::write(&agents, "Use bravo.\n").unwrap();
        OpenOptions::new()
            .write(true)
            .open(&agents)
            .unwrap()
            .set_times(FileTimes::new().set_modified(before.modified().unwrap()))
            .unwrap();
        let after = fs::metadata(&agents).unwrap();
        assert_eq!(before.ino(), after.ino());
        assert_eq!(before.len(), after.len());
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());

        let changed = turn(&app, "agents-changed").await;
        let retained_again = turn(&app, "agents-unchanged-again").await;
        app.retire_native().await.unwrap();

        for receipt in [&first, &resume, &retained, &changed, &retained_again] {
            assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
            assert_eq!(receipt.thread, first.thread);
            assert_eq!(receipt.native_pid, first.native_pid);
        }
        assert_eq!(resume.startup_timing.unwrap().thread_method, "thread/resume");
        assert_eq!(retained.startup_timing.unwrap().thread_method, "retained");
        assert_eq!(changed.startup_timing.unwrap().thread_method, "thread/resume");
        assert_eq!(retained_again.startup_timing.unwrap().thread_method, "retained");
    }

    #[tokio::test]
    async fn retained_codex_bypasses_instruction_cache_over_aggregate_budget() {
        let (dir, app) = fixture();
        let project = dir.path().join("nested-project");
        let session = "oversized-agents";
        let nested = add_project(&app, &project, session);
        let first = turn_for(&nested, "oversized-agents-cold", session).await;
        let loaded = turn_for(&nested, "oversized-agents-load", session).await;
        let retained = turn_for(&nested, "oversized-agents-retained", session).await;

        for path in [project.join("AGENTS.md"), dir.path().join("AGENTS.md")] {
            std::fs::File::create(path)
                .unwrap()
                .set_len(40 * 1024)
                .unwrap();
        }
        let oversized = turn_for(&nested, "oversized-agents-change", session).await;
        let still_oversized = turn_for(&nested, "oversized-agents-repeat", session).await;
        app.retire_native().await.unwrap();

        for receipt in [&first, &loaded, &retained, &oversized, &still_oversized] {
            assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
            assert_eq!(receipt.thread, first.thread);
            assert_eq!(receipt.native_pid, first.native_pid);
        }
        assert_eq!(retained.startup_timing.unwrap().thread_method, "retained");
        for receipt in [oversized, still_oversized] {
            assert_eq!(
                receipt.startup_timing.unwrap().thread_method,
                "thread/resume"
            );
        }
    }

    #[tokio::test]
    async fn remove_session_rechecks_input_during_native_retirement() {
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;

        let (_dir, app) = fixture();
        let first = turn(&app, "removal-first-turn").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        assert!(app.native_reuse.loaded_session("reuse-session"));
        let router = crate::server::router(app.clone());
        let auth = router
            .clone()
            .oneshot(
                Request::post("/auth")
                    .header("host", &app.host)
                    .header("origin", format!("http://{}", app.host))
                    .body(Body::from(app.issue_launch()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = auth.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let request = |path: &str, body: Value| {
            Request::post(path)
                .header("host", &app.host)
                .header("origin", format!("http://{}", app.host))
                .header("cookie", cookie)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let remove = || request("/api/sessions/reuse-session/remove", json!({"api": API}));
        let queue = |id: &str| {
            request(
                "/api/commands",
                json!({
                    "api": API, "id": id, "session": "reuse-session", "mode": "read_only",
                    "prompt": "Keep this input", "queue": true, "fresh": true
                }),
            )
        };
        app.store.lock().unwrap().pause_queue(true).unwrap();
        assert_eq!(
            router
                .clone()
                .oneshot(queue("blocked-removal"))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            router.clone().oneshot(remove()).await.unwrap().status(),
            StatusCode::CONFLICT
        );
        assert!(app.native_reuse.loaded_session("reuse-session"));
        let cancel = request("/api/commands/blocked-removal/cancel", json!({}));
        assert_eq!(
            router.clone().oneshot(cancel).await.unwrap().status(),
            StatusCode::OK
        );

        let barrier = std::sync::Arc::new((tokio::sync::Notify::new(), tokio::sync::Notify::new()));
        *app.native_reuse.expiry_barrier.lock().unwrap() = Some(barrier.clone());
        let removal = tokio::spawn(router.clone().oneshot(remove()));
        tokio::time::timeout(Duration::from_secs(5), barrier.0.notified())
            .await
            .unwrap();
        let duplicate = router.clone().oneshot(remove()).await.unwrap();
        let admitted = router
            .clone()
            .oneshot(queue("racing-removal"))
            .await
            .unwrap();
        barrier.1.notify_one();
        let result = removal.await.unwrap().unwrap();
        assert_eq!(duplicate.status(), StatusCode::CONFLICT);
        assert_eq!(admitted.status(), StatusCode::OK);
        assert_eq!(result.status(), StatusCode::CONFLICT);
        assert_eq!(app.receipt("racing-removal").unwrap().phase, Phase::Queued);
        assert!(app.receipt("removal-first-turn").is_ok());
    }

    #[tokio::test]
    async fn hook_change_during_preparation_settles_before_one_dispatch() {
        let (dir, app) = fixture_with_script(|script| {
            script.replace(
            " elif m=='account/read':",
            r#" elif m=='account/read':
  if not (root/'retired-preparation').exists():
   (root/'retired-preparation').write_text(str(os.getpid()))
   (root/'hook-inventory.json').write_text(json.dumps([{'key':'user:stop:0','source':'user','handlerType':'command','eventName':'stop','command':'echo fixture','currentHash':'new-hook-hash'}]))"#,
        )
        });
        enable_fixture_hooks(dir.path());
        let receipt = turn(&app, "preparation-hooks-change").await;
        assert_preparation_replaced(&app, dir.path(), &receipt, 1);
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn role_config_change_during_preparation_settles_before_one_dispatch() {
        let (dir, app) = fixture_with_script(|script| {
            script.replace(
            " elif m=='account/read':",
            r#" elif m=='account/read':
  if not (root/'retired-preparation').exists():
   (root/'retired-preparation').write_text(str(os.getpid()))
   with (root/'native-home/config.toml').open('a') as f:f.write('\n[features]\nshell_tool = false\n')"#,
        )
        });
        enable_fixture_hooks(dir.path());
        let receipt = turn(&app, "preparation-config-change").await;
        assert_preparation_replaced(&app, dir.path(), &receipt, 1);
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn role_config_change_after_dispatch_retires_thread_without_retry() {
        let (dir, app) = fixture_with_script(|script| {
            script.replace(
                "  result(v,{'turn':{'id':turn}})",
                r#"  result(v,{'turn':{'id':turn}})
  with (root/'native-home/config.toml').open('a') as f:f.write('\n[features]\nshell_tool = false\n')
  continue"#,
            )
        });
        enable_fixture_hooks(dir.path());
        let receipt = turn(&app, "dispatched-config-change").await;
        // The attempt is unknown, but an acknowledged unload releases its slot.
        assert_eq!(receipt.phase, Phase::Failed, "{}", receipt.detail);
        assert!(receipt.detail.contains("[configuration=features]"));
        assert_eq!(app.native_reuse.registry.counts(), (0, 0));
        assert!(receipt.acknowledgment_ms.is_some());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap(),
            "dispatch\n"
        );
        app.native_reuse
            .registry
            .wait_retiring("reuse-session")
            .await
            .unwrap();
        assert_eq!(
            app.native_reuse.registry.session_state("reuse-session"),
            None
        );
    }

    #[tokio::test]
    async fn busy_resume_retries_only_after_confirmed_handoff_and_dispatches_once() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let (dir, app) = fixture_with_script(|script| {
            script
            .replace("if '--version' in sys.argv:", r#"if sys.argv[1:]==['app-server','proxy']:
 import select,socket
 with socket.socket(socket.AF_UNIX) as proxy:
  proxy.connect(str(root/'handoff.sock'))
  while True:
   for source in select.select([0,proxy],[],[])[0]:
    data=os.read(source if source==0 else proxy.fileno(),65536)
    if not data:sys.exit()
    if source==0:proxy.sendall(data)
    else:sys.stdout.buffer.write(data);sys.stdout.buffer.flush()
if '--version' in sys.argv:"#)
            .replace("  if m=='thread/resume':thread=p['threadId']", r#"  if m=='thread/resume':
   thread=p['threadId']
   if (root/'force-busy').exists() and not (root/'handoff-complete').exists():
    (root/'retired-preparation').write_text(str(os.getpid()))
    out({'id':v['id'],'error':{'code':-32600,'message':'thread '+thread+' already has an active writer'}})
    continue"#)
        });
        let first = turn(&app, "handoff-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        app.retire_native().await.unwrap();
        std::fs::write(dir.path().join("force-busy"), "").unwrap();

        let socket_dir = dir.path().to_owned();
        let socket = tokio::net::UnixListener::bind(socket_dir.join("handoff.sock")).unwrap();
        let session_thread = first.thread.clone().unwrap();
        let daemon = tokio::spawn(async move {
            let (stream, _) = socket.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            for method in [
                "initialize",
                "initialized",
                "thread/loaded/list",
                "thread/read",
                "thread/resume",
                "thread/unsubscribe",
                "thread/loaded/list",
            ] {
                let request: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                assert_eq!(request["method"], method);
                let result = match method {
                    "initialized" => continue,
                    "initialize" => json!({}),
                    "thread/read" => json!({"thread":{
                        "id":session_thread, "cwd":socket_dir, "status":{"type":"idle"}
                    }}),
                    "thread/resume" => json!({"thread":{"id":session_thread}}),
                    "thread/unsubscribe" => json!({"status":"unsubscribed"}),
                    "thread/loaded/list" if request["id"] == 2 => {
                        json!({"data":[session_thread],"nextCursor":null})
                    }
                    "thread/loaded/list" => {
                        std::fs::write(socket_dir.join("handoff-complete"), "").unwrap();
                        json!({"data":[],"nextCursor":null})
                    }
                    _ => unreachable!(),
                };
                ws.send(Message::text(
                    json!({"id":request["id"],"result":result}).to_string(),
                ))
                .await
                .unwrap();
            }
        });
        let next = turn(&app, "handoff-next").await;
        tokio::time::timeout(Duration::from_secs(5), daemon)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(next.thread, first.thread);
        assert_ne!(next.generation, first.generation);
        assert_preparation_replaced(&app, dir.path(), &next, 2);
        app.retire_native().await.unwrap();
    }

    fn enable_fixture_hooks(dir: &Path) {
        let home = dir.join("native-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[plugins.'context-mode@context-mode']\nenabled = true\n[marketplaces.context-mode]\nsource_type = 'git'\nsource = 'mksglu/context-mode'\n").unwrap();
    }

    fn assert_preparation_replaced(
        app: &App,
        dir: &Path,
        receipt: &deck2_shared::Receipt,
        total_dispatches: usize,
    ) {
        assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
        let retired: u32 = std::fs::read_to_string(dir.join("retired-preparation"))
            .unwrap()
            .parse()
            .unwrap();
        assert_ne!(receipt.native_pid, Some(retired));
        assert!(
            crate::platform::process::stat(retired as libc::pid_t)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
            "aborted preparation process still owns native resources"
        );
        let wire = std::fs::read_to_string(dir.join("startup-wire")).unwrap();
        let dispatches: Vec<_> = wire
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["method"] == "turn/start")
            .collect();
        assert_eq!(dispatches.len(), total_dispatches);
        assert!(dispatches.iter().all(|call| call["pid"] != retired));
        assert_eq!(
            dispatches.last().unwrap()["pid"],
            receipt.native_pid.unwrap()
        );
        assert_eq!(
            app.native_reuse.registry.session_state("reuse-session"),
            Some("idle")
        );
    }

    fn fixture_context_server(home: &Path) -> PathBuf {
        let bundle = home.join("plugins/cache/context-mode/context-mode/2.2.14");
        std::fs::create_dir_all(&bundle).unwrap();
        let server = bundle.join("server.mjs");
        std::fs::write(&server, "// installed fixture generation\n").unwrap();
        server
    }

    fn replace_fixture_context_server(server: &Path) {
        let stage = server.with_extension("stage");
        std::fs::write(&stage, "// replacement fixture generation\n").unwrap();
        std::fs::rename(stage, server).unwrap();
    }

    #[tokio::test]
    async fn context_mode_same_version_replacement_retires_lead_inventory() {
        let (dir, app) = fixture();
        enable_fixture_hooks(dir.path());
        let server = fixture_context_server(&dir.path().join("native-home"));
        let first = turn(&app, "context-generation-first").await;
        let warm = turn(&app, "context-generation-warm").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        assert_eq!(warm.phase, Phase::Completed, "{}", warm.detail);
        assert_eq!(first.native_pid, warm.native_pid);

        replace_fixture_context_server(&server);
        let next = turn(&app, "context-generation-next").await;
        assert_eq!(next.phase, Phase::Completed, "{}", next.detail);
        assert_eq!(next.thread, first.thread);
        assert_ne!(next.native_pid, first.native_pid);
        assert_eq!(next.startup_timing.unwrap().mcp_status_requests, 0);
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 3);
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn unverified_context_mode_does_not_restart_or_change_lead_dispatch() {
        let (dir, app) = fixture_with_script(|script| {
            script.replace("  if not p.get('serverName') and (root/'paginated-mcp').exists():", r#"  for entry in entries:
   if entry['name']=='context-mode':
    if entry['runtimeStatus']=='disabled':entry['tools']={}
    else:
     entry['runtimeStatus']='unknown'
     entry['toolsError']='fixture initialization failed'
  if not p.get('serverName') and (root/'paginated-mcp').exists():"#)
        });
        app.store.lock().unwrap().set_trust(&app.project, true).unwrap();
        std::fs::write(dir.path().join("native-config.json"), r#"{"context-mode":{"command":"node"}}"#).unwrap();
        let result = turn(&app, "context-isolate-first").await;
        assert_eq!(result.phase, Phase::Completed, "{}", result.detail);
        let overrides = std::fs::read_to_string(dir.path().join("overrides")).unwrap();
        let overrides: Vec<Value> = overrides.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(overrides.len(), 1);
        assert!(overrides[0]["context-mode"].is_null());
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 1);
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn untrusted_lead_excludes_context_mode_without_disabling_other_servers() {
        let (dir, app) = fixture_with_script(|script| {
            script.replace("  if not p.get('serverName') and (root/'paginated-mcp').exists():", r#"  for entry in entries:
   if entry['name']=='work-index' and entry['runtimeStatus']=='disabled':entry['tools']={}
  if not p.get('serverName') and (root/'paginated-mcp').exists():"#)
        });
        enable_fixture_hooks(dir.path());
        std::fs::write(dir.path().join("native-config.json"), json!({
            "work-index":{"command":"node","args":["/fixture/context-mode/server.mjs"]},
            "personal":{"command":"node","args":["/fixture/personal/server.mjs"]}
        }).to_string()).unwrap();
        let result = turn(&app, "context-untrusted").await;
        assert_eq!(result.phase, Phase::Completed, "{}", result.detail);
        let overrides = std::fs::read_to_string(dir.path().join("overrides")).unwrap();
        let overrides: Value = serde_json::from_str(overrides.lines().last().unwrap()).unwrap();
        assert_eq!(overrides["work-index"]["enabled"], false);
        assert!(overrides.get("personal").is_none());
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 1);
        app.retire_native().await.unwrap();
    }

    // Oracle: hooks (context-mode plugin, user hooks) must not disable warm
    // reuse. A changed hook inventory replaces the runtime once; never blocks.
    #[tokio::test]
    async fn hook_enabled_lead_is_retained_and_hook_drift_cold_starts_once() {
        let (dir, app) = fixture();
        let home = dir.path().join("native-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[plugins.'context-mode@context-mode']\nenabled = true\n[marketplaces.context-mode]\nsource_type = 'git'\nsource = 'mksglu/context-mode'\n").unwrap();
        let hook = |key: &str, event: &str, command: &str| json!({"key":key,"source":"user","handlerType":"command","eventName":event,"command":command,"currentHash":format!("hash-{key}")});
        let inventory = dir.path().join("hook-inventory.json");
        std::fs::write(&inventory, json!([hook("user:stop:0", "stop", "echo one")]).to_string()).unwrap();
        let cold = turn(&app, "hooks-cold").await;
        assert_eq!(cold.phase, Phase::Completed, "{}", cold.detail);
        assert!(!cold.startup_timing.as_ref().unwrap().process_reused);
        let warm = turn(&app, "hooks-warm").await;
        assert_eq!(warm.phase, Phase::Completed, "{}", warm.detail);
        let timing = warm.startup_timing.as_ref().unwrap();
        assert!(timing.process_reused && timing.thread_reused, "hook-enabled Lead was not retained");
        assert_eq!(warm.native_pid, cold.native_pid);
        // A hook added after launch is outside the launched hooks.state.
        std::fs::write(&inventory, json!([hook("user:stop:0", "stop", "echo one"), hook("user:session_start:0", "sessionStart", "echo two")]).to_string()).unwrap();
        let drifted = turn(&app, "hooks-drifted").await;
        assert_eq!(drifted.phase, Phase::Completed, "{}", drifted.detail);
        assert!(!drifted.startup_timing.as_ref().unwrap().process_reused);
        assert_ne!(drifted.native_pid, warm.native_pid);
        let again = turn(&app, "hooks-warm-again").await;
        assert_eq!(again.phase, Phase::Completed, "{}", again.detail);
        assert!(again.startup_timing.as_ref().unwrap().process_reused, "replacement runtime was not retained");
        let wire = std::fs::read_to_string(dir.path().join("startup-wire")).unwrap();
        let starts = wire.lines().filter(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["method"] == "turn/start").count();
        assert_eq!(starts, 4, "each admitted input dispatches exactly once");
        // A warm turn after an acknowledged thread/resume keeps the loaded thread
        // (and its MCP clients). Loads: cold start, first warm resume (no prior
        // resume ack), drift replacement; the last warm turn reloads nothing.
        let loads = wire.lines().filter(|line| {
            let method = serde_json::from_str::<serde_json::Value>(line).unwrap()["method"].clone();
            method == "thread/start" || method == "thread/resume"
        }).count();
        assert_eq!(loads, 3, "unchanged retained threads must not be reloaded");
        let retained = again.startup_timing.as_ref().unwrap();
        assert_eq!(retained.thread_method, "retained");
        // Even a scoped query would force a retained turn to wait for server startup.
        assert_eq!((retained.mcp_inventory_passes, retained.mcp_status_requests), (0, 0));
        app.retire_native().await.unwrap();
    }
    // Oracle: simultaneous warm Leads keep independent exact thread/turn routes,
    // and target cancellation retires only that thread's ownership reservation.
    #[tokio::test]
    async fn warm_leads_overlap_and_cancel_with_independent_registry_leases() {
        let (dir, app) = fixture();
        let b = add_project(&app, &dir.path().join("parallel-b"), "parallel-session-b");
        let first = turn(&app, "parallel-prime-a").await;
        let second = turn_for(&b, "parallel-prime-b", "parallel-session-b").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        assert_eq!(second.phase, Phase::Completed, "{}", second.detail);
        assert_eq!(first.native_pid, second.native_pid);
        let mut running = vec![];
        for (view, id, session) in [(&app, "parallel-active-a", "reuse-session"), (&b, "parallel-active-b", "parallel-session-b")] {
            let submit = serde_json::from_value(json!({"api":API,"id":id,"session":session,"prompt":"Hold cancellation","mode":"session_v1"})).unwrap();
            app.store.lock().unwrap().admit(&submit).unwrap();
            let (tx,rx)=watch::channel(false);
            let worker=tokio::spawn(super::super::run(view.clone(), id.into(), app.binary.clone(), rx));
            running.push((tx,worker));
            tokio::time::timeout(Duration::from_secs(10), async {
                while app.receipt(id).unwrap().phase != Phase::Running {
                    let r=app.receipt(id).unwrap();
                    assert!(r.phase.active(), "{}", r.detail);
                    tokio::task::yield_now().await;
                }
            }).await.unwrap();
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(601)).await;
        tokio::time::resume();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(app.receipt("parallel-active-a").unwrap().phase, Phase::Running);
        assert_eq!(app.receipt("parallel-active-b").unwrap().phase, Phase::Running);
        assert_eq!(app.native_reuse.registry.counts(), (2,1));
        assert!(app.native_reuse.registry.occupied("reuse-session"));
        assert!(app.native_reuse.registry.occupied("parallel-session-b"));
        let (tx,worker)=running.remove(0); tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(10), worker).await.unwrap().unwrap();
        assert_eq!(app.receipt("parallel-active-a").unwrap().phase, Phase::Cancelled);
        assert_eq!(app.receipt("parallel-active-b").unwrap().phase, Phase::Running);
        assert_eq!(app.native_reuse.registry.counts(), (1,1));
        let (tx,worker)=running.remove(0); tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(10), worker).await.unwrap().unwrap();
        assert_eq!(app.receipt("parallel-active-b").unwrap().phase, Phase::Cancelled);
        assert_eq!(app.native_reuse.registry.counts(), (0,0));
    }
    #[tokio::test]
    async fn catalog_registration_allows_another_project_while_lead_runs() {
        let (dir, app) = fixture();
        let other = add_project(&app, &dir.path().join("catalog-sibling"), "catalog-sibling");
        let home = app.native_role_root.lock().unwrap().clone();
        std::fs::create_dir_all(&home).unwrap();
        let path = home.join("config.toml");
        std::fs::write(&path, "model = 'first'\n").unwrap();
        let input = serde_json::from_value(json!({"api":API,"id":"catalog-held","session":"reuse-session","prompt":"Hold cancellation","mode":"session_v1"})).unwrap();
        app.store.lock().unwrap().admit(&input).unwrap();
        let (tx, rx) = watch::channel(false);
        let worker = tokio::spawn(super::super::run(app.clone(), "catalog-held".into(), app.binary.clone(), rx));
        tokio::time::timeout(Duration::from_secs(10), async {
            while app.receipt("catalog-held").unwrap().phase != Phase::Running { tokio::task::yield_now().await; }
        }).await.unwrap();
        std::fs::write(path, "model = 'first'\n[marketplaces.tools]\nsource = '/catalog'\n").unwrap();
        let second = turn_for(&other, "catalog-other", "catalog-sibling").await;
        let held = app.receipt("catalog-held").unwrap();
        assert_eq!(second.phase, Phase::Completed, "{}", second.detail);
        assert_eq!(held.phase, Phase::Running, "{}", held.detail);
        assert_ne!(held.native_pid, second.native_pid);
        tx.send(true).unwrap();
        worker.await.unwrap();
        assert_eq!(app.receipt("catalog-held").unwrap().phase, Phase::Cancelled);
        app.retire_native().await.unwrap();
    }
    #[tokio::test]
    async fn cold_sibling_finds_compatible_group_while_every_thread_is_leased() {
        let (dir,app)=fixture();
        let b=add_project(&app,&dir.path().join("leased-b"),"leased-session-b");
        let first=turn(&app,"leased-prime-a").await;
        let submit=serde_json::from_value(json!({"api":API,"id":"leased-active-a","session":"reuse-session","prompt":"Hold cancellation","mode":"session_v1"})).unwrap();
        app.store.lock().unwrap().admit(&submit).unwrap();
        let (tx,rx)=watch::channel(false);
        let worker=tokio::spawn(super::super::run(app.clone(),"leased-active-a".into(),app.binary.clone(),rx));
        tokio::time::timeout(Duration::from_secs(10),async { while app.receipt("leased-active-a").unwrap().phase!=Phase::Running {tokio::task::yield_now().await;} }).await.unwrap();
        assert!(app.native_reuse.idle.lock().unwrap().is_empty());
        let second=turn_for(&b,"leased-cold-b","leased-session-b").await;
        assert_eq!(second.phase,Phase::Completed,"{}",second.detail);
        assert_eq!(second.native_pid,first.native_pid,"Borrowed groups must remain discoverable");
        assert_eq!(app.native_reuse.registry.counts(),(2,1));
        tx.send(true).unwrap();worker.await.unwrap();
        let again=turn_for(&b,"leased-warm-b","leased-session-b").await;
        assert_eq!(again.phase,Phase::Completed,"{}",again.detail);
        assert_eq!(again.native_pid,second.native_pid);
        app.retire_native().await.unwrap();
    }
    #[tokio::test]
    async fn target_restart_preserves_running_sibling_in_same_process() {
        use axum::{body::Body,http::Request};
        use tower::ServiceExt;
        let (dir,app)=fixture();
        let b=add_project(&app,&dir.path().join("restart-running-b"),"restart-running-session-b");
        let a=turn(&app,"restart-prime-a").await;
        let other=turn_for(&b,"restart-prime-b","restart-running-session-b").await;
        assert_eq!(a.native_pid,other.native_pid);
        let submit=serde_json::from_value(json!({"api":API,"id":"restart-other-active","session":"restart-running-session-b","prompt":"Hold cancellation","mode":"session_v1"})).unwrap();
        app.store.lock().unwrap().admit(&submit).unwrap();
        let (tx,rx)=watch::channel(false);
        app.active.lock().unwrap().insert("restart-other-active".into(),tx.clone());
        let worker=tokio::spawn(super::super::run(b,"restart-other-active".into(),app.binary.clone(),rx));
        tokio::time::timeout(Duration::from_secs(10),async{while app.receipt("restart-other-active").unwrap().phase!=Phase::Running{tokio::task::yield_now().await;}}).await.unwrap();
        let router=crate::server::router(app.clone());
        let auth=router.clone().oneshot(Request::post("/auth").header("host",&app.host).header("origin",format!("http://{}",app.host)).body(Body::from(app.issue_launch())).unwrap()).await.unwrap();
        let cookie=auth.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
        let response=router.oneshot(Request::post("/api/sessions/reuse-session/restart")
            .header("host",&app.host).header("origin",format!("http://{}",app.host)).header("cookie",cookie).header("content-type","application/json")
            .body(Body::from(json!({"api":API,"command_id":"restart-with-running-sibling","expected_epoch":1}).to_string())).unwrap()).await.unwrap();
        let status=response.status();
        let body=axum::body::to_bytes(response.into_body(),1024*1024).await.unwrap();
        let preserved=app.receipt("restart-other-active").unwrap().phase==Phase::Running;
        let count=app.native_reuse.registry.counts();
        tx.send(true).unwrap();worker.await.unwrap();
        assert_eq!(status,axum::http::StatusCode::OK,"{}",String::from_utf8_lossy(&body));
        assert!(preserved);
        assert_eq!(count,(1,1));
        assert_eq!(app.store.lock().unwrap().session_epoch("reuse-session").unwrap().epoch,2);
    }
    #[test]
    fn recovered_uncertain_root_retains_native_resource_reservation() {
        let (dir,app)=fixture();
        let command=serde_json::from_value(json!({"api":API,"id":"uncertain-native-root","session":"reuse-session","prompt":"Must not replay","mode":"session_v1"})).unwrap();
        let mut store=app.store.lock().unwrap();
        let mut r=store.admit(&command).unwrap();
        r.phase=Phase::Uncertain;r.native_pid=Some(777777);store.save(&mut r).unwrap();
        let durable=std::mem::replace(&mut *store,Store::open_memory(dir.path().to_str().unwrap()).unwrap());
        drop(store);
        let recovered=App::new(durable,app.host.clone(),app.binary.clone(),None,"admin".into(),"recover".into());
        assert_eq!(recovered.native_reuse.registry.counts(),(1,1));
        assert_eq!(recovered.native_reuse.registry.session_state("reuse-session"),Some("uncertain"));
        assert!(!dir.path().join("dispatch-count").exists());
    }
    #[test]
    fn stopped_queued_root_keeps_its_thread_and_claims_only_the_next_input() {
        for turn in [Some("previous-turn"), None] {
            for queued_before_stop in [true, false] {
                assert_stopped_queued_root(turn, queued_before_stop);
            }
        }
    }

    fn assert_stopped_queued_root(turn: Option<&str>, queued_before_stop: bool) {
        use std::os::unix::process::CommandExt;
        let (_dir, app) = fixture();
        let mut store = app.store.lock().unwrap();
        let mut process = std::process::Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
        let command = |id, queue| serde_json::from_value(json!({
            "api":API,"id":id,"session":"reuse-session","prompt":"message","mode":"session_v1","queue":queue
        })).unwrap();
        let mut old = store.admit(&command("previous", false)).unwrap();
        old.phase = Phase::Uncertain;
        old.native_pid = Some(process.id());
        old.thread = Some("existing-thread".into());
        old.turn = turn.map(str::to_owned);
        old.dispatch_ms = Some(crate::now());
        old.text = "partial reply".into();
        if let Some(turn) = turn {
            old.decisions.push(deck2_shared::Decision {
                task: None, native: None, id: "effect".into(), session: old.session.clone(),
                command: old.id.clone(), attempt: old.attempt.clone(), generation: old.generation.clone(),
                thread: old.thread.clone().unwrap(), turn: turn.into(), item: "item".into(),
                request: "1".into(), revision: 1, state: deck2_shared::DecisionState::Uncertain,
                file: None, questions: vec![], resolution: None, dispatch_ms: old.dispatch_ms,
                delivered_ms: None, grant_consumed: true, detail: "Effect unknown".into(),
            });
        }
        store.save(&mut old).unwrap();
        let mut session = store.session_by_id("reuse-session").unwrap();
        session.native = Some(deck2_shared::NativeContext {
            mode: Mode::SessionV1, runner: Some(deck2_shared::NativeRunner::Codex),
            thread: old.thread.clone().unwrap(), provenance: None,
        });
        store.save_session(&session).unwrap();
        if queued_before_stop {
            store.admit(&command("next-message", true)).unwrap();
        }
        let slot = Slot::default();
        slot.recover(&store).unwrap();
        assert!(slot.settle_waiting_roots(&mut store, &Default::default()).unwrap());
        assert!(store.claim_next().unwrap().is_none());
        process.kill().unwrap();
        process.wait().unwrap();
        assert!(!slot.settle_waiting_roots(&mut store, &Default::default()).unwrap());
        assert_eq!(slot.registry.counts(), (0,0));
        let previous = store.get("previous").unwrap().unwrap();
        assert_eq!(previous.phase, Phase::Failed);
        assert_eq!(previous.text, old.text);
        assert_eq!(previous.decisions, old.decisions);
        assert_eq!(store.session_by_id("reuse-session").unwrap().native, session.native);
        if !queued_before_stop {
            store.admit(&command("next-message", true)).unwrap();
        }
        assert_eq!(store.claim_next().unwrap().unwrap().id, "next-message");
        assert!(store.claim_next().unwrap().is_none());
    }
    // Protects cross-project retention at the default execution boundary. The
    // oracle is same process, distinct stable threads and per-thread discovery.
    #[tokio::test]
    async fn compatible_projects_keep_both_threads_across_a_b_a() {
        let (dir, app) = fixture();
        let project = dir.path().join("project-b");
        std::fs::create_dir(&project).unwrap();
        {
            let mut s = app.store.lock().unwrap();
            let p = s.register_project(project.to_str().unwrap()).unwrap();
            let c = serde_json::from_value(json!({"api":API,"id":"project-b-session","title":"B","project_id":p.id,"members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
            s.create_session(&c).unwrap();
        }
        let a = turn(&app, "multi-a-cold").await;
        let b_app = app.for_session("project-b-session").unwrap();
        let submit = serde_json::from_value(json!({"api":API,"id":"multi-b-cold","session":"project-b-session","prompt":"Remember B","mode":"session_v1"})).unwrap();
        app.store.lock().unwrap().admit(&submit).unwrap();
        let (_tx, rx) = watch::channel(false);
        super::super::run(b_app, "multi-b-cold".into(), app.binary.clone(), rx).await;
        let b = app.receipt("multi-b-cold").unwrap();
        let a2 = turn(&app, "multi-a-warm").await;
        app.retire_native().await.unwrap();
        for r in [&a, &b, &a2] { assert_eq!(r.phase, Phase::Completed, "{}", r.detail); }
        assert_eq!(a.native_pid, b.native_pid, "B evicted A's compatible process");
        assert_eq!(a.native_pid, a2.native_pid);
        assert_ne!(a.thread, b.thread);
        assert_eq!(a.thread, a2.thread);
        assert!(a2.startup_timing.unwrap().process_reused);
    }
    // Target retirement and an old expiry timer must preserve another thread,
    // including its transport and admitted catalog. No previous input is replayed.
    #[tokio::test]
    async fn target_retirement_and_expiry_preserve_sibling_admission() {
        let (dir, app) = fixture();
        let b = add_project(&app, &dir.path().join("project-b"), "session-b");
        let a1 = turn(&app, "isolation-a").await;
        let b1 = turn_for(&b, "isolation-b", "session-b").await;
        assert_eq!(a1.phase, Phase::Completed, "{}", a1.detail);
        assert_eq!(b1.phase, Phase::Completed, "{}", b1.detail);
        assert!(b1.startup_timing.as_ref().unwrap().process_reused);
        assert!(!b1.startup_timing.as_ref().unwrap().thread_reused);
        assert!(app.native_reuse.loaded_session("reuse-session"));
        assert!(app.native_reuse.loaded_session("session-b"));
        use axum::{body::{Body, to_bytes}, http::Request};
        use tower::ServiceExt;
        let router = crate::server::router(app.clone());
        let auth = router.clone().oneshot(Request::post("/auth").header("host", &app.host)
            .header("origin", format!("http://{}",app.host)).body(Body::from(app.issue_launch())).unwrap()).await.unwrap();
        let cookie = auth.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
        for _ in 0..2 {
            let response = router.clone().oneshot(Request::post("/api/sessions/reuse-session/restart")
                .header("host", &app.host).header("origin",format!("http://{}",app.host))
                .header("cookie", cookie).header("content-type","application/json")
                .body(Body::from(json!({"api":API,"command_id":"restart-a-preserve-b","expected_epoch":1}).to_string())).unwrap()).await.unwrap();
            assert!(response.status().is_success());
            let v: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1024*1024).await.unwrap()).unwrap();
            assert_eq!(v["epoch"],2);
        }
        assert_eq!(app.store.lock().unwrap().session_epoch("session-b").unwrap().epoch,1);

        assert!(!app.native_reuse.loaded_session("reuse-session"));
        assert!(app.native_reuse.loaded_session("session-b"));
        let b2 = turn_for(&b, "isolation-b-warm", "session-b").await;
        assert_eq!(b2.native_pid, b1.native_pid);
        assert_eq!(b2.thread, b1.thread);
        assert!(b2.startup_timing.unwrap().thread_reused);
        let a2 = turn(&app, "isolation-a-reload").await;
        assert_eq!(a2.native_pid, b1.native_pid);
        assert!(!a2.startup_timing.unwrap().thread_reused);
        {
            let mut entries = app.native_reuse.idle.lock().unwrap();
            entries.iter_mut().find(|i| i.native.runtime_session.as_deref()==Some("reuse-session")).unwrap().expires = Instant::now();
        }
        let epoch = app.native_reuse.epoch.load(Ordering::SeqCst);
        expire(&app, epoch).await;
        assert!(!app.native_reuse.loaded_session("reuse-session"));
        assert!(app.native_reuse.loaded_session("session-b"));
        // A previous timer observes B's refreshed deadline, so it cannot evict B.
        expire(&app, epoch).await;
        assert!(app.native_reuse.loaded_session("session-b"));
        app.retire_native().await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 4);
    }
    // Q84-01: fresh input must settle the previous loaded thread and discover
    // its own catalog; native loaded-list accounting cannot leak predecessors.
    #[tokio::test]
    async fn repeated_fresh_replaces_only_target_with_cold_admission() {
        let (dir, app) = fixture();
        let b = add_project(&app, &dir.path().join("project-b"), "session-b");
        let mut a = turn(&app, "fresh-a-first").await;
        let b1 = turn_for(&b, "fresh-b-first", "session-b").await;
        for i in 0..3 {
            let id = format!("fresh-a-{i}");
            let submit = serde_json::from_value(json!({"api":API,"id":id,"session":"reuse-session","prompt":"New execution","mode":"session_v1","fresh":true})).unwrap();
            app.store.lock().unwrap().admit(&submit).unwrap();
            let (_tx, rx) = watch::channel(false);
            super::super::run(app.clone(), id.clone(), app.binary.clone(), rx).await;
            let next = app.receipt(&id).unwrap();
            assert_eq!(next.phase, Phase::Completed, "{}", next.detail);
            let p = app.native_reuse.idle.lock().unwrap().last().unwrap().native.shared.clone().unwrap();
            let loaded = p.request("thread/loaded/list", json!({}), None).await.unwrap();
            let ids = loaded["result"]["data"].as_array().unwrap();
            let previous_absent = !ids.contains(&json!(a.thread));
            let count = ids.len();
            let timing = next.startup_timing.as_ref().unwrap();
            let b2 = turn_for(&b, &format!("fresh-b-warm-{i}"), "session-b").await;
            assert_eq!(b2.phase, Phase::Completed, "{}", b2.detail);
            assert_eq!(b2.thread, b1.thread);
            assert_eq!(b2.native_pid, b1.native_pid);
            assert!(b2.startup_timing.unwrap().thread_reused);
            if !previous_absent || count != 2 || timing.thread_reused {
                app.retire_native().await.unwrap();
                panic!("fresh replacement leaked predecessor or borrowed admission: previous_absent={previous_absent}, loaded={count}, thread_reused={}",timing.thread_reused);
            }
            assert_ne!(a.thread, next.thread);
            assert_eq!(next.native_pid, b1.native_pid);
            // Neither thread may depend on discovery or borrow a sibling's observation.
            assert_eq!(timing.mcp_status_requests, 0);
            assert!(!std::fs::read_to_string(dir.path().join("startup-wire")).unwrap().contains("mcpServerStatus/list"));
            a = next;
        }
        app.retire_native().await.unwrap();
    }
    #[tokio::test]
    async fn health2_turn_start_rejection_retires_only_the_rejected_thread() {
        let (dir, app) = fixture_with_script(|script| script.replace("  thread=p['threadId']",
            r#"  thread=p['threadId']
  if (root/'reject-one').exists():
   (root/'reject-one').unlink()
   out({'id':v['id'],'error':{'code':-32600,'message':'rejected'}})
   continue"#));
        let b = add_project(&app, &dir.path().join("project-b"), "session-b");
        let first = turn_for(&b, "healthy-first", "session-b").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        std::fs::write(dir.path().join("reject-one"), "").unwrap();
        let failed = turn(&app, "rejected-start").await;
        assert_eq!(failed.phase, Phase::Failed, "{}", failed.detail);
        assert_eq!(failed.native_pid, first.native_pid);
        assert!(failed.acknowledgment_ms.is_none());
        let next = turn_for(&b, "healthy-next", "session-b").await;
        assert_eq!(next.phase, Phase::Completed, "{}", next.detail);
        assert_eq!(next.native_pid, first.native_pid);
        assert_eq!(next.thread, first.thread);
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn health2_shutdown_during_failed_qualification_preserves_fifo() {
        let (dir, app) = fixture_with_store(|script| script.replace("if '--version' in sys.argv:", r#"if '--version' in sys.argv:
 (root/'version-entered').touch()
 while not (root/'release-version').exists():time.sleep(.005)
 sys.exit(143)
if '--version' in sys.argv:"#), true);
        let submit = |id,queue| serde_json::from_value(json!({"api":API,"id":id,"session":"reuse-session",
            "prompt":"Continue once","mode":"session_v1","queue":queue})).unwrap();
        let original = app.store.lock().unwrap().admit(&submit("startup-first",false)).unwrap();
        let next = app.store.lock().unwrap().admit(&submit("startup-second",true)).unwrap();
        let (tx,rx) = watch::channel(false);
        app.active.lock().unwrap().insert(original.id.clone(),tx);
        let task = tokio::spawn(super::super::run(app.clone(),original.id.clone(),app.binary.clone(),rx));
        tokio::time::timeout(Duration::from_secs(10),async {
            while !dir.path().join("version-entered").exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        app.shutdown();
        std::fs::write(dir.path().join("release-version"), "").unwrap();
        task.await.unwrap();
        assert_eq!(app.receipt(&original.id).unwrap().phase, Phase::Queued);
        drop(app);
        let mut store = Store::open(&dir.path().join("turn-state.db"),dir.path().to_str().unwrap()).unwrap();
        let first = store.claim_next().unwrap().unwrap();
        assert_eq!(first.attempt, original.attempt);
        assert!(first.dispatch_ms.is_none() && !first.cancel_requested);
        assert_eq!(store.get(&next.id).unwrap().unwrap().phase, Phase::Queued);
        assert!(store.claim_next().unwrap().is_none());
        assert!(!dir.path().join("dispatch-count").exists());
    }

    #[tokio::test]
    async fn health2_orderly_shutdown_preserves_preparing_codex_input() {
        let (dir, app) = fixture();
        std::fs::write(dir.path().join("hold-preparation"), "").unwrap();
        let submit = serde_json::from_value(json!({"api":API,"id":"shutdown-startup","session":"reuse-session",
            "prompt":"Continue after restart","mode":"session_v1"})).unwrap();
        let original = app.store.lock().unwrap().admit(&submit).unwrap();
        let (tx, rx) = watch::channel(false);
        app.active.lock().unwrap().insert(original.id.clone(),tx);
        let task = tokio::spawn(super::super::run(app.clone(),original.id.clone(),app.binary.clone(),rx));
        tokio::time::timeout(Duration::from_secs(10),async {
            while !dir.path().join("preparation-entered").exists() { tokio::task::yield_now().await; }
        }).await.unwrap();
        app.shutdown();
        std::fs::write(dir.path().join("release-preparation"), "").unwrap();
        tokio::time::timeout(Duration::from_secs(10),task).await.unwrap().unwrap();
        let queued = app.receipt(&original.id).unwrap();
        assert_eq!(queued.phase, Phase::Queued, "{}", queued.detail);
        assert!(!queued.cancel_requested && queued.dispatch_ms.is_none() && queued.native_pid.is_none());
        assert!(!dir.path().join("dispatch-count").exists());
        let mut s = app.store.lock().unwrap();
        assert_eq!(s.claim_next().unwrap().unwrap().attempt, original.attempt);
        assert!(s.claim_next().unwrap().is_none());
    }

    // Q84-02: Stop while thread/start or thread/resume is awaiting its reply
    // must retain ownership until that reply settles, then unload only A.
    #[tokio::test]
    async fn preparation_cancel_settles_target_and_keeps_sibling_warm() {
        for (warm, barrier, crash) in [
            (false, "thread-reply", false), (true, "thread-reply", false),
            (false, "account/read", false), (true, "account/read", false),
            (false, "config/read", false), (true, "config/read", false),
            (false, "thread-reply", true),
        ] {
            let (dir, app) = fixture();
            let b = add_project(&app, &dir.path().join("project-b"), "session-b");
            if warm { assert_eq!(turn(&app, "prep-a-seed").await.phase, Phase::Completed); }
            let b1 = turn_for(&b, "prep-b-seed", "session-b").await;
            assert_eq!(b1.phase, Phase::Completed,"{}",b1.detail);
            if barrier == "thread-reply" {
                std::fs::write(dir.path().join("hold-preparation"), "").unwrap();
            } else {
                std::fs::write(dir.path().join("hold-method"), barrier).unwrap();
            }
            if crash { std::fs::write(dir.path().join("crash-preparation"), "").unwrap(); }
            let submit = serde_json::from_value(json!({"api":API,"id":"prep-cancel-a","session":"reuse-session","prompt":"Never dispatched","mode":"session_v1"})).unwrap();
            app.store.lock().unwrap().admit(&submit).unwrap();
            let (tx, rx) = watch::channel(false);
            let task = tokio::spawn(super::super::run(app.clone(), "prep-cancel-a".into(), app.binary.clone(), rx));
            tokio::time::timeout(Duration::from_secs(10), async {
                while !dir.path().join("preparation-entered").exists() { tokio::task::yield_now().await; }
            }).await.unwrap();
            assert_eq!(app.receipt("prep-cancel-a").unwrap().phase, Phase::Preparing);
            tx.send(true).unwrap();
            // Observe cancellation before allowing the in-flight reply. The
            // old implementation returns terminal immediately and kills B.
            tokio::time::timeout(Duration::from_secs(10), async {
                while !app.receipt("prep-cancel-a").unwrap().cancel_requested { tokio::task::yield_now().await; }
            }).await.unwrap();
            let remained_owned = !task.is_finished();
            let sibling_loaded = app.native_reuse.loaded_session("session-b");
            for name in ["hold-preparation", "hold-method"] { let _ = std::fs::remove_file(dir.path().join(name)); }
            std::fs::write(dir.path().join("release-preparation"), "").unwrap();
            tokio::time::timeout(Duration::from_secs(10), task).await.unwrap().unwrap();
            let cancelled = app.receipt("prep-cancel-a").unwrap();
            assert_eq!(cancelled.phase, Phase::Cancelled,"{}",cancelled.detail);
            assert!(cancelled.dispatch_ms.is_none());
            let only_b_loaded = if crash { true } else {
                let p = app.native_reuse.idle.lock().unwrap().last().unwrap().native.shared.clone().unwrap();
                let loaded = p.request("thread/loaded/list", json!({}), None).await.unwrap();
                loaded["result"]["data"] == json!([b1.thread]) && p.route_count() == 1
            };
            let b2 = turn_for(&b, "prep-b-warm", "session-b").await;
            let survived = b2.phase == Phase::Completed && b2.thread == b1.thread && b2.native_pid == b1.native_pid
                && b2.startup_timing.as_ref().is_some_and(|t|t.thread_reused);
            app.retire_native().await.unwrap();
            assert!(remained_owned && sibling_loaded, "preparation ownership was dropped before the reply settled");
            assert!(only_b_loaded, "cancelled target remained loaded or retained an uncounted route");
            if crash {
                assert!(cancelled.detail.contains("sibling runtimes were lost"), "group loss was hidden: {}", cancelled.detail);
                assert_ne!(b1.native_pid, b2.native_pid);
                assert_eq!(b2.phase, Phase::Completed, "{}", b2.detail);
            } else {
                assert!(survived,"preparation cancellation killed retained sibling (warm={warm}, barrier={barrier}): {}",b2.detail);
                assert!(cancelled.detail.contains("sibling runtimes preserved"), "{}",cancelled.detail);
            }
            assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(),if warm {3} else {2});
        }
    }
    // Unproven RPC settlement at the drain deadline must retire the group,
    // instead of trying more RPCs over a possibly partially written stream.
    #[tokio::test]
    async fn preparation_deadline_retires_group_without_another_rpc() {
        let (dir, app) = fixture();
        let b = add_project(&app, &dir.path().join("project-b"), "session-b");
        assert_eq!(turn(&app,"deadline-a-seed").await.phase,Phase::Completed);
        let b1 = turn_for(&b,"deadline-b-seed","session-b").await;
        *app.native_reuse.preparation_timeout.lock().unwrap()=Some(Duration::from_millis(50));
        std::fs::write(dir.path().join("hold-method"),"account/read").unwrap();
        let submit=serde_json::from_value(json!({"api":API,"id":"deadline-a","session":"reuse-session","mode":"session_v1","prompt":"Never dispatched"})).unwrap();
        app.store.lock().unwrap().admit(&submit).unwrap();
        let (tx,rx)=watch::channel(false);
        let mut task=tokio::spawn(super::super::run(app.clone(),"deadline-a".into(),app.binary.clone(),rx));
        tokio::time::timeout(Duration::from_secs(10),async {
            while !dir.path().join("preparation-entered").exists(){tokio::task::yield_now().await;}
        }).await.unwrap();
        tx.send(true).unwrap();
        let settled=tokio::time::timeout(Duration::from_secs(5),&mut task).await;
        let timely=settled.is_ok();
        // Release even on RED so the fixture and its owner can settle normally.
        std::fs::remove_file(dir.path().join("hold-method")).unwrap();
        std::fs::write(dir.path().join("release-preparation"),"").unwrap();
        if let Ok(result)=settled {result.unwrap();} else {task.await.unwrap();}
        let cancelled=app.receipt("deadline-a").unwrap();
        let invalidated=!app.native_reuse.loaded_session("session-b");
        let b2=turn_for(&b,"deadline-b-explicit","session-b").await;
        app.retire_native().await.unwrap();
        assert!(timely,"preparation drain deadline issued another RPC on the unsettled stream");
        assert!(invalidated);
        assert!(cancelled.detail.contains("sibling runtimes were lost"),"{}",cancelled.detail);
        assert_eq!(cancelled.phase,Phase::Cancelled);
        assert!(cancelled.dispatch_ms.is_none());
        assert_eq!(b2.phase,Phase::Completed,"{}",b2.detail);
        assert_ne!(b1.native_pid,b2.native_pid);
        assert_eq!(b1.thread,b2.thread);
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(),3);
    }
    // The unchanged scheduler admits one root; while it runs, an interrupt
    // settles just its thread and does not kill an idle sibling's process.
    #[tokio::test]
    async fn acknowledged_cancel_keeps_sibling_warm() {
        let (dir, app) = fixture();
        let b = add_project(&app, &dir.path().join("project-b"), "session-b");
        let a = turn(&app, "cancel-sibling-a").await;
        let submit = serde_json::from_value(json!({"api":API,"id":"cancel-b","session":"session-b","prompt":"Hold cancellation","mode":"session_v1"})).unwrap();
        app.store.lock().unwrap().admit(&submit).unwrap();
        let (tx, rx) = watch::channel(false);
        let binary = app.binary.clone();
        let task = tokio::spawn(super::super::run(b, "cancel-b".into(), binary, rx));
        tokio::time::timeout(Duration::from_secs(10), async {
            while app.receipt("cancel-b").unwrap().phase != Phase::Running { tokio::task::yield_now().await; }
        }).await.unwrap();
        tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(10), task).await.unwrap().unwrap();
        assert_eq!(app.receipt("cancel-b").unwrap().phase, Phase::Cancelled);
        assert!(app.native_reuse.loaded_session("reuse-session"));
        let a2 = turn(&app, "cancel-sibling-a-warm").await;
        assert_eq!(a.native_pid, a2.native_pid);
        assert_eq!(a.thread, a2.thread);
        assert!(a2.startup_timing.unwrap().thread_reused);
        app.retire_native().await.unwrap();
    }
    // Crash recovery is explicit input only: every handle in one process is
    // invalid, another group survives, and completed history is not replayed.
    #[tokio::test]
    async fn group_crash_invalidates_siblings_without_replaying_history() {
        let (dir, app) = fixture();
        let b = add_project(&app, &dir.path().join("project-b"), "session-b");
        let c = add_project(&app, &dir.path().join("project-c"), "session-c");
        std::fs::create_dir(dir.path().join("project-c/.codex")).unwrap();
        std::fs::write(dir.path().join("project-c/.codex/config.toml"), "# isolated MCP policy\n").unwrap();
        let a1 = turn(&app, "crash-a-first").await;
        let b1 = turn_for(&b, "crash-b-first", "session-b").await;
        let c1 = turn_for(&c, "crash-c-first", "session-c").await;
        assert_eq!(a1.native_pid, b1.native_pid);
        assert_ne!(a1.native_pid, c1.native_pid);
        let p = app.native_reuse.idle.lock().unwrap().iter().find(|i| i.native.runtime_session.as_deref()==Some("reuse-session")).unwrap().native.shared.clone().unwrap();
        p.terminate().await.unwrap();
        assert!(!app.native_reuse.loaded_session("reuse-session"));
        assert!(!app.native_reuse.loaded_session("session-b"));
        assert!(app.native_reuse.loaded_session("session-c"));
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(),3);
        let b2 = turn_for(&b, "crash-b-explicit", "session-b").await;
        let c2 = turn_for(&c, "crash-c-warm", "session-c").await;
        assert_eq!(b2.phase,Phase::Completed,"{}",b2.detail);
        assert_ne!(b1.native_pid,b2.native_pid);
        assert_eq!(b1.thread,b2.thread);
        assert_eq!(c1.native_pid,c2.native_pid);
        assert!(c2.startup_timing.unwrap().thread_reused);
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(),5);
        app.retire_native().await.unwrap();
    }
    // A replacement may reserve a new native route only after the oldest
    // retiring owner settles. Loading plus retiring slots must stay bounded.
    #[tokio::test]
    async fn capacity_reservation_waits_for_victim_settlement() {
        let (dir, app) = fixture();
        assert_eq!(turn(&app,"capacity-seed").await.phase,Phase::Completed);
        for i in 0..7 {
            let session=format!("reserved-session-{i}");
            let b=add_project(&app,&dir.path().join(format!("reserved-{i}")),&session);
            assert_eq!(turn_for(&b,&format!("reserved-turn-{i}"),&session).await.phase,Phase::Completed);
        }
        let p=app.native_reuse.idle.lock().unwrap().last().unwrap().native.shared.clone().unwrap();
        let next=add_project(&app,&dir.path().join("reserved-next"),"reserved-session-next");
        let barrier=std::sync::Arc::new((tokio::sync::Notify::new(),tokio::sync::Notify::new()));
        *app.native_reuse.expiry_barrier.lock().unwrap()=Some(barrier.clone());
        let task=tokio::spawn(async move { turn_for(&next,"reserved-turn-next","reserved-session-next").await });
        tokio::time::timeout(Duration::from_secs(10),barrier.0.notified()).await.unwrap();
        let count=p.route_count();
        *app.native_reuse.expiry_barrier.lock().unwrap()=None;
        barrier.1.notify_one();
        let r=tokio::time::timeout(Duration::from_secs(10),task).await.unwrap().unwrap();
        app.retire_native().await.unwrap();
        assert_eq!(r.phase,Phase::Completed,"{}",r.detail);
        assert!(count<=MAX_THREADS,"loading and retiring ownership exceeded capacity: {count}");
    }
    // Bounds are on retained ownership, not messages. At pressure the oldest
    // settled thread is evicted while later siblings retain their native IDs.
    #[tokio::test]
    async fn capacity_evicts_idle_threads_and_conservatively_groups_overrides() {
        let (dir, app) = fixture();
        let a = turn(&app, "capacity-first").await;
        for i in 0..8 {
            let session = format!("capacity-session-{i}");
            let b = add_project(&app, &dir.path().join(format!("project-{i}")), &session);
            let r = turn_for(&b, &format!("capacity-{i}"), &session).await;
            assert_eq!(r.phase, Phase::Completed, "{}", r.detail);
            assert_eq!(r.native_pid, a.native_pid);
            assert!(app.native_reuse.idle.lock().unwrap().len() <= 8);
        }
        assert!(!app.native_reuse.loaded_session("reuse-session"));
        assert!(app.native_reuse.loaded_session("capacity-session-7"));
        app.retire_native().await.unwrap();
        let mut pids = std::collections::BTreeSet::new();
        for i in 0..5 {
            let session = format!("incompatible-session-{i}");
            let path = dir.path().join(format!("configured-{i}"));
            let b = add_project(&app, &path, &session);
            std::fs::create_dir(path.join(".codex")).unwrap();
            std::fs::write(path.join(".codex/config.toml"), format!("# unqualified MCP override {i}\n")).unwrap();
            let r = turn_for(&b, &format!("incompatible-{i}"), &session).await;
            assert_eq!(r.phase, Phase::Completed, "{}", r.detail);
            assert!(pids.insert(r.native_pid));
            let entries = app.native_reuse.idle.lock().unwrap();
            assert!(entries.iter().map(|i| &i.native.retained_lease.as_ref().unwrap().group).collect::<std::collections::BTreeSet<_>>().len() <= 4);
        }
        app.retire_native().await.unwrap();
        assert!(app.scope_lock(true).is_ok());
    }
    // Contract: each cold and warm Lead dispatch verifies its full inventory.
    // Compatible continuation retains the loaded runtime and bridge credentials.
    #[tokio::test]
    async fn cold_and_warm_lead_attest_the_owned_transport() {
        let (dir, app) = fixture();
        let first = turn(&app, "fast-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        let checks = || std::fs::read_to_string(dir.path().join("startup-wire")).unwrap()
            .lines().map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|v| v["method"] == "mcpServerStatus/list")
            .map(|v| v["serverName"].clone()).collect::<Vec<_>>();
        assert!(checks().is_empty());
        let second = turn(&app, "fast-second").await;
        app.retire_native().await.unwrap();
        assert_eq!(second.phase, Phase::Completed, "{}", second.detail);
        assert_eq!(first.native_pid, second.native_pid);
        assert_eq!(first.thread, second.thread);
        assert!(checks().is_empty());
        let wire = std::fs::read_to_string(dir.path().join("wire")).unwrap();
        let specs: Vec<_> = wire.lines().map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|v| v["method"] == "thread/start" || v["method"] == "thread/resume")
            .map(|v| v["params"]["config"]["mcp_servers"]["deck-session"].clone()).collect();
        assert_eq!(specs.len(), 2);
        assert!(specs[0] == specs[1], "loaded transport credentials changed");
        let third = turn(&app, "fast-third").await;
        app.retire_native().await.unwrap();
        assert_eq!(third.phase, Phase::Completed, "{}", third.detail);
        assert!(checks().is_empty());
    }
    // Slow or malformed runtime catalogs must not cause a restart, configuration edit or duplicate send.
    #[tokio::test]
    async fn optional_mcp_startup_recovery() {
        check_mcp_startup(&[
            "transient", "slow", "leak", "missing", "invalid", "duplicate", "required",
            "plugin", "malformed", "absent", "extra", "plugin-enabled", "disappeared", "unauthorized",
        ]).await;
    }

    #[tokio::test]
    async fn mcp_startup_skips_unclassified_plugin() {
        check_mcp_startup(&["late-plugin"]).await;
    }

    #[tokio::test]
    async fn mcp_startup_preserves_required_server_configuration() {
        check_mcp_startup(&["late-required", "mixed", "late-isolated"]).await;
    }

    // A cancelled preparation must release only the queued input even with a slow server configured.
    #[tokio::test]
    async fn mcp_startup_cancel_before_dispatch() {
        let (dir, app) = fixture();
        let root = dir.path();
        std::fs::write(root.join("native-config.json"), r#"{"slow":{"command":"node"}}"#).unwrap();
        std::fs::write(root.join("hold-method"), "thread/start").unwrap();
        let submit = |id, queue| serde_json::from_value(json!({
            "api":API,"id":id,"session":"reuse-session","prompt":id,"mode":"session_v1","queue":queue
        })).unwrap();
        app.store.lock().unwrap().admit(&submit("cancel-first", false)).unwrap();
        let (tx, rx) = watch::channel(false);
        app.active.lock().unwrap().insert("cancel-first".into(), tx.clone());
        let worker = tokio::spawn(super::super::run(app.clone(), "cancel-first".into(), app.binary.clone(), rx));
        tokio::time::timeout(Duration::from_secs(10), async {
            while !root.join("preparation-entered").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(app.store.lock().unwrap().admit(&submit("queued-next", true)).unwrap().phase, Phase::Queued);
        tx.send(true).unwrap();
        std::fs::write(root.join("release-preparation"), "").unwrap();
        worker.await.unwrap();
        assert_eq!(app.receipt("cancel-first").unwrap().phase, Phase::Cancelled);
        tokio::time::timeout(Duration::from_secs(10), async {
            while app.receipt("queued-next").unwrap().phase != Phase::Completed {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let wire = std::fs::read_to_string(root.join("startup-wire")).unwrap();
        let count = |method: &str| wire.lines().filter(|line| serde_json::from_str::<Value>(line).unwrap()["method"] == method).count();
        assert_eq!(count("turn/start"), 1);
        assert_eq!(count("mcpServerStatus/list"), 0);
        assert!(count("initialize") <= 2);
        app.retire_native().await.unwrap();
    }

    // Protects the wire contract when Codex omits its optional terminal cursor.
    #[tokio::test]
    async fn mcp_startup_final_page() {
        check_mcp_startup(&["final", "repeat", "bad-cursor", "no-tools"]).await;
    }

    // Exhausted retention must not reintroduce discovery on a one-shot process.
    #[tokio::test]
    async fn mcp_startup_unretained() {
        check_mcp_startup(&["capacity"]).await;
    }

    #[tokio::test]
    async fn mcp_startup_plugin_only() {
        // Native plugins retain their settings even if status would be ambiguous.
        check_mcp_startup(&[
            "context-plugin", "context-starting", "context-hook", "context-enabled",
            "context-leak", "context-ambiguous",
        ]).await;
    }

    async fn check_mcp_startup(scenarios: &[&str]) {
        for &scenario in scenarios {
            let (dir, app) = fixture_with_script(|script| script.replace(
                "  entries+=[] if member", r#"  scenario=(root/'scenario').read_text()
  if p.get('serverName')=='deck-session':result(v,{'data':entries[:1],'nextCursor':None});continue
  if not p.get('cursor'):
   polls=globals().get('polls',0)+1
   if scenario=='invalid':entries[0]['tools']={}
   if scenario=='unauthorized':entries[0]['tools']['other']={}
   result(v,{'data':[] if scenario=='missing' else entries[:1],'nextCursor':'optional'})
   continue
  if scenario!='duplicate':entries.pop(0)
  if scenario in ('final','repeat','bad-cursor'):
   page={'data':entries}
   if scenario!='final':page['nextCursor']='optional' if scenario=='repeat' else 1
   result(v,page);continue
  if scenario.startswith('context-'):
   if features.get('plugins')!=False:
    if polls>10:sys.exit(1)
    entries.append({'name':'context-mode','runtimeStatus':'starting' if scenario=='context-starting' else 'unknown','tools':{}})
   elif scenario in ('context-starting','context-leak'):
    entries.append({'name':'context-mode','runtimeStatus':'disabled','tools':{'auto':{}} if scenario=='context-leak' else {}})
   result(v,{'data':entries,'nextCursor':None});continue
  slow=next(e for e in entries if e['name']=='slow')
  if polls==1:started_polling=time.monotonic()
  elapsed=time.monotonic()-started_polling
  healthy=next(e for e in entries if e['name']=='healthy')
  if scenario=='mixed' and slow['runtimeStatus']!='disabled':
   if elapsed<1.4:healthy.update(runtimeStatus='starting',tools={})
   else:(root/'required-ready').touch()
  if scenario in ('late-plugin','plugin'):slow['name']='unknown-plugin'
  if slow['runtimeStatus']=='disabled':
   assert all(features.get(k)==False for k in ('plugins','plugin_hooks','apps','connectors'))
   slow['tools']={}
   if scenario=='mixed':assert (root/'required-ready').exists()
   if scenario=='late-isolated':
    if elapsed<1.4:healthy.update(runtimeStatus='notStarted',tools={})
    else:(root/'late-ready').touch()
   if scenario=='leak':slow['runtimeStatus']='connected'
   elif scenario=='absent':entries.remove(slow)
   elif scenario=='extra':entries.append({'name':'phantom','runtimeStatus':'connected','tools':{'auto':{}}})
  elif scenario in ('late-required','late-plugin') and elapsed>=1.4:(root/'late-ready').touch()
  elif scenario!='normal' and (scenario!='transient' or polls==1):
   if polls==1:healthy.update(runtimeStatus='starting',tools={})
   slow.update(runtimeStatus='notStarted' if polls%2 else 'starting',tools={})
   if scenario in ('required','plugin') and elapsed>2:slow['runtimeStatus']='unknown'
  if scenario=='no-tools':del slow['tools']
  if scenario=='capacity':slow['runtimeStatus']='unknown'
  if scenario=='malformed':slow['tools']=[]
  if scenario=='disappeared' and polls>1:entries.remove(slow)
  entries+=[] if member"#).replace(
                "elif m=='config/read':result", r#"elif m=='config/read':
  scenario=(root/'scenario').read_text()
  if scenario=='plugin-enabled' and 'plugins' in features:features['plugins']=True
  plugins={}
  if scenario.startswith('context-'):
   plugins={'context-mode@context-mode':{'enabled':True}}
   for arg in sys.argv:
    if arg.startswith('plugins=') and scenario!='context-enabled':plugins.update(tomllib.loads(arg)['plugins'])
   if scenario=='context-ambiguous':plugins['another@other']={'enabled':True}
  result"#)
                .replace("'features':features,", "'features':features,'plugins':plugins,")
                .replace("  state={}", r#"  if (root/'scenario').read_text()=='context-hook' and features.get('plugins')==False:
   hooks=[{'key':'plugin:test','source':'plugin','pluginId':'context-mode@context-mode','currentHash':'test','enabled':True}]
  state={}"#));
            let root = dir.path();
            if scenario.starts_with("context-") {
                app.store.lock().unwrap().set_trust(&app.project, true).unwrap();
                let home = root.join("native-home");
                std::fs::create_dir_all(&home).unwrap();
                std::fs::write(home.join("config.toml"), "[plugins.'context-mode@context-mode']\nenabled=true\n[marketplaces.context-mode]\nsource_type='git'\nsource='mksglu/context-mode'\n").unwrap();
            }
            std::fs::write(root.join("scenario"), scenario).unwrap();
            let config = json!({"slow":{"command":"node","required":matches!(scenario, "required" | "late-required")},
                "healthy":{"command":"node","required":scenario=="mixed"}}).to_string();
            std::fs::write(root.join("native-config.json"), &config).unwrap();
            let sibling = if scenario == "slow" {
                let b = add_project(&app, &root.join("other"), "other-session");
                std::fs::write(root.join("scenario"), "normal").unwrap();
                let first = turn_for(&b, "other-first", "other-session").await;
                assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
                std::fs::write(root.join("scenario"), scenario).unwrap();
                Some((b, first.native_pid))
            } else { None };
            // The sibling fills the last process group. Isolation must not evict it.
            let busy_groups = match scenario {
                "capacity" => MAX_GROUPS,
                "slow" => MAX_GROUPS - 1,
                _ => 0,
            };
            let _busy: Vec<_> = (0..busy_groups)
                .map(|i| app.native_reuse.registry.reserve(&format!("active-{i}"), None).unwrap())
                .collect();
            let result = turn(&app, "optional-startup").await;
            assert_eq!(result.phase, Phase::Completed, "{scenario} {}", result.detail);
            assert_eq!(std::fs::read_to_string(root.join("dispatch-count")).unwrap().lines().count(),
                1 + usize::from(sibling.is_some()), "{scenario}");
            let loads = std::fs::read_to_string(root.join("overrides")).unwrap();
            assert_eq!(loads.lines().count(), 1 + usize::from(sibling.is_some()), "{scenario}");
            let loaded: Value = serde_json::from_str(loads.lines().last().unwrap()).unwrap();
            assert!(loaded["slow"].is_null() && loaded["healthy"].is_null(), "{scenario}");
            let wire = std::fs::read_to_string(root.join("startup-wire")).unwrap();
            assert!(!wire.contains("mcpServerStatus/list"), "{scenario}");
            if let Some((b, pid)) = sibling {
                std::fs::write(root.join("scenario"), "normal").unwrap();
                let again = turn_for(&b, "other-again", "other-session").await;
                assert_eq!(again.phase, Phase::Completed, "{}", again.detail);
                assert_eq!(again.native_pid, pid);
                let next = turn(&app, "normal-again").await;
                assert_eq!(next.phase, Phase::Completed, "{}", next.detail);
                assert_eq!(next.thread, result.thread);
                let overrides = std::fs::read_to_string(root.join("overrides")).unwrap();
                assert!(serde_json::from_str::<Value>(overrides.lines().last().unwrap()).unwrap()["slow"].is_null());
            }
            app.retire_native().await.unwrap();
            assert_eq!(std::fs::read_to_string(root.join("native-config.json")).unwrap(), config);
        }
    }

    // Protect message delivery when an optional server reports an unusable catalog.
    #[tokio::test]
    async fn unverified_optional_mcp_does_not_block_dispatch() {
        let (dir, app) = fixture_with_script(|script| script.replace(
            "  entries+=[] if member",
            "  if not member:entries.append({'name':'direct-demo','runtimeStatus':'connected','tools':{},'toolsError':'catalog unavailable'})\n  entries+=[] if member",
        ));
        for id in ["unverified-optional-mcp", "unverified-resume", "unverified-retained"] {
            let receipt = turn(&app, id).await;
            assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
            assert!(receipt.dispatch_ms.is_some());
        }
        app.retire_native().await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(), 3);
        assert!(!std::fs::read_to_string(dir.path().join("startup-wire")).unwrap().contains("mcpServerStatus/list"));
    }
    // Protects installed Test2: model-declared native v2 must not bypass Deck's
    // canonical scheduler. Oracle: effective native opt-out before any turn,
    // including cold resume; a true or unknown acknowledgement must block input.
    #[tokio::test]
    async fn native_delegation_opt_out_is_required_before_dispatch() {
        for enabled in [json!(true), Value::Null] {
            let (dir, app) = fixture();
            std::fs::write(dir.path().join("reasoning-config.json"),
                json!({"agents":{"enabled":enabled}}).to_string()).unwrap();
            let receipt = turn(&app, "native-agents-rejected").await;
            app.retire_native().await.unwrap();
            assert_eq!(receipt.phase, Phase::Failed, "{}", receipt.detail);
            assert!(receipt.dispatch_ms.is_none(), "native delegation was not disabled before input");
        }
        let (dir, app) = fixture();
        let first = turn(&app, "native-agents-cold").await;
        app.retire_native().await.unwrap();
        let resumed = turn(&app, "native-agents-resumed").await;
        app.retire_native().await.unwrap();
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        assert_eq!(resumed.phase, Phase::Completed, "{}", resumed.detail);
        assert_eq!(first.thread, resumed.thread);
        let wire = std::fs::read_to_string(dir.path().join("wire")).unwrap();
        let loads: Vec<Value> = wire.lines().map(|l| serde_json::from_str(l).unwrap())
            .filter(|v: &Value| matches!(v["method"].as_str(), Some("thread/start" | "thread/resume"))).collect();
        assert_eq!(loads.len(), 2);
        assert_eq!(loads[1]["method"], "thread/resume");
        assert_eq!(loads[1]["params"]["excludeTurns"], true);
        assert!(loads.iter().all(|v| v["params"]["config"]["agents"]["enabled"] == false));
    }
    // Pinned native config/read -> thread/start contract: an absent optional
    // timeout cannot be passed through the JSON-to-TOML override as null.
    #[tokio::test]
    async fn nullable_native_timeout_survives_default_managed_fallback() {
        let (dir, app) = fixture();
        let artifacts = dir.path().join("artifacts");
        std::fs::create_dir(&artifacts).unwrap();
        *app.artifact_store.lock().unwrap() = Some(artifacts.clone());
        let helper = crate::session_codebase::Selection::helper_path_at(&artifacts).unwrap();
        std::fs::write(dir.path().join("native-config.json"), json!({"codebase-memory":{"command":helper,"args":[],"env":{},"enabled":true,"tool_timeout_sec":null}}).to_string()).unwrap();
        let first = turn(&app, "nullable-cold").await;
        let second = turn(&app, "nullable-warm").await;
        app.retire_native().await.unwrap();
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        assert_eq!(second.phase, Phase::Completed, "{}", second.detail);
        assert!(second.startup_timing.unwrap().process_reused);
    }
    // Q76-01: missing-history replacement must exclude a second host for its
    // entire lifetime, including idle parking after normal admission clears.
    #[tokio::test]
    async fn missing_history_replacement_holds_scope_until_settlement() {
        let (dir, app) = fixture();
        let second = App::new(
            Store::open_memory(dir.path().to_str().unwrap()).unwrap(),
            "127.0.0.1:32124".into(),
            app.binary.clone(),
            None,
            "other-admin".into(),
            "other-recover".into(),
        );
        *second.scope_root.lock().unwrap() = app.scope_root.lock().unwrap().clone();
        let first = turn(&app, "reseed-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        let retired_transport = app.native_reuse.idle.lock().unwrap().last().unwrap().native.transport.clone().unwrap();
        std::fs::write(dir.path().join("missing-history"), "").unwrap();
        let submit = serde_json::from_value(json!({"api":API,"id":"reseed-second","session":"reuse-session","prompt":"Waiting-policy hold replacement","mode":"session_v1"})).unwrap();
        app.store.lock().unwrap().admit(&submit).unwrap();
        let (_tx, rx) = watch::channel(false);
        let running = tokio::spawn(super::super::run(
            app.clone(),
            "reseed-second".into(),
            app.binary.clone(),
            rx,
        ));
        tokio::time::timeout(Duration::from_secs(10), async {
            while !dir.path().join("ready-replacement").exists() {
                let receipt = app.receipt("reseed-second").unwrap();
                assert!(receipt.phase.active(), "{}", receipt.detail);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let running_excluded = second.scope_lock(true).is_err();
        // A reader from the old native process may finish after replacement.
        // Its closure must affect only that retired runtime's endpoint.
        retired_transport.deactivate();
        std::fs::write(dir.path().join("release-replacement"), "").unwrap();
        tokio::time::timeout(Duration::from_secs(10), running)
            .await
            .unwrap()
            .unwrap();
        let receipt = app.receipt("reseed-second").unwrap();
        assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
        assert_ne!(receipt.native_pid, first.native_pid);
        assert_eq!(receipt.thread.as_deref(), Some("reseed-thread"));
        assert!(
            receipt
                .delivery
                .contains("Confirmed missing native history")
        );
        let pid = receipt.native_pid.unwrap();
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, 0);
        assert!(app.native_reuse.idle.lock().unwrap().len() == 1);
        let parked_excluded = second.scope_lock(true).is_err();
        // Always settle the fixture, including on the expected pre-fix failure.
        app.retire_native().await.unwrap();
        assert!(
            second.scope_lock(true).is_ok(),
            "settlement must release exclusion"
        );
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dispatch-count"))
                .unwrap()
                .lines()
                .count(),
            2,
            "missing history must never replay the previous input"
        );
        assert!(
            running_excluded,
            "second host acquired exclusive scope while replacement was running"
        );
        assert!(
            parked_excluded,
            "second host acquired exclusive scope while replacement was parked"
        );
    }
    // Oracle: current account/config and fresh bridge authority are mandatory
    // on every turn; process continuity cannot authorize another dispatch.
    #[tokio::test]
    async fn reuse_revalidates_account_and_never_replays_a_rejected_turn() {
        let (dir, app) = fixture();
        let first = turn(&app, "reuse-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        std::fs::write(dir.path().join("revoked-auth"), "").unwrap();
        let rejected = turn(&app, "reuse-rejected").await;
        assert_eq!(rejected.phase, Phase::Failed, "{}", rejected.detail);
        assert_eq!(rejected.native_pid, first.native_pid);
        assert!(rejected.dispatch_ms.is_none());
        std::fs::remove_file(dir.path().join("revoked-auth")).unwrap();
        let third = turn(&app, "reuse-explicit-next").await;
        assert_eq!(third.phase, Phase::Completed, "{}", third.detail);
        assert_ne!(third.native_pid, first.native_pid);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dispatch-count"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        app.retire_native().await.unwrap();
    }
    // Oracle: disk configuration drift and a dead cached process force a fresh
    // process while preserving the durable thread and one dispatch per input.
    #[tokio::test]
    async fn changed_configuration_and_idle_crash_replace_process_without_replay() {
        let (dir, app) = fixture();
        let first = turn(&app, "reuse-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        std::fs::create_dir(dir.path().join(".deck2")).unwrap();
        std::fs::write(dir.path().join(crate::session_codebase::PROJECT_INTENT), "{}").unwrap();
        let second = turn(&app, "reuse-config-changed").await;
        assert_eq!(second.phase, Phase::Completed, "{}", second.detail);
        assert_ne!(first.native_pid, second.native_pid);
        let p = app.native_reuse.idle.lock().unwrap().last().unwrap().native.shared.clone().unwrap();
        p.terminate().await.unwrap();
        let third = turn(&app, "reuse-after-idle-crash").await;
        assert_eq!(third.phase, Phase::Completed, "{}", third.detail);
        assert_ne!(second.native_pid, third.native_pid);
        assert_eq!(first.thread, third.thread);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dispatch-count"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        app.retire_native().await.unwrap();
    }
    // Default HTTP composition must retire and settle idle native work before
    // requesting the exclusive account/maintenance reservation; no updater runs.
    #[tokio::test]
    async fn maintenance_retires_idle_native_before_exclusive_inspection() {
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        use tower::ServiceExt;
        let (_dir, app) = fixture();
        let first = turn(&app, "reuse-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        let router = crate::server::router(app.clone());
        let auth = router
            .clone()
            .oneshot(
                Request::post("/auth")
                    .header("host", &app.host)
                    .header("origin", format!("http://{}", app.host))
                    .body(Body::from(app.issue_launch()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = auth.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let revision = app.store.lock().unwrap().configuration().unwrap().revision;
        let response = router
            .oneshot(
                Request::post("/api/runners/maintenance")
                    .header("host", &app.host)
                    .header("origin", format!("http://{}", app.host))
                    .header("cookie", cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"api":API,"expected_revision":revision}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert!(status.is_success(), "{body}");
        assert_eq!(body["phase"], "terminal_handoff");
        assert_eq!(body["updated"], false);
        assert!(app.native_reuse.idle.lock().unwrap().is_empty());
        assert!(app.scope_lock(true).is_ok());
    }
    // Workspace must publish process ownership independently of terminal receipt
    // state, so the ordinary browser can queue without weakening admission.
    #[tokio::test]
    async fn workspace_reports_settlement_ownership_after_terminal_receipt() {
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        use tower::ServiceExt;
        let (_dir, app) = fixture();
        assert_eq!(turn(&app, "reuse-first").await.phase, Phase::Completed);
        app.change("reuse-first", |r| {
            r.phase = Phase::Uncertain;
            r.native_pid = None;
        }).unwrap();
        let router = crate::server::router(app.clone());
        let auth = router
            .clone()
            .oneshot(
                Request::post("/auth")
                    .header("host", &app.host)
                    .header("origin", format!("http://{}", app.host))
                    .body(Body::from(app.issue_launch()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = auth.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        for owned in [false, true, false] {
            if owned {
                let (tx, _) = watch::channel(false);
                app.active.lock().unwrap().insert("reuse-first".into(), tx);
            } else {
                app.active.lock().unwrap().remove("reuse-first");
            }
            let response = router
                .clone()
                .oneshot(
                    Request::get("/api/workspace")
                        .header("host", &app.host)
                        .header("cookie", &cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                    .unwrap();
            assert_eq!(body["process_active"], owned);
            let receipt = body["receipts"].as_array().unwrap().iter()
                .find(|receipt| receipt["id"] == "reuse-first").unwrap();
            assert_eq!(receipt["phase"], "uncertain");
            assert_eq!(receipt["settling"].as_bool().unwrap_or(false), owned);
        }
        app.retire_native().await.unwrap();
    }
    // Restart owns settlement even if its HTTP response future is dropped. The
    // next explicit input resumes history once through a fresh native process.
    #[tokio::test]
    async fn session_restart_settles_after_disconnect_without_replay() {
        restart_during_expiry(0).await;
    }
    #[tokio::test]
    async fn cancelled_expiry_keeps_settlement_owned_through_restart() {
        restart_during_expiry(1).await;
    }
    #[tokio::test]
    async fn shutdown_during_expiry_keeps_settlement_owned_through_restart() {
        restart_during_expiry(2).await;
    }
    #[tokio::test]
    async fn retirement_error_prevents_restart_and_new_dispatch() {
        restart_during_expiry(3).await;
    }
    async fn restart_during_expiry(mode: u8) {
        use axum::{
            body::{Body, to_bytes},
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;
        let (dir, app) = fixture();
        let first = turn(&app, "restart-first").await;
        assert_eq!(first.phase, Phase::Completed, "{}", first.detail);
        let router = crate::server::router(app.clone());
        let auth = router
            .clone()
            .oneshot(
                Request::post("/auth")
                    .header("host", &app.host)
                    .header("origin", format!("http://{}", app.host))
                    .body(Body::from(app.issue_launch()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = auth.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let req = |method: &str, path: &str, body: Value| {
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", &app.host)
                .header("origin", format!("http://{}", app.host))
                .header("cookie", cookie)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let runtime = router
            .clone()
            .oneshot(req(
                "GET",
                "/api/sessions/reuse-session/runtime",
                Value::Null,
            ))
            .await
            .unwrap();
        assert_eq!(runtime.status(), StatusCode::OK);
        let runtime: Value =
            serde_json::from_slice(&to_bytes(runtime.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(runtime["state"], "loaded");
        assert_eq!(runtime["catalog_verified"], false);
        assert!(runtime["catalog_observed_ms"].is_null());
        assert!(runtime["catalog"].as_array().unwrap().is_empty());
        assert!(!runtime.to_string().contains("Authorization"));
        let before = serde_json::to_value(
            app.store
                .lock()
                .unwrap()
                .session_by_id("reuse-session")
                .unwrap(),
        )
        .unwrap();
        // Q79-01: expire the retained process, then pause at the external
        // termination edge. Restart must retain admission and the durable epoch.
        let barrier = std::sync::Arc::new((tokio::sync::Notify::new(), tokio::sync::Notify::new()));
        *app.native_reuse.expiry_barrier.lock().unwrap() = Some(barrier.clone());
        if mode == 3 {
            let invalid_cleanup = dir.path().join("cleanup-is-file");
            std::fs::write(&invalid_cleanup, "").unwrap();
            app.native_reuse
                .idle
                .lock()
                .unwrap()
                .last_mut()
                .unwrap()
                .native
                .retired_paths
                .push(invalid_cleanup);
        }
        let epoch = app.native_reuse.epoch.load(Ordering::SeqCst);
        app.native_reuse
            .idle
            .lock()
            .unwrap()
            .last_mut()
            .unwrap()
            .expires = Instant::now();
        let expiry_app = app.clone();
        let expiry = tokio::spawn(async move { expire(&expiry_app, epoch).await });
        barrier.0.notified().await;
        if mode == 2 {
            app.shutdown_native();
            app.native_reuse.retire_entered.notified().await;
        }
        if mode == 1 || mode == 2 {
            expiry.abort();
            // The expiry waiter can disappear; the settlement worker must live.
            tokio::task::yield_now().await;
        }
        let command = json!({"api":API,"command_id":"restart-lost-response","expected_epoch":1});
        let mut response = Box::pin(router.clone().oneshot(req(
            "POST",
            "/api/sessions/reuse-session/restart",
            command.clone(),
        )));
        assert!(
            std::future::poll_fn(|cx| std::task::Poll::Ready(std::future::Future::poll(
                response.as_mut(),
                cx
            )))
            .await
            .is_pending()
        );
        assert!(
            app.active
                .lock()
                .unwrap()
                .contains_key("session-restart:reuse-session")
        );
        drop(response);
        app.native_reuse.retire_entered.notified().await;
        let pending_epoch = app
            .store
            .lock()
            .unwrap()
            .session_epoch("reuse-session")
            .unwrap()
            .epoch;
        let admission_held = app
            .active
            .lock()
            .unwrap()
            .contains_key("session-restart:reuse-session");
        let account_held = app.scope_lock(true).is_err();
        *app.native_reuse.expiry_barrier.lock().unwrap() = None;
        barrier.1.notify_one();
        let expiry_result = expiry.await;
        if mode == 0 || mode == 3 {
            expiry_result.unwrap();
        } else {
            assert!(expiry_result.unwrap_err().is_cancelled());
        }
        assert_eq!(
            pending_epoch, 1,
            "restart advanced epoch before expiry settlement"
        );
        assert!(
            admission_held,
            "restart released admission before expiry settlement"
        );
        assert!(
            account_held,
            "expiry released account ownership before settlement"
        );
        if mode == 3 {
            tokio::time::timeout(Duration::from_secs(5), async {
                while !app.active.lock().unwrap().is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                app.store
                    .lock()
                    .unwrap()
                    .session_epoch("reuse-session")
                    .unwrap()
                    .epoch,
                1
            );
            assert!(
                app.retire_native().await.is_err(),
                "an empty slot must not hide failed settlement"
            );
            let response = router
                .clone()
                .oneshot(req("POST", "/api/sessions/reuse-session/restart", command))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let rejected = turn(&app, "after-failed-retirement").await;
            assert_eq!(rejected.phase, Phase::Failed);
            assert!(rejected.dispatch_ms.is_none());
            assert_eq!(
                std::fs::read_to_string(dir.path().join("dispatch-count"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
            return;
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if app.active.lock().unwrap().is_empty()
                    && app
                        .store
                        .lock()
                        .unwrap()
                        .session_epoch("reuse-session")
                        .unwrap()
                        .epoch
                        == 2
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            unsafe { libc::kill(first.native_pid.unwrap() as i32, 0) },
            -1
        );
        assert!(app.native_reuse.idle.lock().unwrap().is_empty());
        assert!(app.scope_lock(true).is_ok());
        let response = router
            .clone()
            .oneshot(req("POST", "/api/sessions/reuse-session/restart", command))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let runtime: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(runtime["epoch"], 2);
        assert_eq!(runtime["catalog_verified"], false);
        assert!(runtime["catalog"].as_array().unwrap().is_empty());
        assert_eq!(
            before,
            serde_json::to_value(
                app.store
                    .lock()
                    .unwrap()
                    .session_by_id("reuse-session")
                    .unwrap()
            )
            .unwrap()
        );
        let second = turn(&app, "restart-explicit-next").await;
        assert_eq!(second.phase, Phase::Completed, "{}", second.detail);
        assert_ne!(second.native_pid, first.native_pid);
        assert_eq!(second.thread, first.thread);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dispatch-count"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        app.retire_native().await.unwrap();
    }
    #[tokio::test]
    async fn codex_lead_admitted_yolo_releases_residual_command_approval() {
        let (dir, app) = fixture();
        let id = "codex-yolo-residual";
        let command = serde_json::from_value(json!({
            "api": API, "id": id, "session": "reuse-session",
            "prompt": "Native command", "mode": "session_v1"
        })).unwrap();
        {
            let mut store = app.store.lock().unwrap();
            store.set_trust(dir.path().to_str().unwrap(), true).unwrap();
            store.set_approvals("reuse-session", "yolo").unwrap();
            store.admit(&command).unwrap();
        }
        let (tx, rx) = watch::channel(false);
        app.active.lock().unwrap().insert(id.into(), tx);
        tokio::time::timeout(Duration::from_secs(10),
            super::super::run(app.clone(), id.into(), app.binary.clone(), rx)).await.unwrap();
        let receipt = app.receipt(id).unwrap();
        assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
        let [decision] = receipt.decisions.as_slice() else { panic!("Expected one native approval") };
        assert_eq!(decision.state, deck2_shared::DecisionState::Settled);
        assert_eq!(decision.native.as_ref().unwrap().resolution_provenance,
            Some(deck2_shared::PermissionProvenance::AdmittedYolo));
        assert_eq!(std::fs::read_to_string(dir.path().join("native-created.txt")).unwrap(), "allowed\n");
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn codex_member_admitted_yolo_releases_residual_command_approval() {
        let (dir, app) = fixture_with_script(|script| {
            script.replace("Return a bounded fixture member report.", "Native command")
        });
        let id = "codex-yolo-delegate";
        let command = serde_json::from_value(json!({
            "api": API, "id": id, "session": "reuse-session",
            "prompt": "Delegate fixture apply-deep member", "mode": "session_v1"
        })).unwrap();
        {
            let mut store = app.store.lock().unwrap();
            let mut session = store.session_by_id("reuse-session").unwrap();
            let contract = session.contract.as_mut().unwrap();
            contract.members.insert("apply-deep".into(), contract.members["lead"].clone());
            store.save_session(&session).unwrap();
            store.set_trust(dir.path().to_str().unwrap(), true).unwrap();
            store.set_approvals(&session.id, "yolo").unwrap();
            store.admit(&command).unwrap();
        }
        let (tx, rx) = watch::channel(false);
        app.active.lock().unwrap().insert(id.into(), tx);
        tokio::time::timeout(Duration::from_secs(10),
            super::super::run(app.clone(), id.into(), app.binary.clone(), rx)).await.unwrap();
        assert_eq!(app.receipt(id).unwrap().phase, Phase::Completed);
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let receipt = app.receipt(id).unwrap();
                if let [decision] = receipt.decisions.as_slice() {
                    assert!(decision.task.is_some());
                    assert_eq!(decision.native.as_ref().unwrap().resolution_provenance,
                        Some(deck2_shared::PermissionProvenance::AdmittedYolo));
                    if decision.state == deck2_shared::DecisionState::Settled { break; }
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("native-created.txt")).unwrap(), "allowed\n");
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn external_path_codex_connected_patch() {
        let (dir, app) = fixture();
        let sibling = crate::external_path::external_tempdir();
        let file = sibling.path().canonicalize().unwrap().join("file");
        std::fs::write(&file, "before").unwrap();
        std::fs::write(dir.path().join("external-target"), file.to_str().unwrap()).unwrap();
        let id = "codex-external-patch";
        let command = serde_json::from_value(json!({
            "api": API, "id": id, "session": "reuse-session",
            "prompt": "External patch fixture", "mode": "session_v1"
        })).unwrap();
        {
            let mut store = app.store.lock().unwrap();
            store.set_trust(dir.path().to_str().unwrap(), true).unwrap();
            store.set_approvals("reuse-session", "yolo").unwrap();
            store.admit(&command).unwrap();
        }
        let (tx, rx) = watch::channel(false);
        app.active.lock().unwrap().insert(id.into(), tx);
        tokio::time::timeout(Duration::from_secs(10),
            super::super::run(app.clone(), id.into(), app.binary.clone(), rx)).await.unwrap();
        assert_eq!(app.receipt(id).unwrap().phase, Phase::Completed);
        assert_eq!(std::fs::read_to_string(dir.path().join("native-created.txt")).unwrap(), "allowed\n");
        app.retire_native().await.unwrap();
    }

    #[tokio::test]
    async fn codex_direct_workspace_edits_with_and_without_yolo() {
        let (dir, app) = fixture();
        let project = dir.path().to_str().unwrap();
        for (mode, trusted) in [("relay", true), ("yolo", true), ("untrusted", false)] {
            let id = format!("direct-codex-{mode}");
            let command = serde_json::from_value(json!({
                "api": API, "id": id, "session": "reuse-session",
                "prompt": format!("Direct Codex workspace edits {mode}"), "mode": "session_v1"
            })).unwrap();
            {
                let mut store = app.store.lock().unwrap();
                store.set_trust(project, trusted).unwrap();
                store.set_approvals("reuse-session", if mode == "relay" { "relay" } else { "yolo" }).unwrap();
                store.admit(&command).unwrap();
            }
            let (tx, rx) = watch::channel(false);
            app.active.lock().unwrap().insert(id.clone(), tx);
            super::super::run(app.clone(), id.clone(), app.binary.clone(), rx).await;
            let receipt = app.receipt(&id).unwrap();
            assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
            assert!(receipt.decisions.is_empty());
            if trusted {
                for index in 0..18 {
                    assert_eq!(std::fs::read_to_string(dir.path().join(format!("direct-{index}.txt"))).unwrap(), format!("{mode}\n"));
                }
            } else {
                assert_eq!(std::fs::read_to_string(dir.path().join("direct-0.txt")).unwrap(), "yolo\n");
            }
        }
        app.retire_native().await.unwrap();
    }

    // protects: real native elicitation -> explicit session consent -> repeated
    // native turns, and authenticated busy input -> durable queue -> automatic
    // settlement dispatch. Oracle: one consent, three distinct effects in FIFO,
    // one retained thread/process, exact UUID retries and no duplicate dispatch.
    #[tokio::test]
    async fn session_scope_and_busy_queue_follow_real_native_protocol() {
        use tower::ServiceExt;
        use axum::{body::{Body,to_bytes},http::Request};
        let (dir,app)=fixture_with_script(|script| script.replace("second='Synthetic MCP second' in text", "second=False"));
        let auth=crate::server::router(app.clone()).oneshot(Request::post("/auth")
            .header("host",&app.host).header("origin",format!("http://{}",app.host))
            .body(Body::from(app.issue_launch())).unwrap()).await.unwrap();
        let cookie=auth.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        {
            let mut s=app.store.lock().unwrap();let mut session=s.session_by_id("reuse-session").unwrap();
            s.set_trust(&app.project, true).unwrap();
            let assignment=session.contract.as_ref().unwrap().members["lead"].clone();
            session.contract.as_mut().unwrap().members.insert("apply-deep".into(),assignment);
            s.save_session(&session).unwrap();
            let command=serde_json::from_value(json!({"api":API,"id":"consent-first","session":"reuse-session","prompt":"Synthetic MCP first","mode":"session_v1"})).unwrap();
            s.admit(&command).unwrap();
        }
        let (tx,rx)=watch::channel(false);app.active.lock().unwrap().insert("consent-first".into(),tx);
        let worker=tokio::spawn(super::super::run(app.clone(),"consent-first".into(),app.binary.clone(),rx));
        let d=tokio::time::timeout(Duration::from_secs(15),async {
            loop {
                let r=app.receipt("consent-first").unwrap();
                if let Some(d)=r.decisions.first() {break d.clone();}
                assert!(r.phase.active(),"{}",r.detail);tokio::task::yield_now().await;
            }
        }).await.unwrap();
        assert_eq!(d.native.as_ref().unwrap().method,"mcpServer/elicitation/request");
        assert_eq!(d.state,deck2_shared::DecisionState::Pending);
        for (id,prompt) in [("consent-second","Synthetic MCP second"),("consent-third","Synthetic MCP third")] {
            let body=json!({"api":API,"id":id,"session":"reuse-session","prompt":prompt,"mode":"session_v1"});
            for _ in 0..2 {
                let response=crate::server::router(app.clone()).oneshot(Request::post("/api/commands")
                    .header("host",&app.host).header("origin",format!("http://{}",app.host))
                    .header("cookie",&cookie).header("content-type","application/json")
                    .body(Body::from(body.to_string())).unwrap()).await.unwrap();
                let status=response.status();let bytes=to_bytes(response.into_body(),1024*1024).await.unwrap();
                assert_eq!(status,axum::http::StatusCode::OK,"{}",String::from_utf8_lossy(&bytes));
                let receipt:serde_json::Value=serde_json::from_slice(&bytes).unwrap();assert_eq!(receipt["phase"],"queued");
            }
        }
        let resolve=deck2_shared::Resolve{api:API,command_id:"wire-session-consent".into(),expected_revision:d.revision,response:deck2_shared::DecisionResponse::AllowSession};
        app.store.lock().unwrap().resolve(&d.id,&resolve).unwrap();
        app.store.lock().unwrap().resolve(&d.id,&resolve).unwrap();
        worker.await.unwrap();
        tokio::time::timeout(Duration::from_secs(20),async {
            loop {
                let last=app.receipt("consent-third").unwrap();
                for id in ["consent-first","consent-second","consent-third"] {
                    let r=app.receipt(id).unwrap();
                    assert!(r.phase.active() || r.phase==Phase::Queued || r.phase==Phase::Completed,"{}: {}",id,r.detail);
                    assert!(!r.decisions.iter().any(|d|d.state==deck2_shared::DecisionState::Pending),"repeated session scope reprompted");
                }
                if last.phase==Phase::Completed && app.active.lock().unwrap().is_empty() {break;}
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        let first=app.receipt("consent-first").unwrap();
        let source=&first.decisions[0];
        assert_eq!(source.native.as_ref().unwrap().resolution_provenance,Some(deck2_shared::PermissionProvenance::User));
        for id in ["consent-second","consent-third"] {
            let r=app.receipt(id).unwrap();
            assert_eq!(r.decisions[0].native.as_ref().unwrap().resolution_provenance,Some(deck2_shared::PermissionProvenance::ReusedGrant{source_decision:source.id.clone()}));
        }
        for id in ["consent-second","consent-third"] {let r=app.receipt(id).unwrap();assert_eq!(r.native_pid,first.native_pid);assert_eq!(r.thread,first.thread);}
        assert_eq!(std::fs::read_to_string(dir.path().join("dispatch-count")).unwrap().lines().count(),3);
        let approvals:Vec<serde_json::Value>=std::fs::read_to_string(dir.path().join("mcp-approved")).unwrap().lines().map(|s|serde_json::from_str(s).unwrap()).collect();
        assert_eq!(approvals.len(),3);
        assert_eq!(approvals[0],approvals[1]);
        app.retire_native().await.unwrap();
    }

    // Protects the first and subsequent configured coordination requests at the
    // production native loop, with no pre-existing user grant. A foreign MCP
    // remains covered by the adjacent explicit-consent/queue regression.
    #[tokio::test]
    async fn intrinsic_coordination_needs_no_first_or_later_consent() {
        let (dir,app)=fixture_with_script(|script| script
            .replace("'serverName':'synthetic-mail'", "'serverName':'deck-session'")
            .replace("'toolName':'send_message'", "'toolName':'deck_delegate'")
            .replace("Allow the synthetic-mail MCP server to run tool \"send_message\"?", "Allow the deck-session MCP server to run tool \"deck_delegate\"?")
            .replace("   params={'threadId':thread,'turnId':turn,'serverName':'deck-session'", "   pending_mcp={'agent':'apply-deep','task':text}\n   params={'threadId':thread,'turnId':turn,'serverName':'deck-session'"));
        {
            let mut s=app.store.lock().unwrap();let mut session=s.session_by_id("reuse-session").unwrap();
            let assignment=session.contract.as_ref().unwrap().members["lead"].clone();
            session.contract.as_mut().unwrap().members.insert("apply-deep".into(),assignment);
            s.save_session(&session).unwrap();
        }
        let mut receipts=vec![];
        for (id,prompt) in [("intrinsic-first","Synthetic MCP first"),("intrinsic-second","Synthetic MCP second")] {
            let submit=serde_json::from_value(json!({"api":API,"id":id,"session":"reuse-session","prompt":prompt,"mode":"session_v1"})).unwrap();
            app.store.lock().unwrap().admit(&submit).unwrap();
            let (_tx,rx)=watch::channel(false);
            let execution=super::super::run(app.clone(),id.into(),app.binary.clone(),rx);
            let observe=async {
                loop {
                    let r=app.receipt(id).unwrap();
                    assert!(!r.decisions.iter().any(|d|d.state==deck2_shared::DecisionState::Pending),"configured coordination demanded extra consent");
                    if !r.phase.active() && r.phase!=Phase::Queued {break;}
                    tokio::task::yield_now().await;
                }
            };
            tokio::time::timeout(Duration::from_secs(15),async{tokio::join!(execution,observe);}).await.unwrap();
            let r=app.receipt(id).unwrap();assert_eq!(r.phase,Phase::Completed,"{}",r.detail);
            assert_eq!(r.decisions.len(),1);
            let d=&r.decisions[0];
            assert_eq!(d.native.as_ref().unwrap().resolution_provenance,Some(deck2_shared::PermissionProvenance::Intrinsic));
            assert_eq!(d.state,deck2_shared::DecisionState::Settled);
            assert!(d.dispatch_ms.is_some());
            assert!(d.delivered_ms.is_some());
            assert_eq!(d.resolution.as_ref().unwrap().response,deck2_shared::DecisionResponse::AllowOnce);
            receipts.push(r);
        }
        // Reopen actual successfully delivered native-loop receipts, without
        // manufacturing a user consent or a grant source from automatic replies.
        {
            let store=app.store.lock().unwrap();
            let db=dir.path().join("intrinsic-delivered.db");
            store.conn.backup("main",&db,None).unwrap();
            let reopened=Store::open(&db,&store.project).unwrap();
            for receipt in &receipts {
                let persisted=reopened.get(&receipt.id).unwrap().unwrap();
                assert_eq!(persisted.decisions,receipt.decisions);
                assert_eq!(persisted.decisions[0].native.as_ref().unwrap().resolution_provenance,Some(deck2_shared::PermissionProvenance::Intrinsic));
                assert!(reopened.grant_source(&persisted.decisions[0]).unwrap().is_none());
            }
        }
        assert_eq!(receipts[0].native_pid,receipts[1].native_pid);
        assert_eq!(receipts[0].thread,receipts[1].thread);
        assert_eq!(std::fs::read_to_string(dir.path().join("mcp-approved")).unwrap().lines().count(),2);
        let overrides:Vec<Value>=std::fs::read_to_string(dir.path().join("overrides")).unwrap().lines().map(|s|serde_json::from_str(s).unwrap()).collect();
        for config in overrides {
            let spec=&config["deck-session"];
            assert!(spec.get("default_tools_approval_mode").is_none(),"blanket MCP trust introduced");
            let tools=spec["tools"].as_object().unwrap();
            for name in ["deck_delegate","deck_task_list","deck_task_wait","deck_task_result","deck_task_integrate","deck_task_cancel","deck_session_history","deck_approve"] {
                assert_eq!(tools[name]["approval_mode"],"approve","{name}");
            }
            for name in ["deck_exec","deck_decision_resolve","send_message"] {assert!(!tools.contains_key(name));}
        }
        app.retire_native().await.unwrap();
    }
