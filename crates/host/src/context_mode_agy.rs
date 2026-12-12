use super::{Outcome, State, Status, lifecycle};
use crate::{
    agy::context_mode::{self, Config, Package, Registration, Selection},
    external_tools::{home, run},
    managed_tools::Directory,
};
use lifecycle::{Operation, Report};
use std::{
    ffi::CString,
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

struct Runner<'a> {
    home: &'a Path,
    project: &'a Path,
    root: PathBuf,
    binary_available: bool,
    publication: Option<uuid::Uuid>,
}

impl<'a> Runner<'a> {
    fn new(home: &'a Path, project: &'a Path, binary_available: bool) -> Self {
        Self {
            home,
            project,
            root: context_mode::root(home),
            binary_available,
            publication: None,
        }
    }

    fn registration(&self) -> Result<Registration, String> {
        Config::new(self.home, self.project).registration()
    }

    fn inspect(&self, owned: bool) -> Report {
        let selection = Selection::read(&self.root);
        let config = self.registration();
        let (state, detail) = match (&selection, &config) {
            (Err(_), _) => (
                State::Conflict,
                "Deck could not establish ownership of the Antigravity package.",
            ),
            (_, Err(_)) => (
                State::Conflict,
                "Review the Antigravity MCP configuration before enabling Context Mode.",
            ),
            (Ok(selection), Ok(Registration::External | Registration::Disabled))
                if selection.active.is_some() =>
            {
                (
                    State::Conflict,
                    "An independent Antigravity registration overlaps the Deck package.",
                )
            }
            (_, Ok(Registration::Collision)) => (
                State::Conflict,
                "Antigravity declares multiple Context Mode servers.",
            ),
            (_, Ok(Registration::Disabled)) => (
                State::Disabled,
                "An independent Context Mode registration is disabled in Antigravity.",
            ),
            (_, Ok(Registration::External)) => (
                State::Standalone,
                "Antigravity declares an independent Context Mode server.",
            ),
            (Ok(selection), Ok(Registration::None)) if selection.active.is_some() => {
                if !self.binary_available {
                    (
                        State::Incomplete,
                        "The Antigravity executable is unavailable on the Deck host.",
                    )
                } else {
                    (
                        State::Installed,
                        "Deck has a local Context Mode package for eligible Antigravity Lead sessions.",
                    )
                }
            }
            (Ok(selection), Ok(Registration::None)) if selection.retired.is_some() => (
                State::Incomplete,
                "Deck has a pending Context Mode package cleanup.",
            ),
            _ => (
                State::NotInstalled,
                "Install a private Context Mode package for Antigravity.",
            ),
        };
        let mut report = Report::new(Status::new(state, detail));
        report.hooks = "unsupported".into();
        report.plugin = "unsupported".into();
        report.effective = match state {
            State::Conflict => "blocked",
            State::Disabled => "disabled",
            _ => "unverified",
        }
        .into();
        let selection = match selection {
            Ok(selection) => selection,
            Err(error) => {
                report.diagnostic = Some(error);
                return report;
            }
        };
        match config {
            Err(error) => report.diagnostic = Some(error),
            Ok(Registration::None) => {}
            Ok(_) => {
                report.source = "external".into();
                report.mcp = "declared".into();
            }
        }
        if let Some(package) = selection.active {
            report.status.version = semver::Version::parse(&package.version).ok();
            report.source = "managed_local".into();
            if !matches!(state, State::Installed | State::Incomplete) {
                if owned {
                    report.actions.push(Operation::Uninstall);
                }
                return report;
            }
            if let Err(error) = package.launchable(&self.root) {
                report.status.state = State::Conflict;
                report.status.detail = "The local Antigravity Context Mode package changed.";
                report.effective = "blocked".into();
                report.diagnostic = Some(error);
                return report;
            }
            report.mcp = "configured".into();
            if owned {
                report
                    .actions
                    .extend([Operation::Update, Operation::Uninstall]);
            } else {
                report.diagnostic = Some("The local package passed staging, but Deck's ownership record is missing. Lifecycle changes are unavailable.".into());
            }
            if owned && selection.retired.is_some() {
                report.actions.push(Operation::Repair);
            }
        } else if selection.retired.is_some() {
            report.actions.push(Operation::Repair);
            if owned {
                report.actions.push(Operation::Uninstall);
            }
        } else if state == State::NotInstalled && self.binary_available {
            report.actions.push(Operation::Install);
        }
        report
    }

