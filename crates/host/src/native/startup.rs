use crate::server::App;
use deck2_shared::Mode;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Instant;
use super::{ContextModeLaunch, Native, provenance, reuse, transport};

pub(super) struct BridgeSetup {
    pub(super) bridge: Option<crate::session_mcp::Bridge>,
    pub(super) selected_role: Option<crate::session_roles::Role>,
    pub(super) inventory_hooks: Option<Value>,
    pub(super) context_mode: Option<ContextModeLaunch>,
    pub(super) bridge_start_ms: u64,
    pub(super) bridge_role_ms: u64,
}

pub(super) async fn start_bridge_role(app: &App, id: &str, connected: bool, project_trusted: bool) -> Result<BridgeSetup, String> {
    let bridge_role_started = Instant::now();
    let role_root = app.native_role_root.lock().unwrap().clone();
    let context_mode = if connected {
        Some(ContextModeLaunch::for_app(app, role_root.clone(), project_trusted, false).await)
    } else {
        None
    };
    let mut bridge_start_ms = 0;
    let bridge = if connected {
        let started = Instant::now();
        let bridge = crate::session_mcp::Bridge::start(app, id).await?;
        bridge_start_ms = started.elapsed().as_millis() as u64;
        Some(bridge)
    } else {
        None
    };
    let selected_role = if connected {
        Some(crate::session_roles::Role::at_project(&role_root, "lead", Path::new(&app.project))?)
    } else {
        None
    };
    if let (Some(bridge), Some(role)) = (&bridge, &selected_role) {
        bridge.set_role(role.clone());
    }
    // Even an excluded plugin requires inventory to detect changes to other
    // hooks. Native::context_mode_hooks checks eligibility before enabling any.
    let inventory_hooks = (selected_role.as_ref().is_some_and(|r| !r.hooks.is_empty())
        || context_mode.as_ref().is_some_and(|mode| mode.plugin_configured))
        .then(|| json!({}));
    let bridge_role_ms = bridge_role_started.elapsed().as_millis() as u64;
    Ok(BridgeSetup {
        bridge,
        selected_role,
        inventory_hooks,
        context_mode,
        bridge_start_ms,
        bridge_role_ms,
    })
}

pub(super) struct AcquiredNative {
    pub(super) native: Native,
    pub(super) reuse_key: Option<String>,
    pub(super) group_key: String,
    pub(super) reuse_epoch: u64,
    pub(super) reuse_take_ms: u64,
    pub(super) native_acquire_ms: u64,
}

pub(super) async fn acquire_native(
    app: &App,
    id: &str,
    binary: &Path,
    connected: bool,
    project_trusted: bool,
    inventory_hooks: Option<Value>,
    selected_role: Option<&crate::session_roles::Role>,
    context_mode: Option<ContextModeLaunch>,
) -> Result<AcquiredNative, String> {
    let receipt = app.receipt(id)?;
    let reuse_epoch = app
        .native_reuse
        .epoch
        .load(std::sync::atomic::Ordering::SeqCst);
    // Hook-enabled Leads are retained too: preparation re-verifies the live
    // hook inventory and a drifted runtime is replaced, never blocking work.
    let mut reuse_key = if connected {
        Some(reuse::key(app, binary, &receipt, project_trusted)?)
    } else {
        None
    };
    let common = reuse::common_key(app, binary)?;
    let mut group_key = reuse::process_key(app, &common)?;
    if context_mode.as_ref().is_some_and(|mode| !mode.allowed) {
        group_key = crate::tasks::digest(format!("{group_key}|context-mode-disabled").as_bytes());
    }
    if inventory_hooks.is_some() {
        // Hook policy is fixed at launch and a drifted runtime is retired whole,
        // so a hook-enabled process never hosts another session's thread.
        group_key =
            crate::tasks::digest(format!("{group_key}|hooks|{}", receipt.session).as_bytes());
    }
    let acquire_started = Instant::now();
    let mut reuse_take_ms = 0;
    let checkout = match reuse_key.clone() {
        Some(key) => match {
            let started = Instant::now();
            let taken = reuse::take(
                app,
                &key,
                &group_key,
                &common,
                &receipt.session,
                receipt.fresh,
            )
            .await;
            reuse_take_ms = started.elapsed().as_millis() as u64;
            taken
        } {
            Ok(checkout) => Some(checkout),
            Err(error) if reuse::degradable(app, &error, &receipt.session) => {
                // Reuse is an optimization: without retained capacity, run
                // this turn on one unretained process exactly as before.
                eprintln!("Native reuse unavailable for this turn: {error}");
                reuse_key = None;
                None
            }
            Err(error) => return Err(error),
        },
        None => None,
    };
    let (reused, mut lease) = checkout
        .map(|c| (c.native, c.reservation))
        .unwrap_or_default();
    let native = if let Some(mut native) = reused {
        native.context_mode = context_mode;
        native
    } else {
        let reservation = if connected {
            Some(std::sync::Arc::new(app.scope_lock(false)?) as std::sync::Arc<dyn Send + Sync>)
        } else {
            None
        };
        let hook_state = match inventory_hooks {
            Some(_) if connected => {
                Some(Native::resolve_hook_state(binary, &app.project, selected_role, context_mode.clone()).await?)
            }
            other => other,
        };
        let mut native =
            Native::start_policy_at(binary, None, connected, false, false, hook_state, None, None, context_mode).await?;
        native.settlement_owner = reservation;
        if let Some(mut lease) = lease.take() {
            lease.started();
            native.retained_lease = Some(lease);
        }
        native
    };
    let native_acquire_ms = acquire_started.elapsed().as_millis() as u64;
    Ok(AcquiredNative {
        native,
        reuse_key,
        group_key,
        reuse_epoch,
        reuse_take_ms,
        native_acquire_ms,
    })
}

