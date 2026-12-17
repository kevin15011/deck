//! Bounded project and active-runner skill discovery. Entries carry no authority.
use crate::{session_roles, tasks::digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const REGISTRY: &str = "skill-registry.md";
const HEADER: &str = "# Deck 2 Skill Registry\n\nDiscovery metadata only. Verify candidate paths before use.\n\n```json\n";
const FOOTER: &str = "\n```\n";
const MAX_CANDIDATES: usize = 512;
const MAX_SKILL_BYTES: u64 = 128 * 1024;
const MAX_REGISTRY_BYTES: u64 = 2 * 1024 * 1024;
const RUNNERS: &[&str] = &["codex", "claude", "opencode", "agy"];

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Operation {
    Validate,
    Discover,
    Refresh,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Candidate {
    name: String,
    source: String,
    sha256: String,
}
type Registry = BTreeMap<String, Vec<Candidate>>;

fn roots(project: &Path, runner: &str) -> Result<Vec<(String, PathBuf)>, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("Runner home is unavailable")?;
    roots_for_home(project, runner, &home)
}

pub(crate) fn roots_for_home(
    project: &Path,
    runner: &str,
    home: &Path,
) -> Result<Vec<(String, PathBuf)>, String> {
    let runner_home = match runner {
        "codex" => std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex")),
        "claude" => std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude")),
        "opencode" => crate::connected_opencode::source::root()?,
        "agy" => crate::agy::global_profile_root(home),
        _ => return Err("Choose a supported runner (codex, claude, opencode, agy)".into()),
    };
    if !runner_home.is_absolute() || crate::external_tools::deck1_path(&runner_home) {
        return Err("Runner skill root is invalid".into());
    }
    let project_runner = match runner {
        "claude" => ".claude",
        "opencode" => ".opencode",
        "agy" => ".agent",
        _ => ".codex",
    };
    Ok(vec![
        ("project".into(), project.join(".agents/skills")),
        (
            "project-runner".into(),
            project.join(project_runner).join("skills"),
        ),
        ("shared".into(), home.join(".agents/skills")),
        ("runner".into(), runner_home.join("skills")),
    ])
}

fn discover(roots: &[(String, PathBuf)]) -> Result<Vec<Candidate>, String> {
    let mut candidates = Vec::new();
    let mut visited = 0;
    for (source, root) in roots {
        match root.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(m) if m.is_dir() && root.canonicalize().is_ok_and(|path| path == *root) => {}
            _ => return Err("Skill directory is unavailable or unsafe".into()),
        }
        for entry in fs::read_dir(root).map_err(|_| "Skill directory is unavailable")? {
            visited += 1;
            if visited > MAX_CANDIDATES {
                return Err("Skill discovery entry limit exceeded".into());
            }
            let entry = entry.map_err(|_| "Skill directory entry is unavailable")?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|s| safe_name(s)) else {
                continue;
            };
            if !entry
                .file_type()
                .map_err(|_| "Skill entry is unavailable")?
                .is_dir()
            {
                continue;
            }
            let manifest = entry.path().join("SKILL.md");
            if manifest
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                continue;
            }
            let body = session_roles::read(&manifest, MAX_SKILL_BYTES)?;
            candidates.push(Candidate {
                name: name.into(),
                source: source.clone(),
                sha256: digest(body.as_bytes()),
            });
        }
    }
    candidates.sort_unstable_by(|a, b| (&a.source, &a.name).cmp(&(&b.source, &b.name)));
    Ok(candidates)
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn registry_dir(project: &Path) -> Result<Option<File>, String> {
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(project.join(".atl"));
    match dir {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(dir)
            if dir
                .metadata()
                .is_ok_and(|m| m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0) =>
        {
            Ok(Some(dir))
        }
        _ => Err("Unsafe project registry directory".into()),
    }
}

