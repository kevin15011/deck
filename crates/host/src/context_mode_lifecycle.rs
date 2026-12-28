use super::{Outcome, Status};
use std::path::{Path, PathBuf};

#[path = "context_mode_generation.rs"]
mod generation;

pub(crate) use generation::{claude_runtime, codex_runtime};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Operation {
    Install,
    Update,
    Migrate,
    Refresh,
    Repair,
    Enable,
    Disable,
    Uninstall,
}

pub(super) struct Report {
    pub status: Status,
    pub outcome: Option<Outcome>,
    pub source: String,
    pub plugin: String,
    pub mcp: String,
    pub hooks: String,
    pub effective: String,
    pub loaded_version: Option<String>,
    pub available_version: Option<String>,
    pub verified: bool,
    pub actions: Vec<Operation>,
    pub diagnostic: Option<String>,
    // Repair can be offered even when Refresh has no authority to write.
    pub refresh_repairs: bool,
}

impl Report {
    pub fn new(status: Status) -> Self {
        Self {
            status,
            outcome: None,
            source: "unknown".into(),
            plugin: "unknown".into(),
            mcp: "unverified".into(),
            hooks: "unverified".into(),
            effective: "unverified".into(),
            loaded_version: None,
            available_version: None,
            verified: false,
            actions: vec![Operation::Refresh],
            diagnostic: None,
            refresh_repairs: false,
        }
    }

    fn observation(&self) -> Self {
        Self {
            status: Status {
                state: self.status.state,
                version: self.status.version.clone(),
                detail: self.status.detail,
            },
            outcome: None,
            source: self.source.clone(),
            plugin: self.plugin.clone(),
            mcp: self.mcp.clone(),
            hooks: self.hooks.clone(),
            effective: self.effective.clone(),
            loaded_version: self.loaded_version.clone(),
            available_version: self.available_version.clone(),
            verified: self.verified,
            actions: self.actions.clone(),
            diagnostic: self.diagnostic.clone(),
            refresh_repairs: self.refresh_repairs,
        }
    }
}

pub(super) struct Probe {
    pub version: Option<String>,
    pub tools: Vec<String>,
}

#[path = "context_mode_preferences.rs"]
mod preferences;
#[path = "context_mode_probe.rs"]
mod transport;
pub(super) use transport::probe;

use super::{INSTALL, State, agy, claude, home, manage, opencode, runners};
use crate::{managed_tools::OwnedLock, server::App};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::Notify;

const RUNNERS: [&str; 4] = ["codex", "claude", "opencode", "agy"];
const CHECK_INTERVAL: Duration = Duration::from_secs(15);