pub(super) async fn attach_native_runtime(
    native: &mut Native,
    app: &App,
    id: &str,
    bridge: Option<&crate::session_mcp::Bridge>,
    retain: bool,
    project_trusted: bool,
) -> Result<(), String> {
    if let Some(bridge) = bridge {
        if retain {
            if native.transport.is_none() {
                native.transport = Some(std::sync::Arc::new(transport::Transport::start().await?));
            }
            let t = native.transport.as_ref().unwrap();
            t.bind(&bridge.config);
            native.session_mcp = Some(t.config.clone());
            native.retain_reader()?;
        } else {
            native.session_mcp = Some(bridge.config.clone());
        }
        native.codebase_slot = Some(bridge.codebase());
        native.codebase_artifacts = Some(app.artifact_root()?);
    }
    {
        let store = crate::latency::locked(&app.store);
        native.external_tools = Some((
            store.external_settings()?,
            project_trusted,
            crate::external_tools::home()?,
        ));
    }
    {
        let app = app.clone();
        let id = id.to_owned();
        native.track_process(std::sync::Arc::new(move |pid| {
            app.history
                .lock()
                .map_err(|_| "Original ownership unavailable")?
                .track_process(pid)?;
            app.change(&id, |r| r.native_pid = Some(pid))
        }))?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct NativeRunModes {
    pub(super) connected: bool,
    pub(super) editing: bool,
    pub(super) developer: bool,
    pub(super) ordinary: bool,
    pub(super) team: bool,
}

pub(super) fn configure_native_run(
    native: &mut Native,
    receipt: &deck2_shared::Receipt,
    connected: bool,
    selected_role: Option<crate::session_roles::Role>,
) -> Result<NativeRunModes, String> {
    native.yolo = receipt
        .configuration
        .as_ref()
        .and_then(|s| s.session_contract.as_ref())
        .is_some_and(|c| c.approvals == "yolo");
    native.model = receipt.requested_model.clone();
    native.effort = receipt
        .configuration
        .as_ref()
        .and_then(|s| s.session_contract.as_ref())
        .and_then(|c| c.members.get("lead"))
        .and_then(|a| a.thinking.clone());
    let editing = receipt.mode.editing();
    if let Some(role) = selected_role {
        if native.effort.is_none() {
            native.effort = role.effort.clone();
        }
        let contract = receipt
            .configuration
            .as_ref()
            .and_then(|snapshot| snapshot.session_contract.as_ref())
            .ok_or("Connected Lead assignment missing")?;
        native.instructions = Some(crate::session_roles::lead_instructions(
            &role.instructions,
            contract,
        ));
        native.role = Some(role);
    }
    let developer = receipt.mode == Mode::Developer;
    native.developer = developer;
    if developer {
        native.instructions = Some(crate::lifecycle::lead_instructions());
    }
    let ordinary = receipt.mode.ordinary();
    if ordinary {
        native.instructions = Some(crate::ordinary::INSTRUCTIONS.into());
    }
    let team = receipt.mode == Mode::Team
        || (ordinary
            && receipt
                .configuration
                .as_ref()
                .is_some_and(|s| s.investigator.is_some()));
    if !connected {
        let body = native.instructions.take().unwrap_or_else(|| {
            if team { crate::tasks::LEAD } else if editing { super::EDIT_INSTRUCTIONS } else { super::INSTRUCTIONS }.into()
        });
        native.instructions = Some(format!("{body}{}", crate::lead_personality::instructions()));
    }
    native.team = team;
    Ok(NativeRunModes {
        connected,
        editing,
        developer,
        ordinary,
        team,
    })
}

pub(super) fn validate_native_admission(
    app: &App,
    receipt: &deck2_shared::Receipt,
    modes: NativeRunModes,
) -> Result<(), String> {
    let NativeRunModes { team, ordinary, .. } = modes;
    if team && (!receipt.fresh || app.team.lock().unwrap().is_none()) {
        return Err(if ordinary {
            "Session Investigator is not prepared in this host; open Session configuration and save again".into()
        } else {
            app.team_unavailable.lock().unwrap().clone()
        });
    }
    let s = crate::latency::locked(&app.store);
    let snapshot = receipt
        .configuration
        .as_ref()
        .ok_or("Historical admission content not recorded; start new work explicitly")?;
    s.validate_snapshot(snapshot)?;
    let expected = s.admission_definition_ids(&receipt.mode)?;
    if team
        && app
            .team
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|r| !r.matches_project(&app.project))
    {
        return Err(
            "Investigator was prepared for another project; prepare this session's selection"
                .into(),
        );
    }
    if team {
        let tools = s.execution_tools(snapshot)?;
        if ordinary
            && app
                .team
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(|r| !r.matches_selection(&tools, snapshot.helper.as_ref()))
        {
            return Err("Prepared Investigator tools differ from admission; save Session configuration again".into());
        }
    }
    if !team && !ordinary && expected != snapshot.definitions {
        return Err("Admitted native content is unavailable in this build; no fallback".into());
    }
    if team
        && snapshot.investigator.as_ref()
            != app
                .team
                .lock()
                .unwrap()
                .as_ref()
                .map(|r| crate::configuration::assignment_from_runner(r))
                .as_ref()
    {
        return Err("Prepared investigator differs from admitted assignment; no fallback".into());
    }
    Ok(())
}

pub(super) fn admitted_native_provenance(
    binary: &Path,
    native: &Native,
    receipt: &deck2_shared::Receipt,
) -> Result<deck2_shared::NativeProvenance, String> {
    let mut fingerprint = provenance(binary, &receipt.mode)?;
    if let Some(role) = &native.role {
        fingerprint.content = role.identity();
    }
    let selected_executable=receipt.configuration.as_ref().and_then(|c|c.codex_executable.as_ref()).ok_or("Native executable identity was not recorded at admission; no fallback. Start new work explicitly.")?;
    if selected_executable != &fingerprint.executable {
        return Err("Codex executable differs from admission identity; no fallback".into());
    }
    Ok(fingerprint)
}

pub(super) fn select_native_context(
    app: &App,
    id: &str,
    native: &Native,
    receipt: &deck2_shared::Receipt,
    modes: NativeRunModes,
    fingerprint: &deck2_shared::NativeProvenance,
) -> Result<Option<String>, String> {
    let NativeRunModes {
        connected, editing, ..
    } = modes;
    let resume = {
        let history = crate::latency::locked_checked(&app.history)
            .map_err(|_| "Original history unavailable")?;
        let s = crate::latency::locked_checked(&app.store).map_err(|_| "State lock failed")?;
        let session = s.session_by_id(&receipt.session)?;
        history.check_context(&session)?;
        if session.original.is_some() && (receipt.fresh || receipt.mode != Mode::SessionV1) {
            return Err("Original continuation cannot replace its native context".into());
        }

        if (editing || native.lead_project_trust() == Some(true))
            && !s.trusted_project(&app.project)?
        {
            return Err("Project edit trust was revoked; dispatch blocked".into());
        }
        if receipt.fresh {
            None
        } else if let Some(context) = session.native {
            let binding = receipt.configuration.as_ref().and_then(|s| s.runner.as_ref());
            let transition = match context.provenance.as_ref() {
                Some(old) if old.executable != fingerprint.executable => {
                    let launcher = binding.map_or(app.binary.as_path(), |binding| Path::new(&binding.path));
                    s.qualified_runner_transition("codex", launcher, &old.executable, &fingerprint.executable)?
                }
                _ => false,
            };
            if context.runner != Some(deck2_shared::NativeRunner::Codex)
                || context.mode != receipt.mode
                || context.provenance.as_ref().is_none_or(|p| {
                    if connected {
                        (p.executable != fingerprint.executable && !transition)
                            || p.storage != fingerprint.storage
                            || p.integration != fingerprint.integration
                    } else {
                        let mut expected = fingerprint.clone();
                        if transition { expected.executable.clone_from(&p.executable); }
                        p != &expected
                    }
                })
            {
                return Err("Native context belongs to another execution mode. Choose Start new execution explicitly.".into());
            }
            let previous = s.all()?.into_iter().rev().find(|r| {
                r.session == receipt.session
                    && r.id != id
                    && r.thread.as_ref() == Some(&context.thread)
            });
            let previous_model = previous
                .and_then(|r| r.configuration)
                .and_then(|s| s.runner)
                .and_then(|b| b.model);
            let imported_model = if previous_model.is_none() && session.imported_history.is_some() {
                s.imported_native_model(&receipt.session, &context.thread)?
            } else {
                None
            };
            let admitted_policy = receipt
                .configuration
                .as_ref()
                .and_then(|s| s.runner.as_ref())
                .and_then(|b| b.model.as_ref());
            let model_matches = match imported_model {
                Some(model) => receipt.requested_model.as_ref() == Some(&model),
                None => previous_model.as_ref() == admitted_policy,
            };
            if !model_matches {
                return Err("Context model policy differs; choose Start new execution".into());
            }
            Some(context.thread)
        } else if !connected
            && s.all()?
                .iter()
                .any(|r| r.session == receipt.session && r.id != id && r.dispatch_ms.is_some())
        {
            return Err("Native context is unavailable or released. Choose Start new execution explicitly; historical messages are retained.".into());
        } else {
            None
        }
    };
    Ok(resume)
}
