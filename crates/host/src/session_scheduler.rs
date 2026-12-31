//! One admission pump; durable rows are the queue and the ownership ledger.
//! Active workers supplement (never replace) persisted execution reservations.
use crate::{Store, server::App};
use deck2_shared::{Mode, Phase, Receipt, Task, TaskAttempt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::Ordering;

fn four() -> usize {
    4
}
fn default_lead() -> usize {
    3
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExecutionBudget {
    #[serde(default = "default_lead")]
    pub lead: usize,
    #[serde(default = "four")]
    pub delegated: usize,
}
impl Default for ExecutionBudget {
    fn default() -> Self {
        Self {
            lead: default_lead(),
            delegated: four(),
        }
    }
}
impl ExecutionBudget {
    fn validate_lead(lead: usize) -> Result<(), String> {
        if !(1..=6).contains(&lead) {
            return Err("Lead budget must be between 1 and 6".into());
        }
        Ok(())
    }

    pub fn validate(&self, local: usize) -> Result<(), String> {
        Self::validate_lead(self.lead)?;
        if !(1..=4).contains(&self.delegated) || !(1..=4).contains(&local) {
            return Err("Delegated budgets must be between 1 and 4 in this runtime".into());
        }
        Ok(())
    }
}
fn limits<'a>(
    base: &'a crate::configuration::Configuration,
    defaults: &'a crate::host_team_defaults::HostTeamDefaults,
) -> Result<(&'a ExecutionBudget, Option<usize>), String> {
    let budget = defaults.execution_budget.as_ref().unwrap_or(&base.execution_budget);
    budget.validate(defaults.max_concurrent_tasks.unwrap_or(base.max_concurrent_tasks))?;
    Ok((budget, defaults.max_concurrent_tasks))
}

pub(crate) fn automatic(r: &Receipt) -> bool {
    r.forge || r.continuation.is_some()
}

pub(crate) struct LeadSlots<'a> {
    occupied: &'a [deck2_shared::Receipt],
    cap: usize,
    pub(crate) automatic: bool,
}

impl<'a> LeadSlots<'a> {
    pub(crate) fn new(cap: usize, occupied: &'a [deck2_shared::Receipt]) -> Result<Self, String> {
        ExecutionBudget::validate_lead(cap)?;
        let interactive = occupied.len() < cap;
        let automatic =
            interactive && occupied.iter().filter(|r| automatic(r)).count() < cap - 1;
        Ok(Self {
            occupied,
            cap,
            automatic,
        })
    }
}

impl Store {
    pub(crate) fn lead_limit(&self) -> Result<usize, String> {
        Ok(limits(&self.configuration()?, &self.host_team_defaults()?)?.0.lead)
    }
    pub(crate) fn root_available(
        &self,
        mode: &Mode,
        session: &str,
        live: &HashSet<String>,
        cap: usize,
    ) -> Result<bool, String> {
        let pending = self.pending_receipts()?;
        let Some(occupied) = self.occupied_roots(&pending, live)? else {
            return Ok(false);
        };
        // Direct submissions are user input. Host outcomes are always queued
        // before their durable continuation is attached.
        let slots = LeadSlots::new(cap, &occupied)?;
        Ok(self.lead_wait(mode, session, &slots, false)?.is_none())
    }
    pub(crate) fn occupied_roots(&self, pending: &[deck2_shared::Receipt], live: &HashSet<String>) -> Result<Option<Vec<deck2_shared::Receipt>>, String> {
        let mut occupied: Vec<_> = pending.iter().filter(|r|
            r.phase.active() || r.phase == Phase::Uncertain || live.contains(&r.id)
        ).cloned().collect();
        for id in live {
            if !occupied.iter().any(|r| &r.id == id) {
                // A settled receipt can still own a live process during drain.
                let Some(receipt) = self.get(id)? else { return Ok(None) };
                occupied.push(receipt);
            }
        }
        Ok(Some(occupied))
    }
    fn session_label(&self, id: &str) -> String {
        self.session_by_id(id).ok()
            .filter(|s| !s.title.trim().is_empty() && self.authorized_binding(&s.project).is_ok())
            .map_or_else(|| id.to_owned(), |s| s.title)
    }

    fn holder_label(&self, r: &Receipt) -> String {
        let name = self.session_label(&r.session);
        let runner = crate::runner_updates::lead_runner(r.configuration.as_ref());
        match r.phase {
            Phase::Uncertain => format!("{name} ({runner}, uncertain ownership)"),
            Phase::Cancelling => format!("{name} ({runner}, stopping)"),
            _ if !r.phase.active() => format!("{name} ({runner}, stopping)"),
            _ => name,
        }
    }

    pub(crate) fn reservation_wait(&self, slots: &LeadSlots<'_>) -> String {
        if slots.cap == 1 {
            return "Waiting for a Lead slot (lead = 1 is interactive-only). Increase the Lead budget to allow automatic continuations.".into();
        }
        let mut names = slots.occupied.iter().filter(|r| automatic(r))
            .map(|r| self.holder_label(r)).collect::<Vec<_>>();
        names.sort();
        let names = names.join(", ");
        format!("Waiting for a Lead slot (one slot is reserved for interactive input). Automatic slots occupied by {names}. Will start automatically when an automatic slot is released.")
    }

    pub(crate) fn lead_wait(
        &self,
        mode: &Mode,
        session: &str,
        slots: &LeadSlots<'_>,
        automatic: bool,
    ) -> Result<Option<String>, String> {
        if slots.occupied.len() >= slots.cap {
            let mut names = slots.occupied.iter().map(|r| self.holder_label(r)).collect::<Vec<_>>();
            names.sort();
            let action = if automatic && slots.cap == 1 {
                "The Lead budget is interactive-only. Increase it to allow automatic continuations."
            } else if slots.occupied.iter().any(|r| r.phase == Phase::Uncertain) {
                "Check uncertain owners before recovery. Will start automatically when capacity is available."
            } else {
                "Will start automatically when a slot is released."
            };
            return Ok(Some(format!("Waiting for a Lead slot ({}/{} occupied by {}). {action}",
                slots.occupied.len(), slots.cap, names.join(", "))));
        }
        let parallel = *mode == Mode::SessionV1
            && self
                .session_by_id(session)?
                .contract
                .as_ref()
                .and_then(|c| c.members.get("lead"))
                .and_then(|a| crate::member_integration::Integration::select(&a.runner_id).ok())
                .is_some_and(|i| i.shares_lead_slots());
        let blocker = slots.occupied.iter().find(|r| {
            !parallel || r.session == session || r.mode != Mode::SessionV1
                || !crate::member_integration::Integration::for_receipt(r)
                    .is_ok_and(|i| i.shares_lead_slots())
        });
        Ok(blocker.map(|r| {
            let reason = if r.session == session { "previous turn" } else { "exclusive execution" };
            format!("Waiting for a Lead slot ({reason} in {}). Will start automatically when ownership is released.", self.holder_label(r))
        }))
    }