fn read_registry(dir: &File) -> Result<Option<(String, Registry)>, String> {
    let path = crate::platform::fs::child_path(dir, REGISTRY).map_err(|_| "Unsafe project registry directory")?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&path);
    let file = match file {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(file)
            if file.metadata().is_ok_and(|m| {
                m.is_file()
                    && m.nlink() == 1
                    && m.len() <= MAX_REGISTRY_BYTES
                    && m.uid() == unsafe { libc::geteuid() }
                    && m.mode() & 0o022 == 0
            }) =>
        {
            file
        }
        _ => return Err("Unsafe project skill registry".into()),
    };
    let mut body = String::new();
    file.take(MAX_REGISTRY_BYTES + 1)
        .read_to_string(&mut body)
        .map_err(|_| "Cannot read skill registry")?;
    let registry: Registry = body
        .strip_prefix(HEADER)
        .and_then(|s| s.strip_suffix(FOOTER))
        .and_then(|s| serde_json::from_str(s).ok())
        .ok_or("Existing skill registry is not a Deck 2 registry")?;
    if body.len() as u64 > MAX_REGISTRY_BYTES
        || !registry.iter().all(|(runner, entries)| {
            RUNNERS.contains(&runner.as_str())
                && entries.len() <= MAX_CANDIDATES
                && entries.iter().all(|c| {
                    safe_name(&c.name)
                        && matches!(
                            c.source.as_str(),
                            "project" | "project-runner" | "runner" | "shared"
                        )
                        && c.sha256.len() == 64
                        && c.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                })
        })
    {
        return Err("Invalid skill registry metadata".into());
    }
    Ok(Some((body, registry)))
}

struct RegistryWriter(File);

impl Drop for RegistryWriter {
    fn drop(&mut self) {
        // A child may still hold a duplicate between fork and exec.
        let _ = self.0.unlock();
    }
}

fn lock_project(project: &Path) -> Result<RegistryWriter, String> {
    // Serialize writers using the project directory handle even before .atl exists.
    let guard = File::open(project).map_err(|_| "Project unavailable")?;
    guard
        .try_lock()
        .map_err(|_| "Project skill registry is busy")?;
    Ok(RegistryWriter(guard))
}

fn refresh(
    project: &Path,
    runner: &str,
    sources: &[(String, PathBuf)],
    expected: Vec<Candidate>,
) -> Result<&'static str, String> {
    let meta = project.metadata().map_err(|_| "Project unavailable")?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
        return Err("Unsafe project root".into());
    }
    let snapshot = registry_dir(project)?
        .as_ref()
        .map(read_registry)
        .transpose()?
        .flatten();
    if snapshot.as_ref().and_then(|(_, r)| r.get(runner)) == Some(&expected) {
        return Ok("ready");
    }
    let _writer = lock_project(project)?;
    let current = registry_dir(project)?
        .as_ref()
        .map(read_registry)
        .transpose()?
        .flatten();
    if snapshot.as_ref().map(|(b, _)| b) != current.as_ref().map(|(b, _)| b)
        || discover(sources)? != expected
    {
        return Err("Skill registry inputs changed before refresh".into());
    }
    let dir = match registry_dir(project)? {
        Some(dir) => dir,
        None => {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(project.join(".atl"))
                .map_err(|_| "Cannot create registry directory")?;
            registry_dir(project)?.ok_or("Registry directory unavailable")?
        }
    };
    let mut registry = current.map(|(_, r)| r).unwrap_or_default();
    registry.insert(runner.into(), expected);
    let body = format!(
        "{HEADER}{}{FOOTER}",
        serde_json::to_string_pretty(&registry).map_err(|_| "Cannot encode registry")?
    );
    if body.len() as u64 > MAX_REGISTRY_BYTES {
        return Err("Skill registry size limit exceeded".into());
    }
    let reread = read_registry(&dir)?;
    if snapshot.as_ref().map(|(b, _)| b) != reread.as_ref().map(|(b, _)| b) {
        return Err("Skill registry changed before update".into());
    }
    crate::web_identity::atomic(&dir, REGISTRY, body.as_bytes())
        .map_err(|_| "Cannot publish skill registry")?;
    let published = read_registry(&dir)?;
    if published.as_ref().map(|(bytes, _)| bytes) != Some(&body) {
        return Err("Could not verify published skill registry".into());
    }
    Ok("changed")
}

