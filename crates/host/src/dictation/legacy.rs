//! Legacy data is independent of provider discovery and executable launch.
use crate::{
    history::migration_input as input,
    managed_tools::{Directory, OwnedLock},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

mod reclaim;
pub(crate) use reclaim::{cleanup, preview};

type Result<T> = std::result::Result<T, &'static str>;
const UNSAFE: &str = "dictation-unsafe-path";
const INVALID: &str = "dictation-settings-invalid";
const ID: &str = "large-v3-turbo-q5_0";
const MODEL: &str = "ggml-large-v3-turbo-q5_0.bin";
const WEIGHTS: DigestSpec = DigestSpec {
    bytes: 574041195,
    sha: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
};

struct DigestSpec {
    bytes: u64,
    sha: &'static str,
}

impl DigestSpec {
    fn matches(&self, file: &File) -> bool {
        let mut digest = Sha256::new();
        file.metadata().is_ok_and(|m| m.len() == self.bytes)
            && std::io::copy(&mut file.take(self.bytes + 1), &mut digest).ok() == Some(self.bytes)
            && format!("{:x}", digest.finalize()) == self.sha
    }
}

fn lease(root: &Directory) -> Result<OwnedLock> {
    root.lock("operation.lock")
        .map(OwnedLock)
        .map_err(|_| "dictation-busy")
}

// Older installations used alternate names. Read them in place, with the
// original precedence. Verification must never promote or prune anything.
fn existing(dir: &File, names: &[&'static str]) -> Result<Option<&'static str>> {
    for &name in names {
        if input::optional_entry(dir, name).map_err(|_| UNSAFE)? {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

enum Settings {
    Missing,
    Unsupported,
    Valid(Value),
}

// Only content errors are optional. Unsafe paths and unstable reads still fail.
fn settings(root: &File) -> Result<Settings> {
    let Some(name) = existing(root, &["settings.json", "settings-compatible.json"])? else {
        return Ok(Settings::Missing);
    };
    let file = input::source_file(root, Path::new(name)).map_err(|_| UNSAFE)?;
    let metadata = file.metadata().map_err(|_| UNSAFE)?;
    if std::os::unix::fs::MetadataExt::nlink(&metadata) != 1 {
        return Err(UNSAFE);
    }
    const LIMIT: usize = 4096;
    if metadata.len() > LIMIT as u64 {
        return Ok(Settings::Unsupported);
    }
    let bytes = input::bounded(file, LIMIT).map_err(|_| UNSAFE)?;
    let Ok(data) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(Settings::Unsupported);
    };
    if !matches!(data["language"].as_str(), Some("auto" | "es" | "en")) {
        return Ok(Settings::Unsupported);
    }
    Ok(Settings::Valid(data))
}

#[cfg(test)]
pub(crate) fn language(root: &Path) -> Option<String> {
    language_in(&Directory::existing_root(root).ok()?)
}

pub(super) fn language_in(root: &Directory) -> Option<String> {
    let Settings::Valid(data) = settings(&root.0).ok()? else {
        return None;
    };
    data["language"].as_str().map(str::to_owned)
}

fn preference_detail(root: &Directory) -> Result<Value> {
    match settings(&root.0)? {
        Settings::Missing => Err(INVALID),
        Settings::Unsupported => Ok(json!({"disposition":"skipped","reason":"destination"})),
        Settings::Valid(data) => Ok(json!({"legacyLanguage":data["language"]})),
    }
}

pub(crate) fn import_deck1(source: &Path, destination: &Path) -> Result<Value> {
    let source = input::private_root(source).map_err(|_| UNSAFE)?;
    let from = match settings(&source)? {
        Settings::Missing => return Ok(Value::Null),
        Settings::Unsupported => return Ok(json!({"disposition":"skipped","reason":"source"})),
        Settings::Valid(data) => data,
    };
    let root = Directory::open_root(destination).map_err(|_| UNSAFE)?;
    let _lease = lease(&root)?;
    if matches!(settings(&root.0)?, Settings::Missing) {
        let path = root.path().map_err(|_| UNSAFE)?;
        let mut stage = tempfile::NamedTempFile::new_in(&path).map_err(|_| UNSAFE)?;
        let data = json!({"selected":null,"language":from["language"]});
        stage
            .write_all(data.to_string().as_bytes())
            .and_then(|_| stage.as_file().sync_all())
            .map_err(|_| UNSAFE)?;
        stage
            .persist_noclobber(path.join("settings.json"))
            .map_err(|_| UNSAFE)?;
        root.0.sync_all().map_err(|_| UNSAFE)?;
    }
    preference_detail(&root)
}

pub(crate) fn verify_migrated(path: &Path, receipt: &Value) -> Result<Value> {
    // A skipped source creates no destination to verify.
    if receipt == &json!({"disposition":"skipped","reason":"source"}) {
        return Ok(receipt.clone());
    }
    let root = Directory::existing_root(path).map_err(|_| UNSAFE)?;
    if receipt.get("legacyLanguage").is_some()
        || receipt == &json!({"disposition":"skipped","reason":"destination"})
    {
        return preference_detail(&root);
    }
    historical_detail(&root, &WEIGHTS)
}

fn historical_detail(root: &Directory, weights: &DigestSpec) -> Result<Value> {
    let prefs = match settings(&root.0)? {
        Settings::Missing => json!({"selected":null,"language":"es"}),
        Settings::Valid(data) if data["selected"].is_null() || data["selected"] == ID => data,
        _ => return Err(INVALID),
    };
    let mut installed = false;
    if existing(&root.0, &["models"])?.is_some() {
        let models = root.existing_dir("models").map_err(|_| UNSAFE)?;
        if let Some(name) = existing(&models.0, &[MODEL, "compatible-model.bin"])? {
            let file = models.file(name, false).map_err(|_| UNSAFE)?;
            if !weights.matches(&file) {
                return Err("dictation-model-invalid");
            }
            installed = true;
        }
    }
    if !prefs["selected"].is_null() && !installed {
        return Err("dictation-model-not-installed");
    }
    Ok(
        json!({"selected":prefs["selected"],"language":prefs["language"],"modelDigest":installed.then_some(weights.sha)}),
    )
}
