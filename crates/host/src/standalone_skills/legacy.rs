use super::{bundle, files};
use crate::migration::fs as safe;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(crate) struct LegacyRoot {
    pub path: PathBuf,
    pub manifests: Vec<(String, PathBuf)>,
}

impl LegacyRoot {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            manifests: Vec::new(),
        }
    }

    pub fn owned_by(mut self, runner: &str, root: &Path) -> Self {
        self.manifests.push((runner.into(), root.to_owned()));
        self
    }
}

#[derive(Default)]
pub(super) struct Receipts {
    by_skill: BTreeMap<String, BTreeMap<PathBuf, String>>,
}
impl Receipts {
    pub fn read(root: &LegacyRoot) -> Self {
        let mut receipts = Self::default();
        for (runner, base) in &root.manifests {
            let data = safe::entry(&base.join("deck/manifest.json"), libc::O_RDONLY)
                .and_then(|file| files::read_stable(file, 8 * 1024 * 1024))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
            let Some(data) = data else { continue };
            if data["schema"] == "deck-runner-contributions-v1"
                && data["runnerId"] == runner.as_str()
                && data["root"].as_str().map(Path::new) == Some(base)
            {
                for receipt in data["contributions"].as_array().into_iter().flatten() {
                    if receipt["selector"]["kind"] != "file" || receipt["encoding"] != "bytes" {
                        continue;
                    }
                    let Some(path) = receipt["path"].as_str() else {
                        continue;
                    };
                    let Some(hash) = receipt["hash"].as_str() else {
                        continue;
                    };
                    let identity =
                        crate::tasks::digest(format!("{path}\0{{\"kind\":\"file\"}}").as_bytes());
                    if receipt["id"] == identity
                        && let Ok(relative) = Path::new(path).strip_prefix(&root.path)
                    {
                        receipts.insert(relative, hash);
                    }
                }
            }
            if runner == "codex"
                && data["version"] == 1
                && data["runnerId"] == "codex"
                && data["root"].as_str().map(Path::new) == Some(base)
                && root.path.ends_with(".agents/skills")
            {
                for (path, hash) in data["files"].as_object().into_iter().flatten() {
                    if let Ok(relative) = Path::new(path).strip_prefix(".agents/skills")
                        && let Some(hash) = hash.as_str()
                    {
                        receipts.insert(relative, hash);
                    }
                }
            }
            if runner == "pi" && data["schema"] == "deck-pi-manifest-v1" {
                for (path, hash) in data["files"].as_object().into_iter().flatten() {
                    let absolute = base.join(path);
                    if let Ok(relative) = absolute.strip_prefix(&root.path)
                        && let Some(hash) = hash.as_str()
                    {
                        receipts.insert(relative, hash);
                    }
                }
            }
        }
        receipts
    }

    fn insert(&mut self, relative: &Path, hash: &str) {
        let mut parts = relative.components();
        let Some(std::path::Component::Normal(id)) = parts.next() else {
            return;
        };
        let Some(id) = id.to_str().filter(|id| bundle::valid_id(id)) else {
            return;
        };
        let path = parts.as_path();
        if path.as_os_str().is_empty()
            || !path
                .components()
                .all(|p| matches!(p, std::path::Component::Normal(_)))
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return;
        }
        self.by_skill
            .entry(id.to_owned())
            .or_default()
            .insert(path.to_owned(), hash.to_owned());
    }

    pub fn state(
        &self,
        id: &str,
        snapshot: &files::Snapshot,
        shipped: &BTreeMap<String, String>,
    ) -> (bool, bool) {
        let expected = shipped
            .iter()
            .map(|(path, hash)| (PathBuf::from(path), hash.clone()))
            .collect();
        if snapshot.matches_legacy(&expected) {
            return (true, true);
        }
        if let Some(expected) = self
            .by_skill
            .get(id)
            .filter(|paths| paths.contains_key(Path::new("SKILL.md")))
        {
            return (snapshot.matches_legacy(expected), true);
        }
        let recognized = snapshot
            .files
            .get(Path::new("SKILL.md"))
            .map(|(hash, _)| hash)
            == shipped.get("SKILL.md");
        (false, recognized)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct DesignRemoval {
    pub path: PathBuf,
    snapshot: files::Snapshot,
}

pub(crate) fn design_candidates(
    roots: &[LegacyRoot],
    protected: &[PathBuf],
) -> Result<Vec<DesignRemoval>, String> {
    let mut candidates = BTreeMap::new();
    for root in roots {
        let Ok(parent) = files::root(&root.path, false) else {
            continue;
        };
        let receipts = Receipts::read(root);
        for (id, shipped) in &bundle::get()?.manifest.retired_design_skills {
            let path = root.path.join(id);
            if protected
                .iter()
                .any(|p| path.starts_with(p) || p.starts_with(&path))
            {
                continue;
            }
            if let Ok(snapshot) = files::Snapshot::read(&parent, id.as_ref())
                && receipts.state(id, &snapshot, shipped).0
            {
                candidates.insert(path.clone(), DesignRemoval { path, snapshot });
            }
        }
    }
    Ok(candidates.into_values().collect())
}

fn design_quarantine(candidate: &DesignRemoval, run: &str) -> String {
    let path = crate::tasks::digest(candidate.path.as_os_str().as_encoded_bytes());
    format!(".deck2-migration-{run}-{}", &path[..16])
}

pub(crate) fn remove_design(
    candidate: &DesignRemoval,
    run: &str,
    attempted: bool,
) -> Result<(), String> {
    let (parent, id) = candidate
        .path
        .parent()
        .zip(candidate.path.file_name())
        .ok_or("Invalid legacy skill path")?;
    let parent = files::root(parent, false).map_err(|e| e.to_string())?;
    let quarantine = design_quarantine(candidate, run);
    if attempted && already_removed(&parent, id, &quarantine) {
        return Ok(());
    }
    files::quarantine_remove(&parent, id, &candidate.snapshot, &quarantine)
        .map_err(|e| e.to_string())
}

pub(super) fn already_removed(parent: &File, id: &std::ffi::OsStr, quarantine: &str) -> bool {
    let missing = |dir: &File, name: &std::ffi::OsStr| {
        crate::platform::fs::probe_entry(dir, name, true)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    missing(parent, id) && missing(parent, quarantine.as_ref())
}
