//! Only delete recognized, private files beneath the confirmed managed root.
use super::*;
use crate::dictation::{admitted, service};
use crate::{
    migration::fs::{Stamp, unlink},
    platform::fs::probe_entry,
    server::App,
    web_identity,
};
use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::{os::unix::fs::MetadataExt, sync::LazyLock};

const ASSETS: [(&str, &str); 3] = [
    ("models", MODEL),
    ("models", "compatible-model.bin"),
    ("engine", "whisper-cli"),
];

const CHANGED: &str = "dictation-legacy-changed";
const BAD_TOKEN: &str = "dictation-legacy-token-invalid";
const UNAVAILABLE: &str = "dictation-unavailable";

// Exact Deck 2 Metal extraction and companion license from the release build.
// Other builds without a known digest are intentionally ineligible.
const METAL: DigestSpec = DigestSpec {
    bytes: 8004536,
    sha: "a254a652ed4d4f52534b738769b5208eecfb585adcaed129c46d8f2e3a994c4d",
};
const LICENSE: DigestSpec = DigestSpec {
    bytes: 1078,
    sha: "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d",
};

#[derive(Serialize)]
struct Candidate {
    dir: &'static str,
    name: &'static str,
    bytes: u64,
    parent: Stamp,
    file: Stamp,
    license: Option<Stamp>,
}

fn stamp(file: &File) -> Result<Stamp> {
    file.metadata().map(|m| Stamp::of(&m)).map_err(|_| UNSAFE)
}

fn identify(dir: &Directory, name: &str, spec: &DigestSpec, mode: u32) -> Option<Stamp> {
    let entry = probe_entry(&dir.0, name.as_ref(), true).ok()?;
    if !entry.is_file() || entry.links != 1 || entry.len != spec.bytes {
        return None;
    }
    let file = dir.file(name, false).ok()?;
    let m = file.metadata().ok()?;
    let before = Stamp::of_entry(&entry);
    if Stamp::of(&m) != before || m.mode() & 0o7777 != mode || !spec.matches(&file) {
        return None;
    }
    let now = probe_entry(&dir.0, name.as_ref(), true).ok()?;
    (before == Stamp::of_entry(&now)).then_some(before)
}

struct Catalog<'a> {
    weights: &'a DigestSpec,
    engine: &'a DigestSpec,
    license: &'a DigestSpec,
}

