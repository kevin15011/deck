use flate2::read::GzDecoder;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Component, Path},
    sync::OnceLock,
};

const ARCHIVE: &[u8] = include_bytes!("../../assets/standalone-skills-v1.tar.gz");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Manifest {
    version: u32,
    license_sha256: String,
    pub skills: BTreeMap<String, Skill>,
    pub retired_design_skills: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Deserialize)]
pub(super) struct Skill {
    pub description: String,
    pub category: String,
    pub files: BTreeMap<String, FileSpec>,
    pub legacy: BTreeMap<String, String>,
}

#[derive(Deserialize)]
pub(super) struct FileSpec {
    pub sha256: String,
    pub mode: u32,
}

pub(super) struct Bundle {
    pub revision: String,
    pub manifest: Manifest,
    pub files: BTreeMap<String, Vec<u8>>,
}

pub(super) fn get() -> Result<&'static Bundle, String> {
    static BUNDLE: OnceLock<Result<Bundle, String>> = OnceLock::new();
    BUNDLE
        .get_or_init(|| read(ARCHIVE))
        .as_ref()
        .map_err(Clone::clone)
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn read(bytes: &[u8]) -> Result<Bundle, String> {
    let mut files = BTreeMap::new();
    let mut archive = tar::Archive::new(GzDecoder::new(bytes));
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let path = path
            .to_str()
            .filter(|p| valid_path(p))
            .ok_or("Invalid bundle path")?;
        if !entry.header().entry_type().is_file() {
            return Err("Invalid bundle entry".into());
        }
        let mode = entry.header().mode().map_err(|e| e.to_string())?;
        let mut contents = Vec::new();
        entry
            .read_to_end(&mut contents)
            .map_err(|e| e.to_string())?;
        if files.insert(path.to_owned(), (contents, mode)).is_some() {
            return Err("Duplicate bundle entry".into());
        }
    }
    let (manifest, _) = files
        .remove("manifest.json")
        .ok_or("Missing bundle manifest")?;
    let manifest: Manifest = serde_json::from_slice(&manifest).map_err(|e| e.to_string())?;
    let (license, _) = files
        .remove("LICENSE.deck1")
        .ok_or("Missing bundle license")?;
    if manifest.version != 1
        || manifest.skills.is_empty()
        || crate::tasks::digest(&license) != manifest.license_sha256
    {
        return Err("Unsupported standalone skill manifest".into());
    }
    let mut validated = BTreeMap::new();
    for (id, skill) in &manifest.skills {
        if !valid_id(id)
            || manifest.retired_design_skills.contains_key(id)
            || !skill.files.contains_key("SKILL.md")
        {
            return Err("Invalid standalone skill entry".into());
        }
        for (path, expected) in &skill.files {
            let key = format!("skills/{id}/{path}");
            let (contents, mode) = files
                .remove(&key)
                .ok_or("Missing standalone skill resource")?;
            if !valid_path(path)
                || mode > 0o777
                || mode != expected.mode
                || crate::tasks::digest(&contents) != expected.sha256
            {
                return Err("Invalid standalone skill resource".into());
            }
            validated.insert(key, contents);
        }
    }
    if !files.is_empty() || !manifest.retired_design_skills.keys().all(|id| valid_id(id)) {
        return Err("Unexpected standalone bundle entry".into());
    }
    Ok(Bundle {
        revision: crate::tasks::digest(bytes),
        manifest,
        files: validated,
    })
}