    async fn stage(&self, npm: &Path, node: &Path, before: &Selection) -> Result<Outcome, String> {
        let directory = Directory::open_root(&self.root)?;
        let root = crate::platform::fs::real_path(&directory.0).map_err(|e| e.to_string())?;
        if root != self.root {
            return Err("Antigravity package directory changed before staging.".into());
        }
        let isolated = tempfile::tempdir_in(root).map_err(|e| e.to_string())?;
        let prefix = isolated.path().join("prefix");
        fs::create_dir(&prefix).map_err(|e| e.to_string())?;
        let path = std::env::join_paths([
            node.parent().ok_or("Invalid Node path.")?,
            Path::new("/usr/bin"),
            Path::new("/bin"),
        ])
        .map_err(|e| e.to_string())?;
        let mut command = Command::new(npm);
        command
            .env_clear()
            .env("HOME", isolated.path())
            .env("PATH", path)
            .env("npm_config_cache", isolated.path().join("npm-cache"))
            .env("npm_config_userconfig", "/dev/null")
            .env("npm_config_globalconfig", "/dev/null")
            .current_dir(&prefix)
            .args([
                "install",
                "--ignore-scripts",
                "--no-bin-links",
                "--no-audit",
                "--no-fund",
                "--omit=dev",
                "--omit=optional",
                "--no-package-lock",
                "--registry=https://registry.npmjs.org/",
                "--prefix",
            ])
            .arg(&prefix)
            .arg("context-mode@latest");
        run(command, Duration::from_secs(110)).await?;

        let source = prefix.join("node_modules/context-mode");
        if source.canonicalize().map_err(|e| e.to_string())? != source {
            return Err("The staged Context Mode package traverses a symbolic link.".into());
        }
        fs::set_permissions(&source, fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        let id = self.publication.unwrap_or_else(uuid::Uuid::new_v4);
        let mut package = Package::capture(&source, id)?;
        let observed = lifecycle::probe(node, &source.join("server.mjs"), "antigravity").await?;
        if Package::capture(&source, id)? != package {
            return Err("The staged Context Mode package changed during verification.".into());
        }
        package.tools = observed.tools;
        if self.registration()? != Registration::None || Selection::read(&self.root)? != *before {
            return Err("Antigravity Context Mode changed during staging. The selected package was preserved.".into());
        }
        if let Some(active) = &before.active {
            active.verify(&self.root)?;
        }

        package.sync_staged(&source)?;
        let source_parent = File::open(source.parent().ok_or("Missing staged package parent.")?)
            .map_err(|e| e.to_string())?;
        let name = CString::new(id.simple().to_string()).unwrap();
        // Record the candidate as unselected until its files are durable. A
        // restart here can discard it while leaving the previous package live.
        let staged = Selection {
            active: before.active.clone(),
            retired: Some(package.clone()),
        };
        staged.publish(&self.root, before)?;
        crate::platform::fs::rename_noreplace(&source_parent, c"context-mode", &directory.0, &name)
            .map_err(|e| e.to_string())?;
        directory.0.sync_all().map_err(|e| e.to_string())?;
        package.verify(&self.root)?;
        if self.registration()? != Registration::None {
            return Err(
                "Antigravity gained an independent Context Mode registration during staging."
                    .into(),
            );
        }
        let next = Selection {
            active: Some(package),
            retired: before.active.clone(),
        };
        next.publish(&self.root, &staged)?;
        // The new selection is already committed. A failed cleanup stays
        // discoverable as a pending retirement and never rolls back the new one.
        let _ = next.collect_retired(&self.root);
        Ok(if before.active.is_some() {
            Outcome::Updated
        } else {
            Outcome::Installed
        })
    }

    async fn apply(&self, operation: Option<Operation>, owned: bool) -> Result<Report, String> {
        let Some(operation) = operation else {
            return Ok(self.inspect(owned));
        };
        let before = Selection::read(&self.root)?;
        let mut outcome = None;
        let mut probe = false;

        match operation {
            Operation::Refresh | Operation::Repair => {
                if operation == Operation::Repair && !owned && before.active.is_some() {
                    return Err(
                        "Deck could not establish ownership of the Antigravity package.".into(),
                    );
                }
                if (owned || before.active.is_none()) && before.retired.is_some() {
                    before.collect_retired(&self.root)?;
                }
                probe = self
                    .registration()
                    .is_ok_and(|registration| registration == Registration::None);
            }
            Operation::Install | Operation::Update => {
                if !self.binary_available {
                    return Err(
                        "Install Antigravity and make agy available on the Deck host PATH.".into(),
                    );
                }
                if self.registration()? != Registration::None {
                    return Err("Review the independent Antigravity Context Mode configuration before proceeding.".into());
                }
                match operation {
                    Operation::Install if before.active.is_some() || before.retired.is_some() => {
                        return Err(
                            "A Context Mode package or unfinished cleanup already exists.".into(),
                        );
                    }
                    Operation::Update if !owned || before.active.is_none() => {
                        return Err(
                            "Deck could not establish ownership of the Antigravity package.".into(),
                        );
                    }
                    _ => {}
                }
                let before = before.collect_retired(&self.root)?;
                if let Some(active) = &before.active {
                    active.verify(&self.root)?;
                }
                let npm = executable("npm")?;
                let node = executable("node")?;
                outcome = Some(self.stage(&npm, &node, &before).await?);
            }
            Operation::Uninstall => {
                if !owned {
                    return Err(
                        "Deck could not establish ownership of the Antigravity package.".into(),
                    );
                }
                let before = before.collect_retired(&self.root)?;
                if let Some(active) = &before.active {
                    active.verify(&self.root)?;
                    let next = Selection {
                        active: None,
                        retired: Some(active.clone()),
                    };
                    next.publish(&self.root, &before)?;
                    next.collect_retired(&self.root)?;
                }
                outcome = Some(Outcome::Current);
            }
            Operation::Enable | Operation::Disable => {}
            Operation::Migrate => {
                return Err("Context Mode migration only applies to Codex.".into());
            }
        }

        let mut report = self.inspect(owned || matches!(outcome, Some(Outcome::Installed)));
        if probe
            && report.status.state == State::Installed
            && let Some(package) = Selection::read(&self.root)?.active
        {
            let check = async {
                let entry = package.verify(&self.root)?;
                let node = executable("node")?;
                let observed = lifecycle::probe(&node, &entry, "antigravity").await?;
                package.verify(&self.root)?;
                if Selection::read(&self.root)?.active.as_ref() != Some(&package) {
                    return Err(
                        "The Antigravity Context Mode selection changed during verification."
                            .into(),
                    );
                }
                Ok::<_, String>(observed)
            }
            .await;
            match check {
                Ok(observed) => {
                    report.mcp = "transport_verified".into();
                    report.diagnostic = Some(match observed.version {
                        Some(version) => format!("The standalone MCP server reported version {version}. Antigravity's active tools and version are unverified."),
                        None => "The standalone MCP server listed its tools. Antigravity's active tools and version are unverified.".into(),
                    });
                }
                Err(error) => {
                    report.mcp = "failed".into();
                    report.status.state = State::Incomplete;
                    report.status.detail =
                        "The local Context Mode MCP transport did not pass verification.";
                    report.diagnostic = Some(error);
                    report.actions.push(Operation::Repair);
                }
            }
        }
        report.outcome = outcome;
        Ok(report)
    }
}

fn executable(name: &str) -> Result<PathBuf, String> {
    crate::runner_management::path_tool(name)?
        .canonicalize()
        .map_err(|_| format!("Cannot resolve {name} on the Deck host."))
}

pub(super) async fn manage(
    app: &crate::server::App,
    op: Option<Operation>,
    owned: bool,
    publication: Option<uuid::Uuid>,
) -> Result<Report, String> {
    let home = home()?;
    let home = home
        .canonicalize()
        .map_err(|_| "Cannot resolve the Deck host home.")?;
    let project = Path::new(&app.project);
    let mut runner = Runner::new(&home, project, crate::agy::executable().is_ok());
    runner.publication = publication;
    runner.apply(op, owned).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_npm(home: &Path) -> PathBuf {
        let npm = home.join("fixture-npm");
        fs::write(
            &npm,
            r#"#!/bin/sh
set -eu
[ "$1" = install ]
[ "$HOME" != "$(dirname "$0")" ]
[ "$npm_config_userconfig" = /dev/null ]
[ "$npm_config_globalconfig" = /dev/null ]
case "$*" in
    *--ignore-scripts*--registry=https://registry.npmjs.org/*--prefix*context-mode@latest) ;;
    *) exit 2 ;;
esac
root=node_modules/context-mode
mkdir -p "$root"
cat "$(dirname "$0")/manifest" > "$root/package.json"
cat "$(dirname "$0")/transport" > "$root/server.mjs"
if [ -f "$(dirname "$0")/collision" ]; then
    cfg="$(dirname "$0")/.gemini/config"
    mkdir -p "$cfg"
    cp "$(dirname "$0")/collision" "$cfg/mcp_config.json"
fi
"#,
        )
        .unwrap();
        fs::set_permissions(&npm, fs::Permissions::from_mode(0o700)).unwrap();
        npm
    }