pub(super) fn supported(runner: &str) -> bool {
    RUNNERS.contains(&runner)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Desired {
    #[default]
    Native,
    Enabled,
    Disabled,
}

#[derive(Default)]
pub(crate) struct Runtime {
    entries: Mutex<HashMap<String, Entry>>,
    observations: Mutex<Vec<std::sync::Weak<RuntimeEvidence>>>,
    wake: Notify,
    started: OnceLock<()>,
}

#[derive(Default)]
struct Entry {
    project: Option<String>,
    report: Option<(String, Report)>,
    reconciled: Option<String>,
}

impl Entry {
    fn needs_refresh(&self, generation: &str) -> bool {
        self.reconciled.as_deref() != Some(generation)
    }

    fn publish(&mut self, before: &str, after: String, mut report: Report) {
        if before != after {
            self.report = None;
            self.reconciled = None;
            return;
        }
        report.outcome = None;
        self.report = Some((after, report));
    }
}

pub(super) struct Snapshot {
    pub report: Report,
    pub desired: Desired,
    pub pending: bool,
}

impl Snapshot {
    fn new(mut report: Report, desired: Desired, owned: bool, pending: bool) -> Self {
        if desired == Desired::Disabled {
            report.status.state = State::Disabled;
            report.status.detail = "Deck has disabled Context Mode for future launches.";
            report.effective = "disabled".into();
            report.verified = false;
            report
                .actions
                .retain(|action| matches!(action, Operation::Refresh | Operation::Uninstall));
        }
        if !owned {
            report
                .actions
                .retain(|action| *action != Operation::Uninstall);
        }
        report.actions.push(if desired == Desired::Disabled {
            Operation::Enable
        } else {
            Operation::Disable
        });
        Self {
            report,
            desired,
            pending,
        }
    }

    pub(super) fn failed(error: String) -> Self {
        Self::new(failed_report(error), Desired::Native, false, false)
    }
}

fn failed_report(error: String) -> Report {
    let mut report = Report::new(Status::new(
        State::CheckFailed,
        "Context Mode could not be checked on this host.",
    ));
    report.diagnostic = Some(error);
    report
}

fn runner_root(runner: &str, home: &Path) -> Result<PathBuf, String> {
    match runner {
        "codex" => runners::codex_home(home),
        "claude" => runners::claude_home(home),
        "opencode" => crate::connected_opencode::source::root(),
        "agy" => Ok(crate::agy::global_profile_root(home)),
        _ => Err("Unsupported Context Mode runner".into()),
    }
}

struct Selection {
    root: PathBuf,
    state: PathBuf,
    binary: Option<PathBuf>,
    // Native executable bindings and OpenCode's merged configuration can vary by project.
    project: String,
    trusted: bool,
}

impl Selection {
    fn read(app: &App, runner: &str) -> Result<Self, String> {
        let home = home()?;
        let root = runner_root(runner, &home)?;
        let binary = match runner {
            "codex" => Some(app.selected_binary()?),
            "claude" => crate::claude::executable().ok(),
            "opencode" => crate::connected_opencode::source::executable().ok(),
            "agy" => crate::agy::executable().ok(),
            _ => None,
        };
        Ok(Self {
            root,
            state: preferences::root(&home),
            binary,
            project: app.project.clone(),
            trusted: app.store.lock().unwrap().trusted_project(&app.project)?,
        })
    }

    fn runtime(&self, runner: &str) -> String {
        if runner == "claude" {
            claude_runtime(&self.root, &self.project)
        } else {
            fingerprint(runner, &self.root)
        }
    }

    fn package(&self, runner: &str) -> Result<Option<uuid::Uuid>, String> {
        match runner {
            "opencode" => {
                crate::connected_opencode::source::context_mode::package::current(&self.root)
                    .map(|selected| selected.map(|s| s.id))
            }
            "agy" => crate::agy::context_mode::Selection::read(&self.state.join("agy-package"))
                .map(|selected| selected.active.map(|s| s.id)),
            _ => Ok(None),
        }
    }

    fn owned(&self, runner: &str, policy: &preferences::Policy) -> bool {
        if matches!(runner, "opencode" | "agy") {
            self.package(runner)
                .ok()
                .flatten()
                .is_some_and(|id| policy.owns_package(&self.root, id))
        } else {
            policy.owns(&self.root)
        }
    }

    fn generation(&self, runner: &str) -> String {
        generation::selection(
            runner,
            &self.root,
            &self.state,
            self.binary.as_deref(),
            Path::new(&self.project),
            self.trusted,
        )
    }
}

pub(crate) fn enabled(runner: &str) -> bool {
    home()
        .and_then(|home| preferences::read(&preferences::root(&home), runner))
        .is_ok_and(|policy| policy.desired != Desired::Disabled)
}

pub(crate) fn fingerprint(runner: &str, root: &Path) -> String {
    let state = home().map(|home| preferences::root(&home)).ok();
    generation::runtime(runner, root, state.as_deref())
}

pub(crate) struct RuntimeEvidence {
    runner: &'static str,
    project: String,
    generation: String,
    version: Option<String>,
    tools_verified: bool,
}

pub(crate) type Observation = std::sync::Arc<RuntimeEvidence>;

impl Runtime {
    // The owning process holds the strong reference through active and parked
    // phases. A settled process cannot attest to a future launch.
    pub(crate) fn record(
        &self,
        runner: &'static str,
        project: &str,
        generation: &str,
        version: Option<String>,
        tools_verified: bool,
    ) -> Observation {
        let evidence = std::sync::Arc::new(RuntimeEvidence {
            runner,
            project: project.to_owned(),
            generation: generation.to_owned(),
            version,
            tools_verified,
        });
        let mut observations = self.observations.lock().unwrap();
        observations.retain(|entry| entry.strong_count() != 0);
        observations.push(std::sync::Arc::downgrade(&evidence));
        evidence
    }

    fn overlay(&self, runner: &str, project: &str, generation: &str, report: &mut Report) -> bool {
        let observations = self.observations.lock().unwrap();
        let mut live = observations
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .filter(|e| e.runner == runner && e.project == project);
        let Some(first) = live.next() else {
            return false;
        };
        let mut pending = first.generation != generation;
        let mut verified = first.tools_verified;
        let mut version = first.version.clone();
        for other in live {
            pending |= other.generation != generation;
            verified &= other.tools_verified;
            if version != other.version {
                version = None;
            }
        }
        report.loaded_version = version;
        if pending {
            report.verified = false;
            report.effective = "pending_adoption".into();
        } else if !verified {
            report.verified = false;
            report.effective = "degraded".into();
            report.diagnostic.get_or_insert_with(|| "A running session could not verify Context Mode tools. Refresh and check the next launch.".into());
        } else if report.effective == "unverified" {
            report.effective = "tools_observed".into();
            // Tool discovery alone cannot establish hook approval. Only the
            // native inventory for this generation can establish both.
            report.verified = report.status.state == State::Installed
                && report.hooks == "trusted"
                && report.mcp == "local_tools_verified";
        }
        pending
    }
}

fn snapshot(
    app: &App,
    runner: &str,
    selection: &Selection,
    policy: &preferences::Policy,
    mut report: Report,
    pending: bool,
) -> Snapshot {
    let runtime_pending = app.context_mode.overlay(
        runner,
        &selection.project,
        &selection.runtime(runner),
        &mut report,
    );
    Snapshot::new(
        report,
        policy.desired,
        selection.owned(runner, policy),
        pending || runtime_pending,
    )
}

async fn observe(
    app: &App,
    runner: &str,
    operation: Option<Operation>,
    owned: bool,
    publication: Option<uuid::Uuid>,
) -> Result<Report, String> {
    match runner {
        "codex" => manage(app, operation, owned).await,
        "claude" => claude::manage(app, operation, owned).await,
        "opencode" => opencode::manage(app, operation, owned, publication).await,
        "agy" => agy::manage(app, operation, owned, publication).await,
        _ => Err("Unsupported Context Mode runner".into()),
    }
}

async fn passive(app: &App, runner: &str, owned: bool) -> Report {
    match tokio::time::timeout(
        Duration::from_secs(5),
        observe(app, runner, None, owned, None),
    )
    .await
    {
        Ok(Ok(report)) => report,
        Ok(Err(error)) => failed_report(error),
        Err(_) => failed_report("Local Context Mode inspection timed out.".into()),
    }
}

pub(super) async fn inspect(app: &App, runner: &str) -> Result<Snapshot, String> {
    let selection = Selection::read(app, runner)?;
    let before = selection.generation(runner);
    let policy = preferences::read(&selection.state, runner)?;
    let (cached, pending) = {
        let entries = app.context_mode.entries.lock().unwrap();
        let entry = entries.get(runner);
        let cached = entry
            .and_then(|entry| entry.report.as_ref())
            .filter(|(generation, _)| generation == &before)
            .map(|(_, report)| report.observation());
        let pending = entry.is_none_or(|entry| entry.needs_refresh(&before));
        (cached, pending)
    };
    let report = match cached {
        Some(report) => report,
        None => passive(app, runner, selection.owned(runner, &policy)).await,
    };
    if before != Selection::read(app, runner)?.generation(runner) {
        return Ok(Snapshot::new(
            failed_report(
                "Context Mode changed during inspection. Refresh to check it again.".into(),
            ),
            preferences::read(&selection.state, runner)?.desired,
            false,
            true,
        ));
    }
    Ok(snapshot(app, runner, &selection, &policy, report, pending))
}

// Keep admission locks through the nonblocking exclusive reservation. New work
// takes a shared auth-scope lock before changing the queue or starting workers.
fn reservation(app: &App) -> Result<Option<Result<OwnedLock, String>>, String> {
    let active = app.active.lock().unwrap();
    if !active.is_empty()
        || app
            .shutdown_requested
            .load(std::sync::atomic::Ordering::SeqCst)
        || !app.persistence_available()
    {
        return Ok(None);
    }
    let store = app.store.lock().unwrap();
    if store.affected_work()?
        || store.ordinary_preparing()?
        || store.lifecycle_unsettled()?
        || store.runner_busy()?
        || app.auth_scope.lock().unwrap().is_some()
    {
        return Ok(None);
    }
    Ok(Some(app.scope_lock(true)))
}

#[cfg(test)]
fn reserve(app: &App) -> Result<Option<OwnedLock>, String> {
    Ok(reservation(app)?.and_then(Result::ok))
}

async fn reserve_change(app: &App) -> Result<Option<OwnedLock>, String> {
    match reservation(app)? {
        None => Ok(None),
        Some(Ok(guard)) => Ok(Some(guard)),
        Some(Err(_)) => {
            // Release only parked threads. Recheck admission after awaiting
            // settlement because another turn may have started in the gap.
            app.retire_context_idle(None).await?;
            Ok(reservation(app)?.and_then(Result::ok))
        }
    }
}

fn publish(
    app: &App,
    runner: &str,
    before: &str,
    after: String,
    report: &Report,
    reconciled: bool,
) {
    let mut entries = app.context_mode.entries.lock().unwrap();
    let entry = entries.entry(runner.into()).or_default();
    let completed = reconciled && before == after;
    entry.publish(before, after.clone(), report.observation());
    if completed {
        entry.reconciled = Some(after);
    }
}

enum ChangeError {
    Busy(String),
    Failed(String),
}

impl From<String> for ChangeError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

pub(super) async fn change(
    app: &App,
    runner: &str,
    operation: Operation,
) -> Result<Snapshot, String> {
    match apply(app, runner, operation).await {
        Ok(snapshot) => Ok(snapshot),
        Err(ChangeError::Busy(_)) if operation == Operation::Refresh => {
            {
                let mut entries = app.context_mode.entries.lock().unwrap();
                let entry = entries.entry(runner.into()).or_default();
                entry.reconciled = None;
                entry.project = Some(app.project.clone());
            }
            app.context_mode.wake.notify_one();
            let mut snapshot = inspect(app, runner).await?;
            snapshot.pending = true;
            Ok(snapshot)
        }
        Err(ChangeError::Busy(error) | ChangeError::Failed(error)) => Err(error),
    }
}

async fn apply(app: &App, runner: &str, operation: Operation) -> Result<Snapshot, ChangeError> {
    let selection = Selection::read(app, runner)?;
    let before = selection.generation(runner);
    let (directory, installation_lock) =
        preferences::lock(&selection.state).map_err(ChangeError::Busy)?;
    let mut policy = preferences::read(&selection.state, runner)?;
    let owned = selection.owned(runner, &policy);

    if matches!(operation, Operation::Enable | Operation::Disable) {
        let desired = if operation == Operation::Enable {
            Desired::Enabled
        } else {
            Desired::Disabled
        };
        if desired != policy.desired {
            policy.desired = desired;
            preferences::write(&directory, runner, &policy)?;
        }
        drop(installation_lock);
        app.context_mode.wake.notify_one();
        return Ok(inspect(app, runner).await?);
    }
    if operation == Operation::Uninstall && !owned {
        return Err(
            "Deck cannot establish ownership of this Context Mode installation."
                .to_owned()
                .into(),
        );
    }
    if policy.desired == Desired::Disabled {
        if operation == Operation::Refresh {
            drop(installation_lock);
            return Ok(inspect(app, runner).await?);
        }
        if operation != Operation::Uninstall {
            return Err(
                "Enable Context Mode in Deck before changing this installation."
                    .to_owned()
                    .into(),
            );
        }
    }

    // Read-only probes must not lock out dispatch or retire unrelated runtimes.
    // Private package cleanup only touches a retired generation.
    let inspection = if operation == Operation::Refresh && runner == "codex" {
        let report = super::Runner::for_app(app)?
            .manage_inner(Some(operation), owned, false)
            .await?;
        (!report.refresh_repairs).then_some(report)
    } else {
        None
    };
    let reservation =
        if operation == Operation::Refresh && (runner != "codex" || inspection.is_some()) {
            None
        } else {
            Some(reserve_change(app).await?.ok_or_else(|| {
                ChangeError::Busy(
                    "Context Mode can be changed after active or unsettled work settles.".into(),
                )
            })?)
        };

    if before != Selection::read(app, runner)?.generation(runner) {
        return Err(ChangeError::Busy(
            "Context Mode changed before the operation could start. Refresh and retry.".into(),
        ));
    }
    let publication = if matches!(runner, "opencode" | "agy")
        && matches!(operation, Operation::Install | Operation::Update)
    {
        let id = policy.reserve_package(&selection.root, selection.package(runner)?)?;
        preferences::write(&directory, runner, &policy)?;
        Some(id)
    } else {
        None
    };
    let report = match inspection {
        Some(report) => report,
        None => observe(app, runner, Some(operation), owned, publication).await?,
    };
    if publication.is_none()
        && matches!(
            operation,
            Operation::Install | Operation::Migrate | Operation::Repair
        )
        && matches!(report.outcome.as_ref(), Some(Outcome::Installed))
    {
        policy.record_install(&selection.root);
        preferences::write(&directory, runner, &policy)?;
    } else if operation == Operation::Uninstall {
        policy.remove_install(&selection.root);
        preferences::write(&directory, runner, &policy)?;
    }
    drop(reservation);
    drop(installation_lock);
    let after = Selection::read(app, runner)?.generation(runner);
    let changed = before != after;
    publish(
        app,
        runner,
        &before,
        after,
        &report,
        operation == Operation::Refresh,
    );
    if changed {
        app.context_mode.wake.notify_one();
        let mut snapshot = inspect(app, runner).await?;
        snapshot.report.outcome = report.outcome;
        return Ok(snapshot);
    }
    Ok(snapshot(app, runner, &selection, &policy, report, false))
}

pub(crate) async fn prepare(app: &App, runner: &str) {
    let Ok(selection) = Selection::read(app, runner) else {
        return;
    };
    let generation = selection.generation(runner);
    let mut entries = app.context_mode.entries.lock().unwrap();
    let entry = entries.entry(runner.into()).or_default();
    if entry.needs_refresh(&generation) && entry.project.as_deref() != Some(&app.project) {
        entry.project = Some(app.project.clone());
        app.context_mode.wake.notify_one();
    }
}

async fn reconcile(app: &App, runner: &str) {
    let Ok(selection) = Selection::read(app, runner) else {
        return;
    };
    let before = selection.generation(runner);
    let observed = {
        let entries = app.context_mode.entries.lock().unwrap();
        if entries
            .get(runner)
            .is_some_and(|entry| !entry.needs_refresh(&before))
        {
            return;
        }
        entries
            .get(runner)
            .and_then(|entry| entry.report.as_ref())
            .filter(|(generation, _)| generation == &before)
            .map(|(_, report)| report.observation())
    };
    let Ok(policy) = preferences::read(&selection.state, runner) else {
        return;
    };
    let report = match observed {
        Some(report) => report,
        None => passive(app, runner, selection.owned(runner, &policy)).await,
    };
    let Ok(current) = Selection::read(app, runner) else {
        return;
    };
    let after = current.generation(runner);
    if before != after {
        return;
    }
    let generation = selection.runtime(runner);
    let retired = match runner {
        "claude" => {
            app.claude_reuse
                .retire_context_generation(&app.project, &generation)
                .await
        }
        "codex" => app.retire_context_idle(Some(&generation)).await,
        "opencode" => {
            app.opencode_reuse
                .retire_context_generation(&app.project, &generation)
                .await
        }
        _ => Ok(()),
    };
    if let Err(error) = retired {
        publish(app, runner, &before, after, &failed_report(error), false);
        return;
    }
    let needs_mutation_or_probe = policy.desired != Desired::Disabled
        && report.actions.contains(&Operation::Refresh)
        && !(runner == "codex"
            && report.actions.contains(&Operation::Repair)
            && !report.refresh_repairs)
        && !matches!(report.status.state, State::NotInstalled | State::Disabled);
    publish(
        app,
        runner,
        &before,
        after,
        &report,
        !needs_mutation_or_probe,
    );
    if !needs_mutation_or_probe {
        return;
    }

    let Ok(_gate) = INSTALL.try_lock() else {
        return;
    };
    if !app.persistence_available() {
        return;
    }
    if let Err(ChangeError::Failed(error)) = apply(app, runner, Operation::Refresh).await {
        // Check failures apply only to this generation. A new local identity
        // makes the next pass eligible without requiring a daemon restart.
        if let Ok(current) = Selection::read(app, runner) {
            let mut report = report;
            report.verified = false;
            report.diagnostic = Some(error);
            publish(
                app,
                runner,
                &before,
                current.generation(runner),
                &report,
                true,
            );
        }
    }
}

pub(crate) fn start(app: &App) {
    if app.context_mode.started.set(()).is_err() {
        return;
    }
    let runtime = app.context_mode.clone();
    let weak = std::sync::Arc::downgrade(&app.inner);
    let project = app.project.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(CHECK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                _ = runtime.wake.notified() => {}
            }
            let Some(inner) = weak.upgrade() else {
                break;
            };
            if inner
                .shutdown_requested
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            for runner in RUNNERS {
                let project = runtime
                    .entries
                    .lock()
                    .unwrap()
                    .get(runner)
                    .and_then(|entry| entry.project.clone())
                    .unwrap_or_else(|| project.clone());
                reconcile(
                    &App {
                        inner: inner.clone(),
                        project,
                    },
                    runner,
                )
                .await;
            }
        }
    });
}

#[cfg(test)]
#[path = "context_mode_lifecycle_tests.rs"]
mod tests;