pub fn run(operation: Operation, project: &Path, runner: &str) -> Result<Value, String> {
    let project = project
        .canonicalize()
        .map_err(|_| "Project root unavailable")?;
    let sources = roots(&project, runner)?;
    let candidates = discover(&sources)?;
    let status = match operation {
        Operation::Discover => {
            return Ok(json!({"runner":runner,"status":"discovered","candidates":candidates}));
        }
        Operation::Validate => match registry_dir(&project)?
            .as_ref()
            .map(read_registry)
            .transpose()?
            .flatten()
        {
            None => "missing",
            Some((_, registry)) if registry.get(runner) == Some(&candidates) => "ready",
            Some(_) => "stale",
        },
        Operation::Refresh => {
            use std::io::IsTerminal;
            if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
                return Err(
                    "Skill registry refresh requires explicit confirmation in a terminal".into(),
                );
            }
            eprint!(
                "Refresh .atl/skill-registry.md for {runner} in {}? [y/N] ",
                project.display()
            );
            std::io::stderr()
                .flush()
                .map_err(|_| "Cannot request registry confirmation")?;
            let mut answer = String::new();
            std::io::BufRead::read_line(&mut std::io::stdin().lock().take(16), &mut answer)
                .map_err(|_| "Cannot read registry confirmation")?;
            if !matches!(answer.trim(), "y" | "yes") {
                return Err("Skill registry refresh declined".into());
            }
            refresh(&project, runner, &sources, candidates)?
        }
    };
    Ok(json!({"runner":runner,"status":status}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_releases_lock_even_with_a_duplicate_descriptor() {
        let project = tempfile::tempdir().unwrap();
        let writer = lock_project(project.path()).unwrap();
        let _duplicate = writer.0.try_clone().unwrap();
        assert_eq!(
            refresh(project.path(), "opencode", &[], vec![]).unwrap_err(),
            "Project skill registry is busy"
        );
        drop(writer);
        assert_eq!(
            refresh(project.path(), "opencode", &[], vec![]).unwrap(),
            "changed"
        );
    }

    #[test]
    fn refresh_is_runner_scoped_and_preserves_unowned_metadata() {
        let project = tempfile::tempdir().unwrap();
        let project = project.path();
        let skills = project.join(".agents/skills");
        fs::create_dir_all(skills.join("bounded-skill")).unwrap();
        fs::write(skills.join("bounded-skill/SKILL.md"), "# Bounded skill").unwrap();
        std::os::unix::fs::symlink(project, skills.join("outside")).unwrap();
        let sources = [("project".into(), skills)];
        let discovered = discover(&sources).unwrap();
        assert_eq!(discovered.len(), 1);
        assert!(registry_dir(project).unwrap().is_none());

        assert_eq!(
            refresh(project, "codex", &sources, discovered).unwrap(),
            "changed"
        );
        assert_eq!(
            refresh(project, "codex", &sources, discover(&sources).unwrap()).unwrap(),
            "ready"
        );
        assert_eq!(
            refresh(project, "opencode", &[], vec![]).unwrap(),
            "changed"
        );
        let dir = registry_dir(project).unwrap().unwrap();
        let (_, metadata) = read_registry(&dir).unwrap().unwrap();
        assert_eq!(metadata["codex"].len(), 1);
        assert!(metadata["opencode"].is_empty());

        let registry = project.join(".atl").join(REGISTRY);
        fs::write(&registry, "# user-owned registry").unwrap();
        assert!(refresh(project, "codex", &sources, discover(&sources).unwrap()).is_err());
        assert_eq!(
            fs::read_to_string(registry).unwrap(),
            "# user-owned registry"
        );
        assert!(!project.join(".gitignore").exists());
    }
}