    fn fixture(home: &Path, version: &str, functioning: bool) {
        fs::write(
            home.join("manifest"),
            format!(r#"{{"name":"context-mode","version":"{version}"}}"#),
        )
        .unwrap();
        let server = if functioning {
            r#"read -r request
echo '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"context-mode","version":"dev"},"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}}'
read -r ready
read -r list
echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"ctx_execute","inputSchema":{"type":"object"}},{"name":"ctx_search","inputSchema":{"type":"object"}},{"name":"ctx_index","inputSchema":{"type":"object"}}]}}'
"#
        } else {
            "exit 1"
        };
        fs::write(home.join("transport"), server).unwrap();
    }

    #[tokio::test]
    async fn staged_antigravity_package_survives_failed_upgrade_and_uninstalls_without_data_loss() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let project_path = project.path().canonicalize().unwrap();
        let runner = Runner::new(&home, &project_path, true);
        let npm = fake_npm(&home);
        let node = Path::new("/bin/sh");
        let empty = Selection::read(&runner.root).unwrap();
        assert_eq!(runner.inspect(false).status.state, State::NotInstalled);
        assert!(!runner.root.exists());

        fixture(&home, "2.2.1", true);
        let result = runner.stage(&npm, node, &empty).await.unwrap();
        assert!(matches!(result, Outcome::Installed));
        let first = Selection::read(&runner.root).unwrap();
        assert!(first.active.as_ref().unwrap().verify(&runner.root).is_ok());
        let status = runner.inspect(true);
        assert_eq!(status.status.version.unwrap().to_string(), "2.2.1");
        assert_eq!(status.hooks, "unsupported");
        assert!(!status.verified);
        assert!(status.loaded_version.is_none());

        fixture(&home, "2.2.2", false);
        assert!(runner.stage(&npm, node, &first).await.is_err());
        assert_eq!(Selection::read(&runner.root).unwrap(), first);
        fixture(&home, "2.2.2", true);
        let foreign = r#"{"mcpServers":{"context-mode":{"command":"third-party"}}}"#;
        fs::write(home.join("collision"), foreign).unwrap();
        assert!(runner.stage(&npm, node, &first).await.is_err());
        assert_eq!(Selection::read(&runner.root).unwrap(), first);
        assert_eq!(runner.inspect(true).status.state, State::Conflict);
        fs::remove_file(home.join("collision")).unwrap();
        let native = home.join(".gemini/config/mcp_config.json");
        assert_eq!(fs::read_to_string(&native).unwrap(), foreign);
        let unrelated = r#"{"mcpServers":{"other":{"command":"third-party"}}}"#;
        fs::write(&native, unrelated).unwrap();
        assert!(matches!(
            runner.stage(&npm, node, &first).await.unwrap(),
            Outcome::Updated
        ));
        assert!(!first.active.unwrap().path(&runner.root).exists());

        let data = runner.root.parent().unwrap().join("agy-data");
        fs::create_dir(&data).unwrap();
        fs::write(data.join("history"), b"keep").unwrap();
        assert!(
            runner
                .apply(Some(Operation::Uninstall), false)
                .await
                .is_err()
        );
        assert!(runner.apply(Some(Operation::Uninstall), true).await.is_ok());
        assert!(Selection::read(&runner.root).unwrap().active.is_none());
        assert_eq!(fs::read_to_string(data.join("history")).unwrap(), "keep");
        assert_eq!(fs::read_to_string(native).unwrap(), unrelated);
    }

    #[tokio::test]
    async fn antigravity_cleanup_preserves_a_modified_package_and_resumes_owned_retirement() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let project_path = project.path().canonicalize().unwrap();
        let runner = Runner::new(&home, &project_path, true);
        let npm = fake_npm(&home);
        fixture(&home, "2.2.1", true);
        runner
            .stage(&npm, Path::new("/bin/sh"), &Selection::default())
            .await
            .unwrap();
        let selection = Selection::read(&runner.root).unwrap();
        let package = selection.active.as_ref().unwrap().path(&runner.root);
        let custom = package.join("custom");
        fs::write(&custom, b"keep").unwrap();
        assert!(
            runner
                .apply(Some(Operation::Uninstall), true)
                .await
                .is_err()
        );
        assert_eq!(fs::read_to_string(&custom).unwrap(), "keep");
        assert_eq!(Selection::read(&runner.root).unwrap(), selection);

        fs::remove_file(custom).unwrap();
        let retirement = Selection {
            active: None,
            retired: selection.active.clone(),
        };
        retirement.publish(&runner.root, &selection).unwrap();
        runner.apply(Some(Operation::Repair), true).await.unwrap();
        assert_eq!(Selection::read(&runner.root).unwrap(), Selection::default());
        assert!(!package.exists());
    }
}
