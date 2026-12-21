//! Read-only terminal operations. No shell, process startup, or command parsing.
use super::{Scope, project_tools::inspection_authority};
use crate::{git_review, server::App};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Component, Path},
    sync::Arc,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    command: String,
    path: String,
    pattern: Option<String>,
    start_line: Option<usize>,
}

pub(super) async fn run(scope: &Arc<Scope>, app: &App, args: &Value) -> Result<Value, String> {
    let request: Request =
        serde_json::from_value(args.clone()).map_err(|_| "Invalid inspection arguments")?;
    let project = scope
        .member_project
        .clone()
        .ok_or("Inspection requires a trusted project")?;
    app.check_original_context(&scope.session)?;
    inspection_authority(scope, app, &project)?;
    let scope = scope.clone();
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let state = || {
            let store = app.store.lock().map_err(|_| "State lock failed")?;
            crate::external_path::state_directory(&store.conn)
        };
        let private = state()?;
        let result = inspect(&project, request, private.as_deref())?;
        if state()? != private {
            return Err("State location changed".into());
        }
        inspection_authority(&scope, &app, &project)?;
        Ok(result)
    })
    .await
    .map_err(|_| "Project inspection stopped")?
}

fn visible(name: &str) -> bool {
    !name.starts_with('.')
        && !name.chars().any(char::is_control)
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "id_rsa" | "id_ed25519" | "credentials" | "credentials.json"
        )
        && !matches!(
            Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("pem" | "key" | "p12" | "pfx")
        )
}

fn inspect(
    project: &deck2_shared::ProjectBinding,
    request: Request,
    state: Option<&Path>,
) -> Result<Value, String> {
    // Normalize the spelling only. Never canonicalize an untrusted path before
    // the descriptor walk, since that would silently follow a link.
    let requested = Path::new(&request.path);
    let relative = if requested.is_absolute() {
        requested.strip_prefix(&project.root).map_err(|_| "Path outside the assigned project")?
    } else {
        requested
    };
    let path = relative.strip_prefix(".").unwrap_or(relative);
    let list = request.command == "ls";
    let pattern = request.pattern.as_deref();
    if !matches!(request.command.as_str(), "ls" | "cat" | "grep")
        || (request.command == "grep") != pattern.is_some()
        || pattern.is_some_and(|s| s.is_empty() || s.len() > 256)
        || request.start_line == Some(0)
        || list && request.start_line.is_some()
        || request.path.is_empty()
        || request.path.len() > 4096
        || (!list && path.as_os_str().is_empty())
        || !path
                .components()
                .all(|part| matches!(part,Component::Normal(v) if v.to_str().is_some_and(visible)))
    {
        return Err("Use ls, cat or literal grep with a path inside the assigned project.".into());
    }
    let root = git_review::directory(Path::new(&project.root))?;
    let meta = root
        .metadata()
        .map_err(|_| "Project metadata unavailable")?;
    if project.identity.as_ref() != Some(&format!("{}:{}", meta.dev(), meta.ino())) {
        return Err("Project identity changed".into());
    }
    // Walk one pinned descriptor at a time. Also compare inode identities to
    // catch case-insensitive aliases of a custom state directory.
    let private = state
        .map(std::fs::metadata)
        .transpose()
        .map_err(|_| "State location unavailable")?;
    let protected = |meta: &std::fs::Metadata| {
        private
            .as_ref()
            .is_some_and(|p| p.dev() == meta.dev() && p.ino() == meta.ino())
    };
    let base = Path::new(&project.root);
    if protected(&meta) || state.is_some_and(|p| base.starts_with(p)) {
        return Err("Private Deck storage".into());
    }
    let mut file = root;
    let mut parts = path.components().peekable();
    while let Some(Component::Normal(name)) = parts.next() {
        file = git_review::open(&file, Path::new(name), list || parts.peek().is_some())?;
        if protected(&file.metadata().map_err(|_| "Target unavailable")?) {
            return Err("Private Deck storage".into());
        }
    }
    if list {
        let mut entries = Vec::new();
        let mut truncated = false;
        for (i, entry) in git_review::names(&file)?.enumerate() {
            if i >= 1024 || entries.len() >= 200 {
                truncated = true;
                break;
            }
            let entry = entry.map_err(|_| "Cannot list directory")?;
            let kind = entry
                .file_type()
                .map_err(|_| "Cannot inspect directory entry")?;
            if (kind.is_dir() || kind.is_file())
                && let Ok(name) = entry.file_name().into_string()
                && visible(&name)
                && !state.is_some_and(|p| base.join(path).join(&name) == p)
            {
                entries.push(name);
            }
        }
        entries.sort();
        return Ok(json!({"entries":entries,"truncated":truncated}));
    }
    const LIMIT: u64 = 2 * 1024 * 1024;
    let meta = file.metadata().map_err(|_| "Cannot inspect file")?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > LIMIT {
        return Err("Use a regular file up to 2 MiB with no other links".into());
    }
    let mut text = String::new();
    file.take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|_| "Cannot read UTF-8 text")?;
    if text.len() > LIMIT as usize || text.contains('\0') {
        return Err("Invalid or oversized text file".into());
    }
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut next = None;
    for (index, line) in text
        .lines()
        .enumerate()
        .skip(request.start_line.unwrap_or(1) - 1)
    {
        if pattern.is_some_and(|p| !line.contains(p)) {
            continue;
        }
        if line.len() > 16384 {
            return Err("Line exceeds the inspection limit".into());
        }
        bytes += line.len();
        if bytes > 32768 || lines.len() >= 200 {
            next = Some(index + 1);
            break;
        }
        lines.push(json!({"line":index+1,"text":line}));
    }
    Ok(json!({"lines":lines,"nextLine":next}))
}