impl Catalog<'_> {
    fn candidate(
        &self,
        root: &Directory,
        dir: &'static str,
        name: &'static str,
    ) -> Option<Candidate> {
        let entry = probe_entry(&root.0, dir.as_ref(), true).ok()?;
        let parent = root.existing_dir(dir).ok()?;
        if stamp(&parent.0).ok()? != Stamp::of_entry(&entry) {
            return None;
        }
        let (spec, mode, license) = if dir == "engine" {
            let license = identify(&parent, "LICENSE.whisper.cpp", self.license, 0o600)?;
            (self.engine, 0o700, Some(license))
        } else {
            (self.weights, 0o600, None)
        };
        let file = identify(&parent, name, spec, mode)?;
        Some(Candidate {
            dir,
            name,
            bytes: spec.bytes,
            parent: Stamp::of_entry(&entry),
            file,
            license,
        })
    }

    fn inspect(
        &self,
        app: &App,
        path: &Path,
        root: &Directory,
        confirmation: Option<&str>,
    ) -> Result<Value> {
        let identity = stamp(&root.0)?;
        let candidates: Vec<_> = ASSETS
            .into_iter()
            .filter_map(|(dir, name)| self.candidate(root, dir, name))
            .collect();
        // A restart invalidates all previews. Never accept client-supplied paths.
        static SECRET: LazyLock<uuid::Uuid> = LazyLock::new(uuid::Uuid::new_v4);
        let evidence = serde_json::to_vec(&(path, &identity, &candidates)).map_err(|_| UNSAFE)?;
        let token = format!(
            "{:x}",
            Sha256::new()
                .chain_update(evidence)
                .chain_update(SECRET.as_bytes())
                .finalize()
        );
        if let Some(expected) = confirmation {
            if token != expected {
                return Err(CHANGED);
            }
            for item in &candidates {
                let current = Directory::existing_root(path).map_err(|_| CHANGED)?;
                let dir = current.existing_dir(item.dir).map_err(|_| CHANGED)?;
                let unchanged = |name: &str, expected: &Stamp| {
                    probe_entry(&dir.0, name.as_ref(), true)
                        .is_ok_and(|m| Stamp::of_entry(&m) == *expected)
                };
                if stamp(&current.0)? != identity
                    || stamp(&dir.0)?.identity() != item.parent.identity()
                    || item
                        .license
                        .as_ref()
                        .is_some_and(|s| !unchanged("LICENSE.whisper.cpp", s))
                    || !unchanged(item.name, &item.file)
                {
                    return Err(CHANGED);
                }
                admitted(app)?;
                web_identity::admit()?;
                unlink(&dir.0, item.name.as_ref(), false).map_err(|_| CHANGED)?;
            }
            return self.inspect(app, path, root, None);
        }
        let bytes: u64 = candidates.iter().map(|c| c.bytes).sum();
        let items: Vec<_> = candidates
            .iter()
            .map(|c| json!({"name":c.name,"bytes":c.bytes}))
            .collect();
        Ok(json!({"bytes":bytes,"items":items,"token":token}))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Confirmation {
    token: String,
}

fn response(result: Result<Value>) -> Response {
    match result {
        Ok(body) => Json(body).into_response(),
        Err(code) => {
            let status = match code {
                BAD_TOKEN => StatusCode::BAD_REQUEST,
                "dictation-busy" => StatusCode::TOO_MANY_REQUESTS,
                "device-required" => StatusCode::FORBIDDEN,
                "daemon-stopping" | UNAVAILABLE => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::CONFLICT,
            };
            (status, Json(json!({"ok":false,"code":code}))).into_response()
        }
    }
}

async fn execute(app: App, token: Option<String>) -> Result<Value> {
    admitted(&app)?;
    let path = app
        .artifact_root()
        .map_err(|_| UNAVAILABLE)?
        .join("dictation");
    // Service initialization creates scratch storage. Skip it on a fresh install.
    let present = match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Err(UNSAFE),
        Ok(_) => {
            let root = Directory::existing_root(&path).map_err(|_| UNSAFE)?;
            ASSETS.into_iter().any(|(dir, name)| {
                root.existing_dir(dir)
                    .is_ok_and(|d| probe_entry(&d.0, name.as_ref(), true).is_ok())
            })
        }
    };
    if !present {
        if token.is_some() {
            return Err(CHANGED);
        }
        let token = format!("{:x}", Sha256::digest(uuid::Uuid::new_v4().as_bytes()));
        return Ok(json!({"bytes":0,"items":[],"token":token}));
    }
    let service = service(&app).await?;
    let lease = service.lease()?;
    let work = web_identity::inherit_blocking(move || {
        // Dropping the HTTP future must not let shutdown pass an active hash.
        let _lease = lease;
        admitted(&app)?;
        let current = Directory::existing_root(&path).map_err(|_| CHANGED)?;
        if stamp(&current.0)? != stamp(&service.root.0)? {
            return Err(CHANGED);
        }
        Catalog {
            weights: &WEIGHTS,
            engine: &METAL,
            license: &LICENSE,
        }
        .inspect(&app, &path, &service.root, token.as_deref())
    });
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or(Err(UNAVAILABLE))
}

pub(crate) async fn preview(State(app): State<App>) -> Response {
    response(execute(app, None).await)
}

pub(crate) async fn cleanup(
    State(app): State<App>,
    body: std::result::Result<Json<Confirmation>, JsonRejection>,
) -> Response {
    let Ok(Json(Confirmation { token })) = body else {
        return response(Err(BAD_TOKEN));
    };
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return response(Err(BAD_TOKEN));
    }
    response(execute(app, Some(token)).await)
}

#[cfg(test)]
mod tests;
