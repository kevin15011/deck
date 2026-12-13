use super::{
    Outcome, State, Status,
    lifecycle::{self, Operation, Report},
};
use crate::{
    connected_opencode::source::{
        self,
        context_mode::{self, package},
    },
    server::App,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

const VERSION: &str = "1.19.1";

fn report(
    sources: &context_mode::Sources,
    selected: &Result<Option<package::Selection>, String>,
    local: Option<&package::Package>,
    owned: bool,
    executable: bool,
) -> Report {
    let declared = &sources.declarations;
    let installed = !matches!(selected, Ok(None));
    let declared_external = !declared.plugins.is_empty() || !declared.servers.is_empty();
    let (state, detail, source, plugin, effective) = if selected.is_err() || (installed && !owned) {
        (
            State::Conflict,
            "Deck could not establish ownership of the local OpenCode package.",
            "unknown",
            "conflict",
            "blocked",
        )
    } else if declared.conflict() || (installed && declared_external) {
        (
            State::Conflict,
            "OpenCode has overlapping Context Mode registrations.",
            "native",
            "conflict",
            "blocked",
        )
    } else if declared.disabled {
        (
            State::Disabled,
            "OpenCode configuration disables Context Mode.",
            "native",
            "disabled",
            "disabled",
        )
    } else if !executable {
        (
            State::CheckFailed,
            "The selected OpenCode executable is unavailable.",
            "unknown",
            "unverified",
            "blocked",
        )
    } else if installed && local.is_none() {
        (
            State::Incomplete,
            "Deck's local OpenCode plugin files are missing or incompatible.",
            "deck",
            "incomplete",
            "blocked",
        )
    } else if installed {
        (
            State::Installed,
            "Deck selected a local native OpenCode plugin. Connected runtime evidence is separate.",
            "deck",
            "installed",
            "unverified",
        )
    } else if !declared.plugins.is_empty() {
        let (state, plugin) = if local.is_some() {
            (State::Installed, "installed")
        } else {
            (State::Incomplete, "unverified")
        };
        (
            state,
            "OpenCode declares a native plugin. Verify its selected package and connected tool inventory.",
            "native",
            plugin,
            "unverified",
        )
    } else if !declared.servers.is_empty() {
        (
            State::Standalone,
            "OpenCode declares a standalone MCP server for Context Mode.",
            "native",
            "missing",
            "unverified",
        )
    } else {
        (
            State::NotInstalled,
            "Install a local package for Deck's native OpenCode plugin integration.",
            "none",
            "missing",
            "unverified",
        )
    };
    let mut status = Status::new(state, detail);
    status.version = local.map(|package| package.version.clone());
    let mut result = Report::new(status);
    result.source = source.into();
    result.plugin = plugin.into();
    result.mcp = if declared.disabled {
        "disabled"
    } else if declared.servers.is_empty() {
        "missing"
    } else {
        "declared"
    }
    .into();
    result.hooks = if declared.plugins.is_empty() && !installed {
        "unsupported"
    } else {
        "unverified"
    }
    .into();
    result.effective = effective.into();
    if matches!(state, State::NotInstalled) {
        result.actions.push(Operation::Install);
    }
    if installed && owned && selected.as_ref().is_ok_and(Option::is_some) {
        result.actions.push(Operation::Uninstall);
        if state == State::Installed {
            result.actions.push(Operation::Update);
        }
    }
    result
}

async fn qualified(binary: &Path) -> Result<(), String> {
    let version = crate::native::command_probe(binary, &["--version"]).await?;
    if String::from_utf8_lossy(&version).trim() != VERSION {
        return Err("Deck's connected OpenCode adapter requires the selected OpenCode executable to be version 1.19.1.".into());
    }
    Ok(())
}

async fn local_probe(package: &package::Package) -> Result<(), String> {
    let node = crate::runner_management::path_tool("node")?;
    lifecycle::probe(&node, &package.server, "opencode").await?;
    Ok(())
}

async fn stage_install(root: &Path) -> Result<tempfile::TempDir, String> {
    let stage = package::stage(root)?;
    let scratch = tempfile::tempdir().map_err(|_| "Cannot isolate the OpenCode npm installer")?;
    let binary = crate::runner_management::path_tool("npm")?;
    let mut command = Command::new(binary);
    command
        .args([
            "install",
            "--no-audit",
            "--no-fund",
            "--ignore-scripts",
            "--no-bin-links",
            "--save-exact",
            "context-mode@latest",
        ])
        .current_dir(stage.path())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", scratch.path())
        .env("npm_config_cache", scratch.path().join("cache"))
        .env("npm_config_userconfig", scratch.path().join("user.npmrc"))
        .env(
            "npm_config_globalconfig",
            scratch.path().join("global.npmrc"),
        )
        .env("npm_config_registry", "https://registry.npmjs.org/");
    super::run(command, Duration::from_secs(60)).await?;
    Ok(stage)
}

fn native_package(sources: &context_mode::Sources) -> Option<PathBuf> {
    let [plugin] = sources.declarations.plugins.as_slice() else {
        return None;
    };
    context_mode::selected_package(plugin)
}

pub(super) async fn manage(
    app: &App,
    op: Option<Operation>,
    owned: bool,
    publication: Option<uuid::Uuid>,
) -> Result<Report, String> {
    let root = source::root()?;
    let project = Path::new(&app.project);
    let trusted = app.store.lock().unwrap().trusted_project(&app.project)?;
    let sources = context_mode::sources(project, trusted)?;
    let selected = package::current(&root);
    let binary = source::executable();
    let local = match &selected {
        Ok(Some(selection)) => package::verified(&root, selection).ok(),
        Ok(None) => native_package(&sources).and_then(|path| package::inspect(&path).ok()),
        Err(_) => None,
    };
    let mut prior = report(&sources, &selected, local.as_ref(), owned, binary.is_ok());
    let Some(op) = op else {
        return Ok(prior);
    };
    if op == Operation::Uninstall {
        let selection = selected?
            .filter(|_| owned)
            .ok_or("This OpenCode installation is externally managed")?;
        package::uninstall(&root, &selection)?;
        let mut after = report(&sources, &Ok(None), None, false, binary.is_ok());
        after.outcome = Some(Outcome::Current);
        return Ok(after);
    }
    if matches!(op, Operation::Enable | Operation::Disable) {
        return Ok(prior);
    }
    if let Err(error) = qualified(&binary?).await {
        if matches!(op, Operation::Refresh | Operation::Repair) {
            prior.effective = "blocked".into();
            prior.diagnostic = Some(error);
            prior
                .actions
                .retain(|action| matches!(action, Operation::Refresh | Operation::Uninstall));
            return Ok(prior);
        }
        return Err(error);
    }
    match op {
        Operation::Refresh | Operation::Repair => {
            if let (Ok(Some(selection)), Some(local)) = (&selected, &local) {
                if owned && prior.status.state == State::Installed {
                    match package::unchanged(&root, selection) {
                        Ok(()) => match local_probe(local).await {
                            Ok(()) => prior.mcp = "local_probe_passed".into(),
                            Err(error) => prior.diagnostic = Some(error),
                        },
                        Err(error) => {
                            prior.status = Status::new(
                                State::Conflict,
                                "Deck's OpenCode package no longer matches its installed files.",
                            );
                            prior.effective = "blocked".into();
                            prior.actions.retain(|action| *action == Operation::Refresh);
                            prior.diagnostic = Some(error);
                        }
                    }
                }
            }
            prior.outcome = Some(Outcome::Current);
            Ok(prior)
        }
        Operation::Install | Operation::Update => {
            if (op == Operation::Install && prior.status.state != State::NotInstalled)
                || (op == Operation::Update && !(owned && prior.status.state == State::Installed))
            {
                return Err(prior.status.detail.into());
            }
            let before = selected?;
            if let Some(before) = &before {
                package::unchanged(&root, before)?;
            }
            let stage = stage_install(&root).await?;
            let staged = package::staged_package(&stage)?;
            local_probe(&staged).await?;
            let observed = context_mode::sources(project, trusted)?;
            if observed.declarations.disabled
                || !observed.declarations.plugins.is_empty()
                || !observed.declarations.servers.is_empty()
            {
                return Err(
                    "Native OpenCode Context Mode configuration changed during installation."
                        .into(),
                );
            }
            let changed = package::publish_generation(
                &root,
                stage,
                before.as_ref(),
                publication.ok_or("Missing OpenCode package reservation")?,
            )?;
            let mut after = report(
                &observed,
                &package::current(&root),
                Some(&staged),
                true,
                true,
            );
            after.mcp = "local_probe_passed".into();
            after.outcome = Some(match (before.is_some(), changed) {
                (false, _) => Outcome::Installed,
                (true, true) => Outcome::Updated,
                (true, false) => Outcome::Current,
            });
            Ok(after)
        }
        Operation::Migrate => {
            Err("OpenCode does not have an automatic Context Mode migration.".into())
        }
        Operation::Uninstall | Operation::Enable | Operation::Disable => unreachable!(),
    }
}