    pub(crate) fn update_scheduler_wait(&mut self, r: &mut Receipt, wait: Option<String>) -> Result<(), String> {
        const QUEUED: &str = "Waiting in the durable queue; definitely undispatched";
        if r.claude_startup_retry.is_some() || !(r.detail == QUEUED
            || r.detail.starts_with("Waiting for subagent ")
            || r.detail.starts_with("Waiting for a Lead slot ")) {
            return Ok(());
        }
        let detail = wait.as_deref().unwrap_or(QUEUED);
        if r.detail != detail {
            r.detail = detail.to_owned();
            self.save(r)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct LiveRoots {
    pub(crate) workers: HashSet<String>,
    pub(crate) fenced_sessions: BTreeMap<String, String>,
    pub(crate) exclusive: Option<String>,
}

impl App {
    pub(crate) fn session_must_queue(&self, store: &Store, session: &str, capacity: bool) -> Result<bool, String> {
        let waiting = store.pending_receipts()?.iter().any(|r| r.session == session && r.phase == Phase::Queued);
        let blocked = store.member_blocks_root(&Mode::SessionV1, session);
        let maintenance = crate::runner_updates::session_blocker(self, store, session);
        Ok(!capacity || waiting || !matches!(blocked, Ok(false)) || !matches!(maintenance, Ok(None)))
    }

    // The caller holds admission then Store. Live worker keys extend durable
    // ownership through process drain; unknown/legacy workers remain exclusive.
    // The Antigravity account probe occupies no Lead slot.
    pub(crate) fn live_roots(&self, active: &std::collections::HashMap<String, tokio::sync::watch::Sender<bool>>, store: &Store) -> Result<LiveRoots, String> {
        let mut roots = LiveRoots::default();
        for key in active.keys() {
            if let Some(attempt) = key.strip_prefix("child:") {
                store.independent_member_worker(attempt, &mut roots)?;
            } else if let Some(target) = key.strip_prefix("session-restart:") {
                // A reservation must identify a real session before it can be scoped.
                store.session_by_id(target)?;
                roots.fenced_sessions.insert(target.to_owned(), format!(
                    "Waiting for a Lead slot ({} is restarting). Will start automatically after restart.",
                    store.session_label(target)));
            } else if key != crate::quota::AGY_REFRESH_KEY {
                roots.workers.insert(key.clone());
            }
        }
        Ok(roots)
    }
}
fn connected(t: &Task) -> bool {
    t.attempts
        .last()
        .and_then(|a| a.configuration.as_ref())
        .and_then(|c| c.session_contract.as_ref())
        .is_some()
}
fn serial(t:&Task,a:&TaskAttempt)->bool {
    !matches!(crate::member_integration::profile(t,a),Ok(crate::member_integration::ExecutionProfile::IndependentDedicated))
}

fn occupied(a: &TaskAttempt) -> bool {
    // Older rows can carry a settlement timestamp despite failed teardown.
    if a.phase == Phase::Uncertain && a.detail.starts_with("member_cleanup_uncertain:") {
        return true;
    }
    a.settled_ms.is_none()
        && matches!(
            a.phase,
            Phase::Preparing
                | Phase::Dispatching
                | Phase::Running
                | Phase::Cancelling
                | Phase::Uncertain
        )
}
fn sequence(a: &TaskAttempt) -> (u64, u64, &str) {
    let seq = a
        .structured
        .as_deref()
        .and_then(|v| serde_json::from_str::<Value>(v).ok())
        .and_then(|v| v["acceptedSeq"].as_u64());
    // Legacy pending admissions have no sequence. They remain ahead of newly
    // accepted work and are ordered deterministically by time and immutable ID.
    (seq.unwrap_or(0), a.accepted_ms, &a.id)
}
impl Store {
    fn member_wait(&self, t: &Task, i: usize) -> String {
        let a = &t.attempts[i];
        let name = self.session_label(&t.session);
        let runner = crate::runner_updates::member_runner(t, a);
        let runner = if runner.is_empty() { String::new() } else { format!(", {runner}") };
        let prefix = format!("Waiting for subagent {} in {name} (attempt {}{runner})", t.owner, t.number(i));
        if a.phase == Phase::Uncertain && occupied(a) {
            let recover = "stop Deck, run `deck2 recover --confirm-native-stopped` (nothing is replayed) and start Deck again.";
            return match a.native_pid {
                Some(pid) => format!("{prefix}: process {pid} has not been confirmed stopped. This message is sent automatically once that process exits. If it already exited, {recover}"),
                None => format!("{prefix}: ownership is uncertain. Check that no process from that subagent is still running, then {recover}"),
            };
        }
        let status = if a.phase == Phase::Cancelling || a.settled_ms.is_some() { "stopping" } else { "running exclusively" };
        format!("{prefix}: {status}. Will start automatically when the worker stops.")
    }

    pub(crate) fn independent_member_worker(&self, attempt: &str, live: &mut LiveRoots) -> Result<bool, String> {
        for t in self.tasks()? {
            if let Some((i, a)) = t.attempts.iter().enumerate().find(|(_, a)| a.id == attempt) {
                // Even a settled outcome can have a worker still draining.
                let independent = connected(&t)
                    && !serial(&t,a)
                    && (occupied(a) || a.settled_ms.is_some())
                    && self.get(t.authority_root(a))?.is_some_and(|r| r.mode == Mode::SessionV1);
                if !independent {
                    live.exclusive = Some(self.member_wait(&t, i));
                } else if a.phase == Phase::Uncertain {
                    live.fenced_sessions.insert(t.session.clone(), self.member_wait(&t, i));
                }
                return Ok(independent);
            }
        }
        Err("Unknown member ownership is still active".into())
    }

    pub(crate) fn member_blocks_root(&self, mode: &Mode, session: &str) -> Result<bool, String> {
        Ok(self.explain_member_wait(mode, session)?.is_some())
    }

    pub(crate) fn explain_member_wait(&self, mode: &Mode, session: &str) -> Result<Option<String>, String> {
        if let Some(owner) = self.lifecycle_owner()? {
            return Ok(Some(format!("Waiting for a Lead slot (exclusive review in {}). Check review status there. Will start automatically when the review releases ownership.", self.session_label(&owner))));
        }
        for t in self.tasks()? {
            for (i, a) in t.attempts.iter().enumerate() {
                if ((a.phase == Phase::Accepted && a.settled_ms.is_none()) || occupied(a))
                    && (*mode != Mode::SessionV1
                        || !connected(&t)
                        || serial(&t, a)
                        || (t.session == session && a.phase == Phase::Uncertain))
                {
                    return Ok(Some(self.member_wait(&t, i)));
                }
            }
        }
        Ok(None)
    }
    #[cfg(test)]
    fn claim_member(
        &mut self,
        cursor: &str,
        live: &HashSet<String>,
    ) -> Result<Option<Task>, String> {
        let base = self.configuration()?;
        let defaults = self.host_team_defaults()?;
        let (budget, local) = limits(&base, &defaults)?;
        self.claim_configured_member(cursor, live, budget.delegated, local)
    }
    pub(crate) fn claim_configured_member(
        &mut self,
        cursor: &str,
        live: &HashSet<String>,
        cap: usize,
        local_override: Option<usize>,
    ) -> Result<Option<Task>, String> {
        let tasks = self.tasks()?;
        let mut used = 0;
        let mut per_session = BTreeMap::<String, usize>::new();
        let mut exclusive = false;
        for t in &tasks {
            for a in &t.attempts {
                if occupied(a) || live.contains(&a.id) {
                    used += 1;
                    *per_session.entry(t.session.clone()).or_default() += 1;
                    exclusive |= !connected(t) || serial(t,a);
                }
            }
        }
        // Unknown worker identity is never permission to reuse capacity.
        if live
            .iter()
            .any(|id| !tasks.iter().any(|t| t.attempts.iter().any(|a| &a.id == id)))
        {
            return Ok(None);
        }
        if used >= cap || exclusive || self.lifecycle_unsettled()? {
            return Ok(None);
        }
        let mut sessions = BTreeMap::<String, Vec<(Task, usize)>>::new();
        for t in &tasks {
            if !connected(t) {
                continue;
            }
            if t.attempts
                .iter()
                .any(|a| occupied(a) || live.contains(&a.id))
            {
                continue;
            }
            if tasks
                .iter()
                .filter(|other| other.session == t.session)
                .any(|other| other.attempts.iter().any(|a| a.phase == Phase::Uncertain && (occupied(a) || live.contains(&a.id))))
            {
                continue;
            }
            let project = self.session_by_id(&t.session)?.project;
            let local = local_override
                .unwrap_or(self.configuration_for(&project.root)?.max_concurrent_tasks);
            if !(1..=4).contains(&local) {
                return Err("Invalid session delegated capacity".into());
            }
            if per_session.get(&t.session).copied().unwrap_or(0) >= local {
                continue;
            }
            for (i, a) in t.attempts.iter().enumerate() {
                if crate::runner_updates::undispatched_member(a) && !a.cancel_requested && (!serial(t,a) || used == 0)
                    && self.update_blocker_for_snapshot(a.configuration.as_ref(), crate::runner_updates::member_runner(&t, a))?.is_none() {
                    sessions
                        .entry(t.session.clone())
                        .or_default()
                        .push((t.clone(), i));
                }
            }
        }
        let mut order = sessions.keys().cloned().collect::<Vec<_>>();
        order.sort_by_key(|session| (session.as_str() <= cursor, session.clone()));
        for session in order {
            let candidates = sessions.get_mut(&session).unwrap();
            candidates.sort_by(|(t, i), (u, j)| {
                sequence(&t.attempts[*i]).cmp(&sequence(&u.attempts[*j]))
            });
            for (mut t, i) in candidates.drain(..) {
                if self.session_project(&t.session).is_err() {
                    continue;
                }
                let validation = (|| {
                    if t.owner == crate::session_contract::RETIRED_SETUP {
                        return Err("Setup specialist retired; delegate concrete readiness repairs to apply-fast or unclear causes to investigate".into());
                    }
                    crate::member_integration::profile(&t, &t.attempts[i])?;
                    crate::session_tasks::validate_authority(self, &t, &t.attempts[i])?;
                    if let Some(state) = &t.structured {
                        let state: Value =
                            serde_json::from_str(state).map_err(|_| "Corrupt task dependencies")?;
                        crate::session_decisions::stored_dependencies(
                            self,
                            &t.session,
                            state.get("dependsOn").unwrap_or(&json!([])),
                            &state["action"],
                        )?;
                    }
                    Ok::<_, String>(())
                })();
                if let Err(error) = validation {
                    let a = &mut t.attempts[i];
                    a.phase = Phase::Cancelled;
                    a.cancel_requested = true;
                    a.settled_ms = Some(crate::now());
                    a.detail = format!("Launch rejected before effects: {error}");
                    self.save_normal_task(&t)?;
                    self.enqueue_task_outcome(&t.id, &t.attempts[i].id)?;
                    continue;
                }
                let original_pin = self.refresh_undispatched_member(&mut t, i)?;
                if original_pin.is_some() {
                    crate::member_integration::profile(&t, &t.attempts[i])?;
                    self.validate_snapshot(t.attempts[i].configuration.as_ref().ok_or("Attempt admission unavailable")?)?;
                }
                let approvals = self
                    .session_by_id(&session)?
                    .contract
                    .ok_or("Session contract missing")?
                    .approvals;
                let a = &mut t.attempts[i];
                a.configuration
                    .as_mut()
                    .and_then(|s| s.session_contract.as_mut())
                    .ok_or("Attempt contract missing")?
                    .approvals = approvals;
                a.phase = Phase::Preparing;
                a.detail = "Delegated execution slot claimed; dedicated native preparation".into();
                self.conn
                    .execute_batch("SAVEPOINT member_claim")
                    .map_err(|_| "Cannot begin member claim")?;
                let result = original_pin.as_ref().map_or(Ok(()), |pin| {
                    self.retain_runner_pin(&t.attempts[i].id, pin)
                }).and_then(|_| self.save_task(&t))
                    .and_then(|_| self.record_member_overlap(&t, i, &tasks));
                if let Err(error) = result {
                    let _ = self
                        .conn
                        .execute_batch("ROLLBACK TO member_claim; RELEASE member_claim");
                    return Err(error);
                }
                self.conn
                    .execute_batch("RELEASE member_claim")
                    .map_err(|_| "Cannot commit member claim")?;
                return Ok(Some(t));
            }
        }
        Ok(None)
    }
    pub(crate) fn record_root_overlaps(&self, root: &deck2_shared::Receipt) -> Result<(), String> {
        if root.mode != Mode::SessionV1 {
            return Ok(());
        }
        let project = self.session_by_id(&root.session)?.project.id;
        for other in self.pending_receipts()?.into_iter().filter(|r|r.id!=root.id && r.mode==Mode::SessionV1 && (r.phase.active() || r.phase==Phase::Uncertain)) {
            if self.session_by_id(&other.session)?.project.id!=project {continue;}
            for (own,sibling) in [(root,&other),(&other,root)] {
                let lead=own.configuration.as_ref().and_then(|s|s.session_contract.as_ref()).ok_or("Overlap Lead contract missing")?;
                let sibling_lead=sibling.configuration.as_ref().and_then(|s|s.session_contract.as_ref()).ok_or("Overlap sibling contract missing")?;
                let body=json!({"receiptId":own.id,"revision":own.revision,"potentiallyMixed":true,"overlap":{"session":sibling.session,"task":sibling_lead.lead_task,"receipt":sibling.id,"attempt":sibling.attempt,"generation":if sibling.generation.is_empty(){Value::Null}else{json!(sibling.generation)}}});
                self.conn.execute("INSERT INTO session_events(session,task,attempt,kind,body) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(task,attempt,kind) DO NOTHING",rusqlite::params![own.session,lead.lead_task,own.attempt,format!("receipt:overlap:{}",sibling.id),body.to_string()]).map_err(|_|"Cannot persist concurrent Lead overlap")?;
            }
        }
        let tasks = self.tasks()?;
        for t in &tasks {
            if self.session_by_id(&t.session)?.project.id == project {
                for (i, _) in t.attempts.iter().enumerate().filter(|(_, a)| occupied(a)) {
                    self.record_member_overlap(t, i, &tasks)?;
                }
            }
        }
        Ok(())
    }
    fn record_member_overlap(
        &self,
        target: &Task,
        index: usize,
        tasks: &[Task],
    ) -> Result<(), String> {
        let project = self.session_by_id(&target.session)?.project.id;
        for sibling in tasks {
            if sibling.id == target.id || self.session_by_id(&sibling.session)?.project.id != project {
                continue;
            }
            for a in sibling.attempts.iter().filter(|a| occupied(a)) {
                for (id, attempt, other, other_attempt) in [
                    (&target.id, &target.attempts[index].id, sibling, a),
                    (&sibling.id, &a.id, target, &target.attempts[index]),
                ] {
                    let mut current = self.task(id)?;
                    let own = current
                        .attempts
                        .iter_mut()
                        .find(|a| &a.id == attempt)
                        .ok_or("Overlap owner missing")?;
                    let mut state: Value =
                        serde_json::from_str(own.structured.as_deref().unwrap_or("{}"))
                            .map_err(|_| "Invalid overlap state")?;
                    let reference = json!({"session":other.session,"task":other.id,"attempt":other_attempt.id,"generation":other_attempt.generation});
                    let list = state
                        .as_object_mut()
                        .ok_or("Invalid overlap state")?
                        .entry("overlaps")
                        .or_insert(json!([]))
                        .as_array_mut()
                        .ok_or("Invalid overlap state")?;
                    if !list.contains(&reference) {
                        if list.len() < 256 {
                            list.push(reference);
                        } else {
                            state["overlapRecordsTruncated"] = json!(true);
                        }
                    }
                    state["potentiallyMixed"] = json!(true);
                    own.structured = Some(state.to_string());
                    self.save_task(&current)?;
                }
            }
        }
        for root in self.pending_receipts()?.into_iter().filter(|r| r.phase.active() || r.phase==Phase::Uncertain) {
            if self.session_by_id(&root.session)?.project.id != project {
                continue;
            }
            let lead = root
                .configuration
                .as_ref()
                .and_then(|s| s.session_contract.as_ref())
                .ok_or("Overlap root contract missing")?
                .lead_task
                .clone();
            let mut current = self.task(&target.id)?;
            let own = &mut current.attempts[index];
            let mut state: Value = serde_json::from_str(own.structured.as_deref().unwrap_or("{}"))
                .map_err(|_| "Invalid overlap state")?;
            let reference = json!({"session":root.session,"task":lead,"receipt":root.id,"attempt":root.attempt,"generation":root.generation});
            let list = state
                .as_object_mut()
                .ok_or("Invalid overlap state")?
                .entry("overlaps")
                .or_insert(json!([]))
                .as_array_mut()
                .ok_or("Invalid overlap state")?;
            if !list.contains(&reference) {
                if list.len() < 256 {
                    list.push(reference);
                } else {
                    state["overlapRecordsTruncated"] = json!(true);
                }
            }
            state["potentiallyMixed"] = json!(true);
            own.structured = Some(state.to_string());
            self.save_task(&current)?;
            let body = json!({"receiptId":root.id,"revision":root.revision,"potentiallyMixed":true,"overlap":{"session":target.session,"task":target.id,"attempt":target.attempts[index].id,"generation":target.attempts[index].generation}});
            self.conn.execute("INSERT INTO session_events(session,task,attempt,kind,body) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(task,attempt,kind) DO NOTHING",rusqlite::params![root.session,lead,root.attempt,format!("receipt:overlap:{}",target.attempts[index].id),body.to_string()]).map_err(|_|"Cannot persist Lead overlap")?;
        }
        Ok(())
    }
}
impl App {
    pub(crate) fn pump_members(&self) -> Result<(), String> {
        if !self.persistence_available() || self.shutdown_requested.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut active = self.active.lock().map_err(|_| "Admission lock failed")?;
        if self.shutdown_requested.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut cursor = self
            .delegated_cursor
            .lock()
            .map_err(|_| "Admission cursor failed")?;
        let configured = {
            let store = self.store.lock().map_err(|_| "State lock failed")?;
            limits(&store.configuration()?, &store.host_team_defaults()?)
                .map(|(budget, local)| (budget.delegated, local))
        };
        let (cap, local) = match configured {
            Ok(value) => value,
            Err(error) => {
                let mut store = self.store.lock().map_err(|_| "State lock failed")?;
                for mut t in store.tasks()? {
                    for i in 0..t.attempts.len() {
                        if t.attempts[i].phase == Phase::Accepted {
                            let a = &mut t.attempts[i];
                            a.phase = Phase::Failed;
                            a.settled_ms = Some(crate::now());
                            a.detail =
                                format!("Execution configuration rejected before launch: {error}");
                            store.save_normal_task(&t)?;
                            store.enqueue_task_outcome(&t.id, &t.attempts[i].id)?;
                        }
                    }
                }
                return Ok(());
            }
        };
        loop {
            let live = active
                .keys()
                .filter_map(|key| key.strip_prefix("child:").map(str::to_string))
                .collect();
            let next = self
                .store
                .lock()
                .map_err(|_| "State lock failed")?
                .claim_configured_member(&cursor, &live, cap, local)?;
            let Some(t) = next else {
                break;
            };
            let a = t
                .attempts
                .iter()
                .find(|a| a.phase == Phase::Preparing)
                .ok_or("Claimed attempt missing")?;
            let (sender, _) = tokio::sync::watch::channel(false);
            active.insert(format!("child:{}", a.id), sender);
            *cursor = t.session.clone();
            crate::session_tasks::start(self.clone(), t.id.clone(), a.id.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn session(s: &mut Store, id: &str, root: &str) {
        s.create_session(&serde_json::from_value(json!({"api":deck2_shared::API,"id":id,"title":id,"members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"apply-deep":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap()).unwrap();
        start_root(s, id, root);
    }
    fn start_root(s: &mut Store, id: &str, root: &str) {
        let mut r=s.admit(&serde_json::from_value(json!({"api":deck2_shared::API,"id":root,"session":id,"prompt":"Coordinate","mode":"session_v1"})).unwrap()).unwrap();
        r.phase = Phase::Running;
        r.generation = "fixture-generation".into();
        r.thread = Some(root.into());
        r.turn = Some(root.into());
        s.save(&mut r).unwrap();
    }
    fn delegate(s: &mut Store, root: &str, key: &str) -> Task {
        let r = crate::session_tasks::tool(
            s,
            root,
            "deck_delegate",
            &json!({"agent":"apply-deep","task":key}),
            key,
        )
        .unwrap();
        s.task(r["taskId"].as_str().unwrap()).unwrap()
    }
    fn complete_root(s: &mut Store, id: &str) {
        let mut r = s.get(id).unwrap().unwrap();
        r.phase = Phase::Completed;
        s.save(&mut r).unwrap();
    }
    fn store() -> Store {
        let mut s = Store::open_memory("/fixture").unwrap();
        s.register_codex("a".repeat(64)).unwrap();
        s
    }

    #[test]
    fn retired_setup_task_survives_reopen_without_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, "/fixture").unwrap();
        s.register_codex("a".repeat(64)).unwrap();
        session(&mut s, "session-a", "root-alpha");
        let task = delegate(&mut s, "root-alpha", "legacy-setup");
        let mut completed = delegate(&mut s, "root-alpha", "legacy-setup-completed");
        let done = &mut completed.attempts[0];
        done.phase = Phase::Completed;
        done.settled_ms = Some(crate::now());
        done.report = Some(deck2_shared::TaskReport {
            attempt: done.id.clone(),
            digest: crate::tasks::digest(b"readiness checked"),
            text: "readiness checked".into(),
        });
        s.save_normal_task(&completed).unwrap();
        // Model a store written when setup was an assignable specialist.
        for table in ["sessions", "receipts", "tasks", "session_events"] {
            s.conn.execute(
                &format!("UPDATE {table} SET body=replace(body, 'apply-deep', 'setup')"),
                [],
            ).unwrap();
        }
        s.conn.execute(
            "UPDATE task_calls SET payload=replace(payload, 'apply-deep', 'setup'),
                result=replace(result, 'apply-deep', 'setup')",
            [],
        ).unwrap();
        let legacy = s.task(&task.id).unwrap();
        assert_eq!(legacy.owner, "setup");
        assert_eq!(legacy.attempts[0].phase, Phase::Accepted);
        assert!(s.claim_configured_member("", &HashSet::new(), 1, Some(1)).unwrap().is_none());
        let cancelled = s.task(&task.id).unwrap();
        assert_eq!(cancelled.owner, "setup");
        assert_eq!(cancelled.attempts[0].id, legacy.attempts[0].id);
        assert_eq!(cancelled.attempts[0].phase, Phase::Cancelled);
        assert!(cancelled.attempts[0].dispatch_ms.is_none());
        assert!(cancelled.attempts[0].detail.contains("Setup specialist retired"));
        complete_root(&mut s, "root-alpha");
        drop(s);

        let mut s = Store::open(&db, "/fixture").unwrap();
        let cancelled = s.task(&task.id).unwrap();
        assert_eq!(cancelled.owner, "setup");
        assert_eq!(cancelled.attempts[0].phase, Phase::Cancelled);
        start_root(&mut s, "session-a", "root-after-reopen");
        let report = crate::session_tasks::tool(
            &mut s, "root-after-reopen", "deck_task_result",
            &json!({"taskId":completed.id,"attempt":1}), "retired-result"
        ).unwrap();
        assert_eq!(report["memberId"], "setup");
        assert_eq!(report["result"]["text"], "readiness checked");
        assert!(crate::session_tasks::tool(
            &mut s, "root-after-reopen", "deck_delegate",
            &json!({"agent":"setup","task":"Try another repair"}), "retired-new"
        ).is_err());
        assert!(crate::session_tasks::tool(
            &mut s, "root-after-reopen", "deck_delegate",
            &json!({"agent":"setup","continueTaskId":completed.id,"task":"Resume the repair"}),
            "retired-continuation"
        ).is_err());
    }

    #[test]
    fn health2_reopen_keeps_only_unclaimed_work_and_rechecks_grants() {
        for (revoke, graceful) in [(false,false),(true,false),(false,true),(true,true)] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("state.db");
            let mut s = Store::open(&db, "/fixture").unwrap();
            s.register_codex("a".repeat(64)).unwrap();
            session(&mut s, "session-a", "root-alpha");
            let task = delegate(&mut s,"root-alpha","not-yet-launched");
            let mut lead=s.get("root-alpha").unwrap().unwrap();
            lead.dispatch_ms=Some(crate::now());
            lead.text="partial".into();
            s.save(&mut lead).unwrap();
            if graceful {
                s.request_receipt_cancel("root-alpha").unwrap();
                s.cancel_tasks_for_shutdown(false).unwrap();
            }
            drop(s);
            let mut s=Store::open(&db,"/fixture").unwrap();
            let prior=s.get("root-alpha").unwrap().unwrap();
            assert_eq!(prior.phase,Phase::Uncertain);
            assert!(!prior.cancel_requested);
            assert_eq!(prior.text,"partial");
            assert_eq!(s.task(&task.id).unwrap().attempts[0].phase,Phase::Accepted);
            if revoke {s.revoke_session_grants("session-a").unwrap();}
            let claim=s.claim_configured_member("",&HashSet::new(),4,Some(4)).unwrap();
            assert_eq!(claim.is_some(),!revoke);
            assert!(s.claim_configured_member("",&HashSet::new(),4,Some(4)).unwrap().is_none());
            let current=s.task(&task.id).unwrap();
            let a=&current.attempts[0];
            assert_eq!(a.id,task.attempts[0].id);
            assert_eq!(a.phase,if revoke {Phase::Cancelled} else {Phase::Preparing});
            assert!(a.dispatch_ms.is_none());
        }
    }

    #[test]
    fn legacy_crlf_dependency_is_claimed_once_after_reopen() {
        // Protects admitted queue work across a restart. Fails if the scheduler
        // cancels a historically valid action or grants two preparation slots.
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, "/fixture").unwrap();
        s.register_codex("a".repeat(64)).unwrap();
        session(&mut s, "session-a", "root-alpha");
        let mut r = s.get("root-alpha").unwrap().unwrap();
        r.dispatch_ms = Some(crate::now());
        s.save(&mut r).unwrap();
        let decision = crate::session_decisions::tool(
            &mut s, &r.id, "deck_decision_open",
            &json!({"commandId":"open-legacy-action","key":"scope","question":"Inspect the fixture?","source":{"promptId":r.id}}),
        ).unwrap();
        complete_root(&mut s, &r.id);
        let reply = serde_json::from_value(json!({
            "api":deck2_shared::API,"id":"root-reply","session":"session-a",
            "prompt":"Allow the exact fixture action","mode":"session_v1"
        }))
        .unwrap();
        let mut r = s.admit(&reply).unwrap();
        r.phase = Phase::Running;
        r.dispatch_ms = Some(crate::now());
        r.thread = Some("root-reply".into());
        r.turn = Some("root-reply".into());
        s.save(&mut r).unwrap();
        let action = "inspect fixture";
        crate::session_decisions::tool(
            &mut s,
            &r.id,
            "deck_decision_resolve",
            &json!({"commandId":"resolve-legacy-action","decisionId":decision["decisionId"],
                "expectedRevision":1,"promptId":r.id,"note":"User authorized inspection",
                "disposition":"allow","action":action}),
        )
        .unwrap();
        let queued = crate::session_tasks::tool(
            &mut s, &r.id, "deck_delegate",
            &json!({"agent":"apply-deep","task":"Inspect the fixture","dependsOn":[decision["decisionId"]],"action":action}),
            "delegate-legacy-action",
        ).unwrap();
        let id = queued["taskId"].as_str().unwrap();
        complete_root(&mut s, &r.id);
        assert_eq!(s.task(id).unwrap().attempts[0].phase, Phase::Accepted);

        // Preserve the Decision and its evidence as written by the legacy validator.
        for (statement, encoded_action) in [
            (
                "UPDATE session_decisions SET body=replace(body,?1,?2)",
                r"inspect\r\nfixture",
            ),
            (
                "UPDATE session_events SET body=replace(body,?1,?2) WHERE kind LIKE 'decision:%'",
                r"inspect\r\nfixture",
            ),
            (
                "UPDATE decision_commands SET fingerprint=replace(fingerprint,?1,?2)",
                r"inspect\r\nfixture",
            ),
            (
                "UPDATE tasks SET body=replace(body,?1,?2)",
                r"inspect\\r\\nfixture",
            ),
            (
                "UPDATE task_calls SET payload=replace(payload,?1,?2)",
                r"inspect\\r\\nfixture",
            ),
        ] {
            s.conn.execute(statement, [action, encoded_action]).unwrap();
        }
        drop(s);

        let mut s = Store::open(&db, "/fixture").unwrap();
        let empty = HashSet::new();
        let task = s.task(id).unwrap();
        assert_eq!(task.attempts[0].phase, Phase::Accepted);
        let state: Value = serde_json::from_str(task.structured.as_deref().unwrap()).unwrap();
        assert_eq!(state["action"], "inspect\r\nfixture");
        assert!(
            crate::session_decisions::stored_dependencies(
                &s,
                &task.session,
                &state["dependsOn"],
                &json!("inspect\nfixture")
            )
            .is_err(),
            "a normalized action is a different authorization"
        );
        let inherited =
            crate::session_decisions::delegation(&s, &r, task.structured.as_deref(), &json!({}))
                .unwrap();
        assert_eq!(inherited["action"], state["action"]);
        assert!(
            crate::session_decisions::delegation(
                &s,
                &r,
                task.structured.as_deref(),
                &json!({"action":state["action"]}),
            )
            .is_err(),
            "new delegation arguments still use strict text validation"
        );

        let mut claimed = s
            .claim_member("", &empty)
            .unwrap()
            .expect("legacy action remains authorized");
        assert_eq!(claimed.id, id);
        assert_eq!(claimed.attempts[0].id, task.attempts[0].id);
        assert_eq!(claimed.attempts[0].phase, Phase::Preparing);
        assert!(s.claim_member("", &empty).unwrap().is_none());
        claimed.attempts[0].phase = Phase::Completed;
        claimed.attempts[0].settled_ms = Some(crate::now());
        s.save_normal_task(&claimed).unwrap();
        assert!(s.claim_member("", &empty).unwrap().is_none());
    }
    fn set_lead_limit(s: &Store, lead: usize) {
        s.set_host_team_defaults(&crate::host_team_defaults::HostTeamDefaults {
            execution_budget: Some(ExecutionBudget {
                lead,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    }

    #[test]
    fn interactive_reservation_skips_automatic_sessions_and_respects_lower_limits() {
        let mut s = store();
        for key in ["alpha", "bravo", "charlie"] {
            let root = format!("root-{key}");
            session(&mut s, &format!("session-{key}"), &root);
            let mut task = delegate(&mut s, &root, key);
            complete_root(&mut s, &root);
            task.attempts[0].phase = Phase::Completed;
            task.attempts[0].settled_ms = Some(crate::now());
            s.save_normal_task(&task).unwrap();
            s.enqueue_task_outcome(&task.id, &task.attempts[0].id)
                .unwrap();
        }
        set_lead_limit(&s, 1);
        assert!(s.claim_next().unwrap().is_none());
        for r in s.pending_receipts().unwrap() {
            assert!(r.detail.contains("interactive-only") && r.detail.contains("Lead budget"), "{}", r.detail);
        }
        session(&mut s, "session-user", "root-user");
        assert!(s.claim_next().unwrap().is_none());
        for r in s.pending_receipts().unwrap().iter().filter(|r| r.continuation.is_some()) {
            assert!(r.detail.contains("session-user") && r.detail.contains("interactive-only"), "{}", r.detail);
        }
        complete_root(&mut s, "root-user");
        set_lead_limit(&s, 3);
        let first = s.claim_next().unwrap().unwrap();
        let second = s.claim_next().unwrap().unwrap();
        assert!(first.continuation.is_some() && second.continuation.is_some());
        assert!(s.claim_next().unwrap().is_none());
        // A dispatched outcome remains automatic when its original row retries.
        let mut retry = s
            .pending_receipts()
            .unwrap()
            .into_iter()
            .find(|r| r.session == "session-charlie")
            .unwrap();
        assert!(retry.detail.contains("interactive") && retry.detail.contains(&first.session)
            && retry.detail.contains(&second.session), "{}", retry.detail);
        retry.dispatch_ms = Some(crate::now());
        s.save(&mut retry).unwrap();
        let input = |id: &str, queue| {
            serde_json::from_value(json!({
                "api":deck2_shared::API, "id":id, "session":"session-user",
                "prompt":"Host task outcome", "mode":"session_v1", "queue":queue
            }))
            .unwrap()
        };
        let direct = s.admit(&input("direct-user", false)).unwrap();
        assert_eq!(direct.phase, Phase::Accepted);
        complete_root(&mut s, &direct.id);
        let queued = s.admit(&input("queued-user", true)).unwrap();
        assert_eq!(s.claim_next().unwrap().unwrap().id, queued.id);
        set_lead_limit(&s, 2);
        for id in [&first.id, &second.id, &queued.id] {
            assert_eq!(s.get(id).unwrap().unwrap().phase, Phase::Accepted);
        }
        complete_root(&mut s, &queued.id);
        assert!(s.admit(&input("over-limit", false)).is_err());
        assert!(s.claim_next().unwrap().is_none());
        complete_root(&mut s, &first.id);
        assert!(s.claim_next().unwrap().is_none());
        complete_root(&mut s, &second.id);
        // An interactive owner can occupy the reserved slot while the other
        // slot goes to the retry. Only automatic owners count against its cap.
        s.admit(&input("next-user", false)).unwrap();
        assert_eq!(s.claim_next().unwrap().unwrap().id, retry.id);
    }

    // Oracle: explicitly configured two Lead slots, one turn per session, with
    // independent delegated capacity and no implicit replay.
    #[test]
    fn two_connected_leads_share_only_the_configured_root_budget() {
        let mut s = store();
        set_lead_limit(&s, 2);
        session(&mut s, "lead-session-a", "lead-root-alpha");
        session(&mut s, "lead-session-b", "lead-root-beta");
        let overlaps:i64=s.conn.query_row("SELECT COUNT(*) FROM session_events WHERE kind LIKE 'receipt:overlap:%'",[],|row|row.get(0)).unwrap();
        assert_eq!(overlaps,2,"same-project Lead overlap is recorded for both immutable attempts");
        s.create_session(&serde_json::from_value(json!({"api":deck2_shared::API,"id":"lead-session-c","title":"C","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap()).unwrap();
        let submit = |id: &str, session: &str, queue: bool| serde_json::from_value(json!({"api":deck2_shared::API,"id":id,"session":session,"prompt":"Continue once","mode":"session_v1","queue":queue})).unwrap();
        assert!(s.admit(&submit("lead-third", "lead-session-c", false)).is_err());
        assert!(s.admit(&submit("lead-duplicate", "lead-session-a", false)).is_err());
        let waiting=s.admit(&submit("lead-queued", "lead-session-c", true)).unwrap();
        assert_eq!(waiting.phase, Phase::Queued);
        assert!(s.claim_next().unwrap().is_none());
        let mut holder = s.session_by_id("lead-session-a").unwrap();
        holder.title = "Payments".into();
        s.save_session(&holder).unwrap();
        assert!(s.claim_next().unwrap().is_none());
        let detail = s.get(&waiting.id).unwrap().unwrap().detail;
        assert!(detail.contains("2/2") && detail.contains("Payments")
            && detail.contains("lead-session-b") && detail.contains("automatically"), "{detail}");
        assert!(!detail.contains("Coordinate"));
        let changes = s.conn.total_changes();
        assert!(s.claim_next().unwrap().is_none());
        assert_eq!(s.conn.total_changes(), changes);
        complete_root(&mut s, "lead-root-alpha");
        let claimed = s.claim_next().unwrap().unwrap();
        assert_eq!(claimed.id, waiting.id);
        assert!(!claimed.detail.contains("Payments"));
        assert!(s.claim_next().unwrap().is_none());
        let mut uncertain=s.get("lead-root-beta").unwrap().unwrap();
        uncertain.phase=Phase::Uncertain;s.save(&mut uncertain).unwrap();
        complete_root(&mut s,&waiting.id);
        session(&mut s,"lead-session-d","lead-root-delta");
        let recorded:bool=s.conn.query_row("SELECT EXISTS(SELECT 1 FROM session_events WHERE session='lead-session-b' AND kind='receipt:overlap:lead-root-delta')",[],|row|row.get(0)).unwrap();
        assert!(recorded,"Uncertain owners must retain same-project overlap attribution");
    }
    #[test]
    fn unsupported_member_binding_is_rejected_before_native_reservation() {
        let mut s=store();session(&mut s,"session-a","root-alpha");
        let mut t=delegate(&mut s,"root-alpha","unsupported");
        t.attempts[0].configuration.as_mut().unwrap().session_contract.as_mut().unwrap().members.get_mut("apply-deep").unwrap().runner_id="unavailable-runner".into();
        s.save_task(&t).unwrap();
        assert!(s.claim_member("",&HashSet::new()).unwrap().is_none(),"Unknown integration must never claim a Codex preparation lease");
        let t=s.task(&t.id).unwrap();assert_eq!(t.attempts[0].phase,Phase::Cancelled);assert!(t.attempts[0].dispatch_ms.is_none());
    }
    // Oracle: separate global/local quotas; round robin sessions, not task row order.
    #[test]
    fn capacity_fairness_drain_and_scoped_uncertainty() {
        let mut s = store();
        session(&mut s, "session-a", "root-alpha");
        let a = delegate(&mut s, "root-alpha", "a1");
        delegate(&mut s, "root-alpha", "a2");
        delegate(&mut s, "root-alpha", "a3");
        complete_root(&mut s, "root-alpha");
        session(&mut s, "session-b", "root-beta");
        let b = delegate(&mut s, "root-beta", "b1");
        delegate(&mut s, "root-beta", "b2");
        let empty = HashSet::new();
        let first = s.claim_member("", &empty).unwrap().unwrap();
        assert_eq!(first.id, a.id);
        let second = s.claim_member(&first.session, &empty).unwrap().unwrap();
        assert_eq!(second.id, b.id);
        let third = s.claim_member(&second.session, &empty).unwrap().unwrap();
        assert_eq!(third.session, "session-a");
        let fourth = s.claim_member(&third.session, &empty).unwrap().unwrap();
        assert_eq!(fourth.session, "session-b");
        assert!(s.claim_member(&fourth.session, &empty).unwrap().is_none());
        let mut pending = s.task(&a.id).unwrap();
        pending.attempts[0].phase = Phase::Cancelling;
        pending.attempts[0].cancel_requested = true;
        s.save_task(&pending).unwrap();
        assert!(
            s.claim_member("", &empty).unwrap().is_none(),
            "cancel intent cannot free a native slot"
        );
        pending.attempts[0].phase = Phase::Uncertain;
        s.save_task(&pending).unwrap();
        assert!(s.claim_member("", &empty).unwrap().is_none());
        // A is still awaiting process settlement; B remains eligible after its own slot drains.
        assert!(s.member_blocks_root(&Mode::SessionV1, "session-a").unwrap());
        assert!(!s.member_blocks_root(&Mode::SessionV1, "session-b").unwrap());
        let mut b = s.task(&b.id).unwrap();
        b.attempts[0].phase = Phase::Completed;
        b.attempts[0].settled_ms = Some(crate::now());
        s.save_normal_task(&b).unwrap();
        let b3 = delegate(&mut s, "root-beta", "b3");
        assert_eq!(
            s.claim_member("session-b", &empty).unwrap().unwrap().id,
            b3.id
        );
        // Overlap attribution is reciprocal and binds immutable attempt identity.
        let first = s.task(&a.id).unwrap();
        let state: Value =
            serde_json::from_str(first.attempts[0].structured.as_deref().unwrap()).unwrap();
        assert_eq!(state["potentiallyMixed"], true);
        assert!(
            state["overlaps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["task"] == b.id)
        );
    }
    #[test]
    fn local_budget_and_live_drain_survive_terminal_rows() {
        let mut s = store();
        let mut config = s.configuration().unwrap();
        config.revision += 1;
        config.max_concurrent_tasks = 1;
        s.save_configuration(&config).unwrap();
        session(&mut s, "session-a", "root-alpha");
        let a = delegate(&mut s, "root-alpha", "a1");
        delegate(&mut s, "root-alpha", "a2");
        s.claim_member("", &HashSet::new()).unwrap().unwrap();
        assert!(s.claim_member("", &HashSet::new()).unwrap().is_none());
        let mut t = s.task(&a.id).unwrap();
        t.attempts[0].phase = Phase::Cancelled;
        t.attempts[0].settled_ms = Some(crate::now());
        s.save_task(&t).unwrap();
        let live = HashSet::from([t.attempts[0].id.clone()]);
        assert!(
            s.claim_member("", &live).unwrap().is_none(),
            "worker cleanup retains local capacity"
        );
        assert!(s.claim_member("", &HashSet::new()).unwrap().is_some());
    }
    #[test]
    fn outcome_wakes_lead_while_sibling_runs_and_deduplicates() {
        let mut s = store();
        session(&mut s, "session-a", "root-alpha");
        delegate(&mut s, "root-alpha", "a1");
        let b = delegate(&mut s, "root-alpha", "a2");
        let mut a = s.claim_member("", &HashSet::new()).unwrap().unwrap();
        s.claim_member("", &HashSet::new()).unwrap().unwrap();
        complete_root(&mut s, "root-alpha");
        a.attempts[0].phase = Phase::Completed;
        a.attempts[0].settled_ms = Some(crate::now());
        s.save_normal_task(&a).unwrap();
        s.enqueue_task_outcome(&a.id, &a.attempts[0].id).unwrap();
        s.enqueue_task_outcome(&a.id, &a.attempts[0].id).unwrap();
        let next = s
            .claim_next()
            .unwrap()
            .expect("independent member cannot block Lead continuation");
        assert!(next.continuation.is_some());
        let sibling = s.task(&b.id).unwrap();
        let state: Value =
            serde_json::from_str(sibling.attempts[0].structured.as_deref().unwrap()).unwrap();
        assert!(
            state["overlaps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["receipt"] == next.id)
        );
        assert_eq!(s.task(&b.id).unwrap().attempts[0].phase, Phase::Preparing);
        assert!(s.claim_next().unwrap().is_none());
        assert_eq!(
            s.all()
                .unwrap()
                .iter()
                .filter(|r| r.continuation.is_some())
                .count(),
            1
        );
    }
    #[tokio::test]
    async fn restart_fences_only_its_own_queued_session() {
        let mut s = store();
        for (id, root, next) in [("session-a", "root-alpha", "next-alpha"), ("session-b", "root-beta", "next-beta")] {
            session(&mut s, id, root);
            complete_root(&mut s, root);
            s.admit(&serde_json::from_value(json!({"api":deck2_shared::API,"id":next,
                "session":id,"prompt":"Continue","mode":"session_v1","queue":true})).unwrap()).unwrap();
        }
        let app = App::new(s, "localhost".into(), "/fixture".into(), None, "admin".into(), "recover".into());
        let scope = tempfile::tempdir().unwrap();
        *app.scope_root.lock().unwrap() = Some(scope.path().into());
        app.active.lock().unwrap().insert("session-restart:session-a".into(), tokio::sync::watch::channel(false).0);
        app.pump_queue();
        // Claims are synchronous. Inspect before yielding to the spawned worker.
        let s = app.store.lock().unwrap();
        assert_eq!(s.get("next-alpha").unwrap().unwrap().phase, Phase::Queued);
        assert!(s.get("next-alpha").unwrap().unwrap().detail.contains("session-a"));
        assert_eq!(s.get("next-beta").unwrap().unwrap().phase, Phase::Accepted);
    }

    #[test]
    fn settled_member_releases_queued_work_unless_cleanup_is_uncertain() {
        let mut s = store();
        session(&mut s, "session-a", "root-alpha");
        let mut task = delegate(&mut s, "root-alpha", "first");
        let next = delegate(&mut s, "root-alpha", "second");
        complete_root(&mut s, "root-alpha");
        s.admit(&serde_json::from_value(json!({"api":deck2_shared::API,"id":"next-alpha",
            "session":"session-a","prompt":"Continue","mode":"session_v1","queue":true})).unwrap()).unwrap();
        task.attempts[0].phase = Phase::Uncertain;
        task.attempts[0].settled_ms = Some(crate::now());
        task.attempts[0].detail = "member_cleanup_uncertain:stop failed".into();
        s.save_task(&task).unwrap();
        assert!(s.claim_next().unwrap().is_none());
        assert!(s.claim_member("", &HashSet::new()).unwrap().is_none());
        task.attempts[0].detail = "Unknown result".into();
        s.save_task(&task).unwrap();
        let mut queued = s.get("next-alpha").unwrap().unwrap();
        let wait = s.explain_member_wait(&queued.mode, &queued.session).unwrap();
        s.update_scheduler_wait(&mut queued, wait).unwrap();
        assert!(!s.get("next-alpha").unwrap().unwrap().detail.starts_with("Waiting for subagent "));
        let mut live = LiveRoots::default();
        assert!(s.independent_member_worker(&task.attempts[0].id, &mut live).unwrap());
        assert!(s.claim_next_with_limit(&live, 2, &mut None).unwrap().is_none());
        assert_eq!(s.claim_next().unwrap().unwrap().id, "next-alpha");
        assert_eq!(s.claim_member("", &HashSet::new()).unwrap().unwrap().id, next.id);
    }

    #[test]
    fn settled_member_failure_releases_existing_lead_input_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut store = Store::open(&db, "/fixture").unwrap();
        store.register_codex("a".repeat(64)).unwrap();
        session(&mut store, "session-a", "root-alpha");
        let mut task = delegate(&mut store, "root-alpha", "a1");
        complete_root(&mut store, "root-alpha");
        let attempt = &mut task.attempts[0];
        attempt.phase = Phase::Uncertain;
        attempt.dispatch_ms = Some(crate::now());
        attempt.settled_ms = Some(crate::now());
        attempt.detail = "Member deadline exceeded".into();
        store.save_task(&task).unwrap();
        let input = serde_json::from_value(json!({"api":deck2_shared::API,"id":"queued-after-timeout",
            "session":"session-a","prompt":"Continue once","mode":"session_v1","queue":true})).unwrap();
        store.admit(&input).unwrap();
        drop(store);
        let mut store = Store::open(&db, "/fixture").unwrap();
        assert_eq!(store.task(&task.id).unwrap().attempts[0].phase, Phase::Failed);
        assert_eq!(store.claim_next().unwrap().unwrap().id, "queued-after-timeout");
        assert!(store.claim_next().unwrap().is_none());
    }

    // Oracle: after a restart, queued Lead input waits (and says why) while the
    // dispatched member's process group lives, then is claimed exactly once
    // after it exits. The member never replays; its outcome notice follows.
    #[test]
    fn stopped_codex_member_releases_queued_lead_input_after_restart() {
        use std::os::unix::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, "/fixture").unwrap();
        s.register_codex("a".repeat(64)).unwrap();
        session(&mut s, "session-a", "root-alpha");
        let t = delegate(&mut s, "root-alpha", "a1");
        let unrecorded = delegate(&mut s, "root-alpha", "a2");
        let mut process = std::process::Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
        let mut claimed = s.claim_member("", &HashSet::new()).unwrap().unwrap();
        assert_eq!(claimed.id, t.id);
        claimed.attempts[0].phase = Phase::Running;
        claimed.attempts[0].native_pid = Some(process.id());
        claimed.attempts[0].dispatch_ms = Some(crate::now());
        claimed.attempts[0].text = "partial member output".into();
        s.save_task(&claimed).unwrap();
        complete_root(&mut s, "root-alpha");
        let input = serde_json::from_value(json!({"api":deck2_shared::API,"id":"queued-after-reboot",
            "session":"session-a","prompt":"Continue once","mode":"session_v1","queue":true})).unwrap();
        s.admit(&input).unwrap();
        drop(s);

        let mut s = Store::open(&db, "/fixture").unwrap();
        assert_eq!(s.task(&t.id).unwrap().attempts[0].phase, Phase::Uncertain);
        let none = HashSet::new();
        assert!(crate::codex_member::settle_recovered(&mut s, &none).unwrap(), "live group must retry");
        assert!(s.claim_next().unwrap().is_none());
        let waiting = s.get("queued-after-reboot").unwrap().unwrap();
        assert!(waiting.detail.contains(&format!("process {}", process.id())), "{}", waiting.detail);
        assert!(s.claim_next().unwrap().is_none());

        process.kill().unwrap();
        process.wait().unwrap();
        assert!(!crate::codex_member::settle_recovered(&mut s, &none).unwrap());
        let settled = s.task(&t.id).unwrap();
        assert_eq!(settled.attempts[0].phase, Phase::Failed);
        assert!(settled.attempts[0].settled_ms.is_some());
        assert_eq!(settled.attempts[0].text, "partial member output");
        assert_eq!(settled.attempts.len(), 1, "no replay attempt");
        // An unclaimed admission is distinct from a possibly dispatched
        // attempt. Preserve its identity and require a fresh authority check.
        let pending = s.task(&unrecorded.id).unwrap();
        assert_eq!(pending.attempts.len(), 1);
        assert_eq!(pending.attempts[0].id, unrecorded.attempts[0].id);
        assert_eq!(pending.attempts[0].phase, Phase::Accepted);
        assert!(pending.attempts[0].dispatch_ms.is_none());
        let mut queued = s.get("queued-after-reboot").unwrap().unwrap();
        let wait = s.explain_member_wait(&queued.mode, &queued.session).unwrap();
        s.update_scheduler_wait(&mut queued, wait).unwrap();
        assert_eq!(s.get("queued-after-reboot").unwrap().unwrap().detail, "Waiting in the durable queue; definitely undispatched");
        assert_eq!(s.claim_next().unwrap().unwrap().id, "queued-after-reboot");
        assert!(s.claim_next().unwrap().is_none(), "one Lead turn at a time");
        let notices: Vec<_> = s.all().unwrap().into_iter().filter(|r| r.continuation.is_some()).collect();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].phase, Phase::Queued);
        assert!(!crate::codex_member::settle_recovered(&mut s, &none).unwrap());
        assert_eq!(s.all().unwrap().iter().filter(|r| r.continuation.is_some()).count(), 1, "notice is not duplicated");
        complete_root(&mut s, "queued-after-reboot");
        let original = s.claim_next().unwrap().unwrap();
        assert_eq!(original.id, notices[0].id);
        s.request_receipt_cancel(&original.id).unwrap();
        drop(s);
        let mut s = Store::open(&db, "/fixture").unwrap();
        let recovered = s.claim_next().unwrap().unwrap();
        assert_eq!(recovered.id, original.id);
        assert_eq!(recovered.attempt, original.attempt);
        assert_eq!(recovered.continuation, original.continuation);
        assert!(s.claim_next().unwrap().is_none());
    }

    // A member that never recorded its process stays owned; the queue explains
    // how to continue instead of guessing.
    #[test]
    fn unrecorded_member_process_keeps_queue_and_explains_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, "/fixture").unwrap();
        s.register_codex("a".repeat(64)).unwrap();
        session(&mut s, "session-a", "root-alpha");
        let t = delegate(&mut s, "root-alpha", "a1");
        s.claim_member("", &HashSet::new()).unwrap().unwrap();
        complete_root(&mut s, "root-alpha");
        let input = serde_json::from_value(json!({"api":deck2_shared::API,"id":"queued-unprovable",
            "session":"session-a","prompt":"Continue once","mode":"session_v1","queue":true})).unwrap();
        s.admit(&input).unwrap();
        drop(s);
        let mut s = Store::open(&db, "/fixture").unwrap();
        assert!(!crate::codex_member::settle_recovered(&mut s, &HashSet::new()).unwrap());
        assert_eq!(s.task(&t.id).unwrap().attempts[0].phase, Phase::Uncertain);
        assert!(s.claim_next().unwrap().is_none());
        let detail = s.get("queued-unprovable").unwrap().unwrap().detail;
        assert!(detail.contains("session-a"), "{detail}");
        assert!(detail.contains("deck2 recover --confirm-native-stopped"), "{detail}");
        let mut queued = s.get("queued-unprovable").unwrap().unwrap();
        for notice in ["Waiting for approval", "Waiting for codex update", crate::projects::RECONNECT,
                       "Queued message reserved for live delivery"] {
            queued.detail = notice.into();
            s.save(&mut queued).unwrap();
            assert!(s.claim_next().unwrap().is_none());
            assert_eq!(s.get(&queued.id).unwrap().unwrap().detail, notice);
            s.update_scheduler_wait(&mut queued, None).unwrap();
            assert_eq!(queued.detail, notice);
        }
    }

    // Protects spawn-before-dispatch recovery: Preparing is an ownership claim,
    // even without an acknowledged turn or PID publication. Never auto-replay.
    #[test]
    fn recovery_retains_preparing_claim_without_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, "/fixture").unwrap();
        s.register_codex("a".repeat(64)).unwrap();
        session(&mut s, "session-a", "root-alpha");
        let t = delegate(&mut s, "root-alpha", "a1");
        s.claim_member("", &HashSet::new()).unwrap().unwrap();
        complete_root(&mut s, "root-alpha");
        drop(s);
        let mut recovered = Store::open(&db, "/fixture").unwrap();
        let t = recovered.task(&t.id).unwrap();
        let a = &t.attempts[0];
        assert_eq!(a.phase, Phase::Uncertain);
        assert!(a.cancel_requested);
        assert!(a.dispatch_ms.is_none());
        assert!(a.settled_ms.is_none());
        assert!(
            recovered
                .claim_member("", &HashSet::new())
                .unwrap()
                .is_none()
        );
        session(&mut recovered, "session-b", "root-beta");
        let b = delegate(&mut recovered, "root-beta", "b1");
        assert_eq!(
            recovered
                .claim_member("", &HashSet::new())
                .unwrap()
                .unwrap()
                .id,
            b.id
        );
    }
    #[test]
    fn canonical_configuration_controls_admission_without_killing_live_owners() {
        let mut s = store();
        session(&mut s, "session-a", "root-alpha");
        delegate(&mut s, "root-alpha", "a1");
        delegate(&mut s, "root-alpha", "a2");
        delegate(&mut s, "root-alpha", "a3");
        let defaults = serde_json::from_value(json!({"executionBudget":{"lead":2,"delegated":2},"maxConcurrentTasks":2})).unwrap();
        s.set_host_team_defaults(&defaults).unwrap();
        assert_eq!(s.host_team_defaults().unwrap(), defaults);
        assert_eq!(s.lead_limit().unwrap(), 2);
        assert!(s.claim_member("", &HashSet::new()).unwrap().is_some());
        assert!(s.claim_member("", &HashSet::new()).unwrap().is_some());
        assert!(s.claim_member("", &HashSet::new()).unwrap().is_none());
        s.set_host_team_defaults(&serde_json::from_value(json!({"executionBudget":{"delegated":1}})).unwrap()).unwrap();
        assert!(s.claim_member("", &HashSet::new()).unwrap().is_none());
        assert_eq!(
            s.tasks()
                .unwrap()
                .iter()
                .filter(|t| t.attempts[0].phase == Phase::Preparing)
                .count(),
            2
        );
        for invalid in [
            json!({"executionBudget":{"delegated":0}}),
            json!({"executionBudget":{"delegated":5}}),
            json!({"maxConcurrentTasks":0}),
            json!({"maxConcurrentTasks":1.5}),
        ] {
            assert!(serde_json::from_value(invalid).map_err(|e| e.to_string()).and_then(|defaults| s.set_host_team_defaults(&defaults)).is_err());
        }
    }
    // protects: persisted per-session FIFO despite clock rollback, idempotence,
    // restart visibility, cancellation, uncertainty and single-turn ownership.
    #[test]
    fn queued_input_uses_durable_arrival_order_after_reopen() {
        let mut s=store();session(&mut s,"queue-session","queue-root");
        let input=|id:&str| serde_json::from_value(json!({"api":deck2_shared::API,"id":id,"session":"queue-session","prompt":id,"mode":"session_v1","queue":true})).unwrap();
        for id in ["queue-first","queue-cancel","queue-last"] {s.admit(&input(id)).unwrap();}
        let mut first=s.get("queue-first").unwrap().unwrap();first.accepted_ms=crate::now()+60_000;s.save(&mut first).unwrap();
        let mut last=s.get("queue-last").unwrap().unwrap();last.accepted_ms=1;s.save(&mut last).unwrap();
        s.request_cancel("queue-cancel").unwrap();
        let mut root=s.get("queue-root").unwrap().unwrap();root.phase=Phase::Uncertain;s.save(&mut root).unwrap();
        let d=tempfile::tempdir().unwrap();let db=d.path().join("state.sqlite");
        s.conn.backup("main",&db,None).unwrap();drop(s);
        let mut s=Store::open(&db,"/fixture").unwrap();
        assert_eq!(s.admit(&input("queue-first")).unwrap().id,"queue-first");
        assert_eq!(s.all().unwrap().len(),4);
        assert!(s.claim_next().unwrap().is_none(),"uncertain previous turn must fence dispatch after restart");
        complete_root(&mut s,"queue-root");
        assert_eq!(s.claim_next().unwrap().unwrap().id,"queue-first","wall time must not reorder durable input");
        assert!(s.claim_next().unwrap().is_none(),"claimed turn owns the native thread");
        complete_root(&mut s,"queue-first");
        assert_eq!(s.claim_next().unwrap().unwrap().id,"queue-last");
        assert!(s.claim_next().unwrap().is_none());
        assert_eq!(s.get("queue-cancel").unwrap().unwrap().phase,Phase::Cancelled);
    }

    fn opencode_assignment() -> deck2_shared::MemberAssignment {
        deck2_shared::MemberAssignment {
            runner_id: "opencode".into(),
            model_id: "a/model/revision".into(),
            thinking: None,
        }
    }
    fn bind_opencode_snapshot(
        snapshot: &mut deck2_shared::AdmissionSnapshot,
        role: &str,
        protocol: &str,
        version: &str,
        qualification: &str,
    ) -> String {
        let hex = "b".repeat(64);
        let binding = deck2_shared::RunnerBinding {
            path: "/fixture/opencode".into(),
            executable: hex.clone(),
            ownership: "external_unknown".into(),
            model: None,
            qualification: qualification.into(),
            catalog: None,
        };
        snapshot
            .session_contract
            .as_mut()
            .unwrap()
            .members
            .insert(role.into(), opencode_assignment());
        snapshot.runner = Some(binding.clone());
        snapshot.native = Some(deck2_shared::NativeBinding {
            runner: deck2_shared::NativeRunner::Opencode,
            protocol: protocol.into(),
            version: version.into(),
            executable: binding,
            storage: hex.clone(),
            configuration: hex.clone(),
            role: hex.clone(),
        });
        hex
    }
    fn bind_opencode_lead(
        s: &mut Store,
        session_id: &str,
        receipt_ids: &[&str],
        protocol: &str,
        version: &str,
        qualification: &str,
    ) {
        let mut session = s.session_by_id(session_id).unwrap();
        session
            .contract
            .as_mut()
            .unwrap()
            .members
            .insert("lead".into(), opencode_assignment());
        s.save_session(&session).unwrap();
        for id in receipt_ids {
            let mut receipt = s.get(id).unwrap().unwrap();
            bind_opencode_snapshot(
                receipt.configuration.as_mut().unwrap(),
                "lead",
                protocol,
                version,
                qualification,
            );
            s.save(&mut receipt).unwrap();
        }
    }
    fn bind_opencode_member(
        s: &mut Store,
        task_id: &str,
        protocol: &str,
        version: &str,
        qualification: &str,
    ) {
        let mut task = s.task(task_id).unwrap();
        let attempt = &mut task.attempts[0];
        let hex = bind_opencode_snapshot(
            attempt.configuration.as_mut().unwrap(),
            "apply-deep",
            protocol,
            version,
            qualification,
        );
        attempt.requested_model = "a/model/revision".into();
        attempt.provenance = deck2_shared::NativeProvenance {
            runner: format!("opencode {version}"),
            integration: crate::connected_opencode::INTEGRATION_MEMBER.into(),
            executable: hex.clone(),
            storage: hex.clone(),
            content: hex,
        };
        s.save_task(&task).unwrap();
    }

    // Protects cross-session scheduling when an admitted OpenCode 2.x ACP Lead
    // is active, uncertain, or draining while keeping same-session FIFO, Lead
    // slot caps, legacy exclusion, and unadmitted OpenCode 1.x fencing intact.
    #[test]
    fn opencode_lead_shares_slots_without_weakening_fencing_or_limits() {
        use crate::connected_opencode::{PROTOCOL, QUALIFICATION, VERSION_FAMILY};
        let mut s = store();
        let submit = |id: &str, session: &str, queue: bool| {
            serde_json::from_value(json!({
                "api": deck2_shared::API, "id": id, "session": session,
                "prompt": id, "mode": "session_v1", "queue": queue
            }))
            .unwrap()
        };
        session(&mut s, "oc-session-a", "oc-root-alpha");
        s.admit(&submit("oc-same-session", "oc-session-a", true)).unwrap();
        bind_opencode_lead(
            &mut s,
            "oc-session-a",
            &["oc-root-alpha", "oc-same-session"],
            PROTOCOL,
            VERSION_FAMILY,
            QUALIFICATION,
        );
        s.create_session(&serde_json::from_value(json!({
            "api": deck2_shared::API, "id": "codex-session-b", "title": "B",
            "members": {"lead": {"runnerId": "codex", "modelId": "gpt-6.1-sol"}}
        })).unwrap()).unwrap();
        s.admit(&submit("codex-root-beta", "codex-session-b", true)).unwrap();
        assert_eq!(
            crate::member_integration::Integration::for_receipt(
                &s.get("oc-root-alpha").unwrap().unwrap()
            ),
            Ok(crate::member_integration::Integration::OpenCode)
        );
        assert!(
            s.claim_next_with_limit(&LiveRoots::default(), 1, &mut None).unwrap().is_none(),
            "Lead cap=1 must hold unrelated runner while OpenCode Lead runs"
        );
        let claimed = s
            .claim_next_with_limit(&LiveRoots::default(), 2, &mut None)
            .unwrap()
            .expect("Codex Lead must proceed while OpenCode 2.x Lead runs");
        assert_eq!(claimed.id, "codex-root-beta");
        let overlaps: i64 = s.conn.query_row(
            "SELECT COUNT(*) FROM session_events WHERE kind IN ('receipt:overlap:oc-root-alpha', 'receipt:overlap:codex-root-beta')",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(overlaps, 2, "reciprocal overlap recorded for OpenCode and Codex Leads");

        s.create_session(&serde_json::from_value(json!({
            "api": deck2_shared::API, "id": "codex-session-c", "title": "C",
            "members": {"lead": {"runnerId": "codex", "modelId": "gpt-6.1-sol"}}
        })).unwrap()).unwrap();
        s.admit(&submit("codex-root-gamma", "codex-session-c", true)).unwrap();
        assert!(
            s.claim_next_with_limit(&LiveRoots::default(), 2, &mut None).unwrap().is_none(),
            "Lead cap=2 must hold third session"
        );
        complete_root(&mut s, "codex-root-beta");
        assert_eq!(
            s.claim_next_with_limit(&LiveRoots::default(), 2, &mut None).unwrap().unwrap().id,
            "codex-root-gamma"
        );
        complete_root(&mut s, "codex-root-gamma");
        assert!(
            s.claim_next_with_limit(&LiveRoots::default(), 2, &mut None).unwrap().is_none(),
            "same-session OpenCode queue must wait for active turn"
        );

        let mut uncertain = s.get("oc-root-alpha").unwrap().unwrap();
        uncertain.phase = Phase::Uncertain;
        s.save(&mut uncertain).unwrap();
        assert!(
            s.claim_next_with_limit(&LiveRoots::default(), 2, &mut None).unwrap().is_none(),
            "uncertain OpenCode Lead must fence its own session"
        );
        s.admit(&submit("codex-root-delta", "codex-session-b", true)).unwrap();
        assert_eq!(
            s.claim_next_with_limit(&LiveRoots::default(), 2, &mut None).unwrap().unwrap().id,
            "codex-root-delta",
            "uncertain OpenCode Lead must not block unrelated Codex Lead within budget"
        );

        complete_root(&mut s, "oc-root-alpha");
        let draining = HashSet::from(["oc-root-alpha".to_string()]);
        assert!(
            s.claim_next_with_limit(&LiveRoots { workers: draining, ..Default::default() }, 2, &mut None).unwrap().is_none(),
            "draining OpenCode Lead keeps its own session fenced"
        );
        assert_eq!(
            s.claim_next_with_limit(&LiveRoots::default(), 2, &mut None).unwrap().unwrap().id,
            "oc-same-session",
            "OpenCode Lead proceeds while Codex Lead occupies the other slot"
        );

        complete_root(&mut s, "oc-same-session");
        complete_root(&mut s, "codex-root-delta");
        let mut legacy_root = s.get("oc-same-session").unwrap().unwrap();
        legacy_root.id = "legacy-team-root".into();
        legacy_root.session = "legacy-session".into();
        legacy_root.mode = Mode::Team;
        legacy_root.phase = Phase::Running;
        assert!(
            s.lead_wait(&Mode::SessionV1, "oc-session-a", &LeadSlots::new(2, &[legacy_root]).unwrap(), false)
                .unwrap().is_some(),
            "legacy non-SessionV1 root must still block connected OpenCode Lead"
        );

        bind_opencode_lead(
            &mut s,
            "oc-session-a",
            &["oc-root-alpha"],
            "http-sse",
            "1.19.1",
            "deck2-opencode-1.19.1-http-sse-v1",
        );
        let mut legacy_oc = s.get("oc-root-alpha").unwrap().unwrap();
        legacy_oc.phase = Phase::Running;
        s.save(&mut legacy_oc).unwrap();
        assert!(crate::member_integration::Integration::for_receipt(&legacy_oc).is_err());
        s.admit(&submit("codex-after-legacy", "codex-session-b", true)).unwrap();
        assert!(
            s.claim_next_with_limit(&LiveRoots::default(), 2, &mut None).unwrap().is_none(),
            "unadmitted legacy OpenCode 1.x Lead must remain exclusive"
        );
        legacy_oc.phase = Phase::Uncertain;
        s.save(&mut legacy_oc).unwrap();
        assert!(s.claim_next().unwrap().is_none());
        complete_root(&mut s, &legacy_oc.id);
        assert_eq!(s.claim_next().unwrap().unwrap().id, "codex-after-legacy");
    }

    // Protects independent scheduling for admitted OpenCode 2.x ACP members:
    // unrelated Leads and members run within budget, uncertainty stays scoped
    // to its session, legacy modes stay blocked, and legacy 1.x stays exclusive.
    #[test]
    fn opencode_member_runs_independently_with_scoped_uncertainty_and_legacy_fence() {
        use crate::connected_opencode::{PROTOCOL, QUALIFICATION, VERSION_FAMILY};
        let mut s = store();
        session(&mut s, "oc-mem-session-a", "oc-mem-root-alpha");
        let oc_task = delegate(&mut s, "oc-mem-root-alpha", "oc-m1");
        bind_opencode_member(&mut s, &oc_task.id, PROTOCOL, VERSION_FAMILY, QUALIFICATION);
        let claimed = s
            .claim_configured_member("", &HashSet::new(), 4, Some(4))
            .unwrap()
            .expect("OpenCode 2.x member should claim a delegated slot");
        assert_eq!(claimed.id, oc_task.id);
        assert!(s.independent_member_worker(&claimed.attempts[0].id, &mut LiveRoots::default()).unwrap());
        assert!(!s.member_blocks_root(&Mode::SessionV1, "oc-mem-session-a").unwrap());
        assert!(!s.member_blocks_root(&Mode::SessionV1, "oc-mem-session-b").unwrap());
        assert!(s.member_blocks_root(&Mode::Team, "oc-mem-session-b").unwrap());

        session(&mut s, "oc-mem-session-b", "oc-mem-root-beta");
        let codex_task = delegate(&mut s, "oc-mem-root-beta", "codex-m1");
        assert!(
            s.claim_configured_member("", &HashSet::new(), 1, Some(1)).unwrap().is_none(),
            "global delegated cap=1 must hold sibling member while OpenCode member runs"
        );
        let claimed_b = s
            .claim_configured_member("", &HashSet::new(), 2, Some(2))
            .unwrap()
            .expect("Codex member must proceed while OpenCode 2.x member runs");
        assert_eq!(claimed_b.id, codex_task.id);

        let mut done_oc = s.task(&oc_task.id).unwrap();
        done_oc.attempts[0].phase = Phase::Completed;
        done_oc.attempts[0].settled_ms = Some(crate::now());
        s.save_task(&done_oc).unwrap();
        let oc_task_2 = delegate(&mut s, "oc-mem-root-alpha", "oc-m2");
        bind_opencode_member(&mut s, &oc_task_2.id, PROTOCOL, VERSION_FAMILY, QUALIFICATION);
        let claimed_oc_2 = s
            .claim_configured_member("", &HashSet::new(), 2, Some(2))
            .unwrap()
            .expect("OpenCode 2.x member must proceed while Codex member runs");
        assert_eq!(claimed_oc_2.id, oc_task_2.id);

        let mut uncertain_oc = s.task(&oc_task_2.id).unwrap();
        uncertain_oc.attempts[0].phase = Phase::Uncertain;
        s.save_task(&uncertain_oc).unwrap();
        assert!(s.member_blocks_root(&Mode::SessionV1, "oc-mem-session-a").unwrap());
        assert!(!s.member_blocks_root(&Mode::SessionV1, "oc-mem-session-b").unwrap());
        let _a_blocked = delegate(&mut s, "oc-mem-root-alpha", "a-blocked");
        let b_next = delegate(&mut s, "oc-mem-root-beta", "b-next");
        let claimed_next = s
            .claim_configured_member("", &HashSet::new(), 4, Some(4))
            .unwrap()
            .expect("unrelated session member must proceed while OpenCode member is uncertain");
        assert_eq!(claimed_next.id, b_next.id);

        let mut legacy = store();
        session(&mut legacy, "legacy-oc-session", "legacy-oc-root");
        session(&mut legacy, "other-session", "other-root");
        let legacy_task = delegate(&mut legacy, "legacy-oc-root", "legacy-m1");
        delegate(&mut legacy, "other-root", "other-m1");
        bind_opencode_member(
            &mut legacy,
            &legacy_task.id,
            "http-sse",
            "1.19.1",
            "deck2-opencode-1.19.1-http-sse-v1",
        );
        let mut legacy_task = legacy.task(&legacy_task.id).unwrap();
        legacy_task.attempts[0].phase = Phase::Preparing;
        legacy.save_task(&legacy_task).unwrap();
        assert!(!legacy.independent_member_worker(&legacy_task.attempts[0].id, &mut LiveRoots::default()).unwrap());
        assert!(legacy.member_blocks_root(&Mode::SessionV1, "other-session").unwrap());
        assert!(
            legacy
                .claim_configured_member("", &HashSet::new(), 4, Some(4))
                .unwrap()
                .is_none(),
            "unadmitted legacy OpenCode 1.x member must remain exclusive"
        );
    }

}
