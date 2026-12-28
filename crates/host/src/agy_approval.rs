use std::path::{Component, Path, PathBuf};

use deck2_shared::{
    Decision, DecisionResponse, DecisionState, NativeApproval, NativeTransport, Phase,
    ProjectBinding, Receipt,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Store, server::App};

pub(crate) const METHOD: &str = "session/request_permission";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolIdentity {
    Session,
    External,
    Native,
    UnrecognizedMcp,
}

pub(super) enum Permission {
    Deny,
    Allow,
    Review(String),
}

pub(super) fn outcome(options: &Value, allow: bool) -> Value {
    let kind = if allow { "allow_once" } else { "reject_once" };
    let options = options.as_array().map(Vec::as_slice).unwrap_or_default();
    // Select an option only when its ID is unique in this request; a shared
    // ID could make a denial read as approval, so answer with `cancelled`.
    match options
        .iter()
        .find(|option| option["kind"] == kind)
        .and_then(|option| {
            option["optionId"]
                .as_str()
                .filter(|id| crate::agy::valid_id(id, 128))
        })
        .filter(|id| {
            options
                .iter()
                .filter(|option| option["optionId"] == *id)
                .count()
                == 1
        }) {
        Some(id) => json!({"outcome":{"outcome":"selected","optionId":id}}),
        None => json!({"outcome":{"outcome":"cancelled"}}),
    }
}

// Agy reports native write_file with Path in rawInput and repeats it in
// locations and diff content. Require all supplied path evidence to agree so
// a benign location cannot mask a different target.
fn workspace_write(tool: &Value, project: &ProjectBinding) -> bool {
    let name = tool["name"].as_str().unwrap_or_default();
    let write = match name {
        "write_file" => "Write",
        "write_to_file" | "edit_file" => {
            let Some(create) = external_edit(name, &tool["rawInput"]) else { return false };
            if create { "Write" } else { "Edit" }
        }
        "replace_file_content" | "multi_replace_file_content" | "replace" => "Edit",
        _ => return false,
    };
    let mut paths = PATH_FIELDS.iter().filter_map(|key| tool["rawInput"].get(*key));
    let Some(path) = paths.next().and_then(Value::as_str) else { return false };
    if paths.next().is_some() || path.is_empty() || path.chars().any(char::is_control) {
        return false;
    }
    let root = Path::new(&project.root);
    let target = root.join(path);
    consistent_input(tool, path, |v| v.as_str().is_some_and(|p| root.join(p) == target)).is_some()
        && crate::claude::approval::workspace_write_target(
            &json!({"tool":write,"file_path":path}), project,
        )
}

pub(super) fn member_workspace_permission(
    tool: &Value,
    project: &ProjectBinding,
    can_write: bool,
) -> bool {
    if outside_workspace(tool, project) {
        return false;
    }
    let kind = tool["kind"].as_str().unwrap_or_default();
    if kind == "edit" {
        return can_write && workspace_write(tool, project);
    }
    let root = Path::new(&project.root);
    let grep_search = tool["kind"] == "search" && tool["name"] == "grep_search";
    valid_read(tool, |path: &str, read_file| {
        displayable_path(path, Some(root)).is_some()
            && root.join(path).canonicalize().is_ok_and(|target| {
                target.starts_with(root)
                    && if read_file {
                        target.is_file()
                    } else if grep_search {
                        target.is_file() || target.is_dir()
                    } else {
                        target.is_dir()
                    }
            })
    })
}

const PATH_FIELDS: &[&str] = &[
    "Path",
    "path",
    "AbsolutePath",
    "DirectoryPath",
    "SearchPath",
    "TargetFile",
    "file_path",
];

// Some ACP peers serialize an absent rawInput as null. A malformed
// non-null value must still fail schema validation, even with valid args.
fn native_input(tool: &Value) -> Option<&Value> {
    tool.get("rawInput")
        .filter(|value| !value.is_null())
        .or_else(|| tool.get("args").filter(|value| !value.is_null()))
}

fn valid_read(tool: &Value, check: impl Fn(&str, bool) -> bool) -> bool {
    let kind = tool["kind"].as_str().unwrap_or_default();
    let name = tool["name"].as_str();
    let read_file = kind == "read" && matches!(name, Some("view_file" | "read_file"));
    let list = kind == "read" && matches!(name, Some("list_directory" | "list_dir"));
    let search = kind == "search"
        && matches!(
            name,
            Some("grep_search" | "find_by_name" | "glob" | "search_files")
        );
    if !read_file && !list && !search {
        return false;
    }
    let raw = native_input(tool);
    let Some(fields) = raw.and_then(|raw| review_fields(kind, raw)) else {
        return false;
    };
    if tool.get("args").filter(|v| !v.is_null()).is_some_and(|args| {
        review_fields(kind, args).is_none_or(|args| {
            args.iter()
                .any(|(key, value)| fields.get(key) != Some(value))
        })
    }) {
        return false;
    }
    let inside = |path: &str| check(path, read_file);
    let paths = fields
        .iter()
        .filter(|(key, _)| PATH_FIELDS.contains(&key.as_str()));
    (!read_file || paths.clone().next().is_some())
        && paths
            .into_iter()
            .all(|(_, path)| path.as_str().is_some_and(inside))
        && tool["locations"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|item| item["path"].as_str().is_some_and(inside))
        && fields
            .iter()
            .filter(|(key, _)| {
                matches!(key.as_str(), "Includes" | "Excludes")
                    || name == Some("find_by_name") && key.as_str() == "Pattern"
            })
            .flat_map(|(_, value)| {
                value
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(value))
            })
            .all(|pattern| {
                pattern.as_str().is_some_and(|value| {
                    !value.contains(['/', '\\', ':', '{', '}']) && value != ".."
                })
            })
}

// The native schema uses Path for read_file/write_file/edit_file and
// TargetFile for replacement chunks. Only a single path may be affected.
fn external_edit(name: &str, input: &Value) -> Option<bool> {
    let fields = input.as_object()?;
    let chunks = |v: &Value, from: &str, to: &str| {
        v.as_array().is_some_and(|items| {
            !items.is_empty()
                && items.iter().all(|item| {
                    item[from].as_str().is_some_and(|s| !s.is_empty())
                        && item[to].is_string()
                        && item.as_object().is_some_and(|fields| {
                            fields.iter().all(|(k, v)| {
                                k == from
                                    || k == to
                                    || k == "AllowMultiple" && v.is_boolean()
                                    || matches!(k.as_str(), "StartLine" | "EndLine") && v.is_u64()
                            })
                        })
                })
        })
    };
    let create = matches!(name, "write_file" | "write_to_file");
    let valid = match name {
        // ACP may expose just Path on the permission frame. A supplied
        // payload must still match the full native write schema.
        "write_file" => {
            input["Path"].is_string() && (fields.len() == 1 || input["Content"].is_string())
        }
        "write_to_file" => input["TargetFile"].is_string() && input["CodeContent"].is_string(),
        "edit_file" => {
            input["Path"].is_string()
                && if let Some(edits) = input.get("Edits") {
                    input.get("Target").is_none()
                        && input.get("Replacement").is_none()
                        && chunks(edits, "Target", "Replacement")
                } else {
                    input["Target"].as_str().is_some_and(|s| !s.is_empty())
                        && input["Replacement"].is_string()
                }
        }
        "multi_replace_file_content" => {
            input["TargetFile"].is_string()
                && chunks(
                    &input["ReplacementChunks"],
                    "TargetContent",
                    "ReplacementContent",
                )
        }
        "replace_file_content" | "replace" => {
            input["TargetFile"].is_string()
                && input["TargetContent"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
                && input["ReplacementContent"].is_string()
        }
        _ => false,
    };
    (valid
        && !(input["Append"] == true && input["Overwrite"] == true)
        && fields.iter().all(|(k, v)| match k.as_str() {
            "Path" | "Content" => name == "write_file" || name == "edit_file" && k == "Path",
            "TargetFile" => !matches!(name, "write_file" | "edit_file"),
            "CodeContent" => name == "write_to_file",
            "Append" | "Overwrite" => create && v.is_boolean(),
            "Edits" | "Target" | "Replacement" => name == "edit_file",
            "ReplacementChunks" => name == "multi_replace_file_content",
            "TargetContent" | "ReplacementContent" => {
                matches!(name, "replace_file_content" | "replace")
            }
            "AllowMultiple" => !create && v.is_boolean(),
            "Instruction" | "Description" => v.is_string(),
            "StartLine" | "EndLine" => !create && v.is_u64(),
            _ => false,
        }))
    .then_some(create)
}

pub(super) fn external_target(
    tool: &Value,
    project: &ProjectBinding,
    can_write: bool,
    bearer: &str,
) -> Option<crate::external_path::Target> {
    let raw = native_input(tool)?
        .as_object()?;
    let mut paths = PATH_FIELDS.iter().filter_map(|key| raw.get(*key));
    let path = paths.next()?.as_str()?;
    if paths.next().is_some() || path.contains(bearer) {
        return None;
    }
    let target = classify_external(tool, project, can_write, path)?;
    let same = |v: &Value| {
        v.as_str()
            .is_some_and(|p| !p.contains(bearer) && target.matches_path(project, p))
    };
    consistent_input(tool, path, same)?;
    Some(target)
}

fn consistent_input(tool: &Value, path: &str, same: impl Fn(&Value) -> bool) -> Option<()> {
    let raw = native_input(tool)?
        .as_object()?;
    if PATH_FIELDS
        .iter()
        .any(|key| tool.get(*key).is_some_and(|v| !same(v)))
        || tool.get("locations").filter(|v| !v.is_null()).is_some_and(|v| {
            v.as_array()
                .is_none_or(|a| a.iter().any(|v| !same(&v["path"])))
        })
        || tool.get("content").filter(|v| !v.is_null()).is_some_and(|v| {
            v.as_array().is_none_or(|a| {
                a.iter()
                    .any(|v| (v["type"] == "diff" || v.get("path").is_some()) && !same(&v["path"]))
            })
        })
    {
        return None;
    }
    let mut normalized = tool.clone();
    if let Some(args) = normalized.get_mut("args").filter(|v| !v.is_null()) {
        for (key, value) in args.as_object_mut()? {
            if PATH_FIELDS.contains(&key.as_str()) {
                if !same(value) || !raw.contains_key(key) {
                    return None;
                }
                *value = json!(path);
            } else if raw.get(key) != Some(value) {
                return None;
            }
        }
    }
    if tool["kind"] != "edit" && !valid_read(&normalized, |p, _| same(&json!(p))) {
        return None;
    }
    Some(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Denial {
    RequestId,
    ToolId,
    Session,
    Authority,
    Schema,
    Missing,
    Unsafe,
    Policy,
    ShellRole,
    ShellTool,
    ShellMissing,
    ShellScope,
    ShellInput,
    ShellSize,
    ShellDirectory,
    ShellSensitive,
    ShellConflict,
    EditRole,
    EditTarget,
    SearchInput,
    UnknownMcp,
    AllowOnce,
    Review,
}

impl Denial {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::RequestId => "invalid, repeated or excess request ID",
            Self::ToolId => "invalid, repeated or excess tool ID",
            Self::Session => "session mismatch",
            Self::Authority => "trust or live authority unavailable",
            Self::Schema => "invalid schema or conflicting paths",
            Self::Missing => "missing target",
            Self::Unsafe => "protected or unsafe target",
            Self::Policy => "role or tool policy",
            Self::ShellRole => "shell requires project trust",
            Self::ShellTool => "unrecognized native shell tool",
            Self::ShellMissing => "native shell command missing",
            Self::ShellScope => "shell request changes sandbox or process lifetime",
            Self::ShellInput => "invalid or unsupported shell argument",
            Self::ShellSize => "command and directory exceed review size",
            Self::ShellDirectory => "working directory outside the assigned project or unavailable",
            Self::ShellSensitive => "command contains sensitive or opaque arguments",
            Self::ShellConflict => "conflicting shell argument copies",
            Self::EditRole => "file edit requested by read-only role",
            Self::EditTarget => "file edit has an invalid target or unsupported arguments",
            Self::SearchInput => "invalid file listing or search arguments",
            Self::UnknownMcp => "unrecognized MCP identity",
            Self::AllowOnce => "missing or ambiguous allow_once",
            Self::Review => "shell review declined or unavailable",
        }
    }
}

// Accept different spellings only when every copy names the same file
// from the authenticated cwd. Never infer a base directory from the task.
pub(super) fn member_file_read(
    tool: &Value,
    project: &ProjectBinding,
    bearer: &str,
) -> Result<Option<crate::external_path::Target>, Denial> {
    let raw = native_input(tool)
        .ok_or(Denial::Schema)?;
    let fields = review_fields("read", raw).ok_or(Denial::Schema)?;
    let mut paths = PATH_FIELDS.iter().filter_map(|key| fields.get(*key));
    let path = paths.next().and_then(Value::as_str).ok_or(Denial::Schema)?;
    if tool["kind"] != "read"
        || paths.next().is_some()
        || path.is_empty()
        || fields.contains_key("ByteOffset") && tool["name"] != "read_file"
    {
        return Err(Denial::Schema);
    }
    if path.contains(bearer) {
        return Err(Denial::Unsafe);
    }
    // ACP can serialize absent optional fields as null. Normalize only
    // member file reads, leaving the shared edit validator unchanged.
    let mut tool = std::borrow::Cow::Borrowed(tool);
    for key in ["args", "locations", "content"] {
        if tool.get(key).is_some_and(Value::is_null) {
            tool.to_mut()
                .as_object_mut()
                .ok_or(Denial::Schema)?
                .remove(key);
        }
    }
    let tool = tool.as_ref();
    if outside_workspace(tool, project) {
        return external_target(tool, project, false, bearer)
            .map(Some)
            .ok_or(Denial::Unsafe);
    }
    let root = Path::new(&project.root);
    let target = root.join(path);
    consistent_input(tool, path, |v| {
        v.as_str().is_some_and(|p| {
            !p.contains(bearer)
                && displayable_path(p, Some(root)).is_some()
                && root.join(p) == target
        })
    })
    .ok_or(Denial::Schema)?;
    // A missing file has no verifiable identity. A grant could follow a
    // newly created link before the provider opens it.
    match target.symlink_metadata() {
        Ok(meta) if meta.is_file() && target.canonicalize().is_ok_and(|p| p.starts_with(root)) => {
            Ok(None)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(Denial::Missing),
        _ => Err(Denial::Unsafe),
    }
}

fn classify_external(
    tool: &Value,
    project: &ProjectBinding,
    can_write: bool,
    path: &str,
) -> Option<crate::external_path::Target> {
    use crate::external_path::{Access, Kind, Target};
    let raw = native_input(tool)?
        .as_object()?;
    if tool["kind"] == "edit" {
        if !can_write || tool["rawInput"].is_null() {
            return None;
        }
        let create = external_edit(tool["name"].as_str()?, &tool["rawInput"])?;
        return Target::write(project, path, create);
    }
    if raw.contains_key("ByteOffset") && tool["name"] != "read_file" {
        return None;
    }
    // Native recursive tools cannot enforce Deck's exclusions (including
    // links and protected children). Only a direct listing is a directory
    // operation. A grep against one verified file cannot expand its scope.
    let kind = match tool["name"].as_str()? {
        "list_dir" | "list_directory"
            if raw.contains_key("DirectoryPath") || raw.contains_key("Path") =>
        {
            Kind::Directory
        }
        "view_file" | "read_file"
            if raw.contains_key("Path") || raw.contains_key("AbsolutePath") =>
        {
            Kind::File
        }
        "grep_search"
            if raw.contains_key("SearchPath")
                && !(raw.contains_key("Query") && raw.contains_key("query"))
                && raw
                    .get("Query")
                    .or_else(|| raw.get("query"))
                    .is_some_and(Value::is_string)
                && !["Includes", "Excludes", "Pattern", "pattern"]
                    .iter()
                    .any(|k| raw.contains_key(*k)) =>
        {
            Kind::File
        }
        _ => return None,
    };
    Target::resolve(project, path, Access::Read, kind)
}

// A failed external classification must never become a generic review or a
// local permission on the strength of a different copy of the path.
fn outside_workspace(tool: &Value, project: &ProjectBinding) -> bool {
    if !matches!(tool["kind"].as_str(), Some("read" | "search" | "edit"))
        && !matches!(
            tool["name"].as_str(),
            Some(
                "read_file"
                    | "view_file"
                    | "write_file"
                    | "edit_file"
                    | "write_to_file"
                    | "list_dir"
                    | "list_directory"
                    | "grep_search"
                    | "find_by_name"
                    | "glob"
                    | "search_files"
                    | "replace"
                    | "replace_file_content"
                    | "multi_replace_file_content"
            )
        )
    {
        return false;
    }
    let root = Path::new(&project.root);
    let protected = |path: &Path| {
        path.strip_prefix(root).map_or(true, |relative| {
            relative.iter().any(|part| {
                matches!(
                    part.to_string_lossy().to_ascii_lowercase().as_str(),
                    ".git" | ".deck" | ".tools" | ".atl" | ".claude"
                )
            })
        })
    };
    let outside = |value: &Value| {
        value.as_str().is_none_or(|p| {
            // lstat follows a final link with a trailing slash or "/.".
            let path: PathBuf = root.join(p).components().collect();
            protected(&path)
                || path.components().any(|c| c == Component::ParentDir)
                || path
                    .ancestors()
                    .take_while(|p| *p != root)
                    .any(|p| match p.symlink_metadata() {
                        Ok(m) => m.is_symlink(),
                        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
                    })
                || crate::external_path::canonical_with_missing(&path)
                    .is_none_or(|resolved| protected(&resolved))
        })
    };
    [tool, &tool["rawInput"], &tool["args"]]
        .iter()
        .any(|input| {
            PATH_FIELDS
                .iter()
                .any(|key| input.get(*key).is_some_and(outside))
        })
        || ["content", "locations"].iter().any(|key| {
            tool[*key]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| v.get("path").is_some_and(outside))
        })
}

fn shell_command(input: &Value) -> Option<&str> {
    input["CommandLine"]
        .as_str()
        .or_else(|| input["command"].as_str())
}

const HIDDEN_PATH: &str = "[path outside project or not displayable]";
const HIDDEN_PATTERNS: &str = "[patterns hidden]";
const REVIEW_INPUT_LIMIT: usize = 3500;

fn review_tool_name(name: &str) -> bool {
    crate::agy::valid_id(name, 128) && !name.starts_with("mcp_") && !name.contains([':', '/'])
}

fn safe_review_text(text: &str, multiline: bool) -> bool {
    valid_text(text, multiline) && !crate::execution_view::sensitive_bash(text)
}

fn valid_text(text: &str, multiline: bool) -> bool {
    !text.is_empty()
        && text.len() <= REVIEW_INPUT_LIMIT
        && !text.chars().any(|ch| {
            ch.is_control() && !(multiline && matches!(ch, '\t' | '\n' | '\r'))
                || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn displayable_path(text: &str, root: Option<&Path>) -> Option<PathBuf> {
    if text.contains(['%', ':', '@', '\\'])
        || text.trim_start().starts_with("//")
        || !safe_review_text(text, false)
    {
        return None;
    }
    let mut normalized = PathBuf::new();
    for part in Path::new(text).components() {
        match part {
            Component::RootDir | Component::Normal(_) => normalized.push(part.as_os_str()),
            Component::CurDir => {}
            // A parent component can resolve differently through a symlink.
            Component::Prefix(_) | Component::ParentDir => return None,
        }
    }
    if normalized.is_absolute()
        && !root.is_some_and(|root| root.is_absolute() && normalized.starts_with(root))
    {
        return None;
    }
    if normalized.as_os_str().is_empty() {
        normalized.push(".");
    }
    Some(normalized)
}

fn hidden_query(text: &str) -> Value {
    json!(format!(
        "[query hidden] ({} characters)",
        text.chars().count()
    ))
}

fn token_shaped(text: &str) -> bool {
    let base64url = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_');
    text.split(|ch| !base64url(ch) && !matches!(ch, '+' | '/'))
        .any(|run| run.len() >= 24)
        || text.split(|ch| !base64url(ch) && ch != '.').any(|run| {
            // A compact JWT typically starts with a base64url-encoded JSON object.
            let mut segments = run.trim_matches('.').split('.');
            matches!(
                (segments.next(), segments.next(), segments.next(), segments.next()),
                (Some(header), Some(payload), Some(signature), None)
                    if (header.starts_with("ey") || header.starts_with("ew"))
                        && header.len() >= 4
                        && !payload.is_empty()
                        && !signature.is_empty()
            )
        })
}

fn review_query(text: &str, bearer: Option<&str>) -> Value {
    if text.chars().count() <= 200
        && text
            .chars()
            .all(|ch| ch.is_alphanumeric() || " _-.*?[]()|^$+{},\\".contains(ch))
        && safe_review_text(text, false)
        && !bearer.is_some_and(|bearer| text.contains(bearer))
        && !token_shaped(text)
    {
        json!(text)
    } else {
        hidden_query(text)
    }
}

fn review_path(text: &str, root: Option<&Path>, bearer: Option<&str>) -> Value {
    if bearer.is_some_and(|bearer| text.contains(bearer)) || text.split('/').any(token_shaped) {
        return json!(HIDDEN_PATH);
    }
    match displayable_path(text, root) {
        Some(path) => json!(path),
        None => json!(HIDDEN_PATH),
    }
}

fn project_read_search(input: &mut Value, root: Option<&Path>, bearer: Option<&str>) {
    let raw = input.take();
    let fields = raw.as_object().expect("review fields validated");
    let project = |hide_details| {
        Value::Object(
            fields
                .iter()
                .map(|(field, value)| {
                    let projected = match (field.as_str(), value) {
                        ("Includes" | "Excludes", Value::Array(items)) => {
                            if hide_details || items.len() > 32 {
                                json!([HIDDEN_PATTERNS])
                            } else {
                                Value::Array(
                                    items
                                        .iter()
                                        .map(|item| {
                                            let text =
                                                item.as_str().expect("review list item validated");
                                            if text.contains(['/', '\\'])
                                                && !text.contains(['*', '?', '[', ']', '{', '}'])
                                            {
                                                review_path(text, root, bearer)
                                            } else {
                                                review_query(text, bearer)
                                            }
                                        })
                                        .collect(),
                                )
                            }
                        }
                        ("Query" | "query" | "Pattern" | "pattern", Value::String(text)) => {
                            if hide_details {
                                hidden_query(text)
                            } else {
                                review_query(text, bearer)
                            }
                        }
                        (_, Value::String(_)) if hide_details => json!(HIDDEN_PATH),
                        (_, Value::String(text)) => review_path(text, root, bearer),
                        _ => value.clone(),
                    };
                    (field.clone(), projected)
                })
                .collect(),
        )
    };
    *input = project(false);
    if input.to_string().len() > REVIEW_INPUT_LIMIT {
        *input = project(true);
    }
}

fn fetch_origin(url: &reqwest::Url) -> Option<String> {
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .then(|| format!("{}/…", url.origin().ascii_serialization()))
}

const SHELL_SCOPE_FLAGS: &[&str] = &["BypassSandbox", "IsDaemon"];

fn review_fields(kind: &str, input: &Value) -> Option<serde_json::Map<String, Value>> {
    parse_fields(kind, input, false, false)
}

fn parse_fields(
    kind: &str,
    input: &Value,
    private_shell: bool,
    allow_scope_flags: bool,
) -> Option<serde_json::Map<String, Value>> {
    let mut fields = serde_json::Map::new();
    let read_search = matches!(kind, "read" | "search");
    for (key, value) in input.as_object()? {
        let field = match (kind, key.as_str()) {
            // Descriptive metadata never supplies command text or approval.
            ("execute", "toolSummary" | "description" | "Description" | "Explanation" | "explanation")
                if value.is_null() || value.as_str().is_some_and(|v| v.len() <= REVIEW_INPUT_LIMIT) => continue,
            // Scheduling metadata cannot authorize execution or change the reviewed command.
            ("execute", "Blocking" | "SafeToAutoRun")
                if value.is_null() || value.is_boolean() => continue,
            // Antigravity may serialize absent scope changes as null. Member shell
            // keeps explicit booleans until both envelopes are compared.
            ("execute", "BypassSandbox" | "IsDaemon") if value.is_null() => continue,
            ("execute", "BypassSandbox" | "IsDaemon")
                if allow_scope_flags && value.is_boolean() =>
            {
                key.as_str()
            }
            ("execute", "BypassSandbox" | "IsDaemon") if value == false => continue,
            ("execute", "NotificationTimeoutSeconds" | "WaitMsBeforeAsync" | "timeout" | "timeout_ms")
                if value.is_null() || value.is_u64() => continue,
            ("execute", "CommandLine" | "command" | "command_line") => "CommandLine",
            ("execute", "Cwd" | "cwd" | "working_directory") => "Cwd",
            ("fetch", "Url" | "url" | "URL") => "Url",
            (
                "read" | "search",
                "Path" | "path" | "AbsolutePath" | "SearchPath" | "DirectoryPath" | "TargetFile"
                | "file_path",
            )
            | (
                "search",
                "Query" | "query" | "Pattern" | "pattern" | "Includes" | "Excludes"
                | "CaseInsensitive" | "MatchPerLine" | "IsRegex" | "FindingsLimit",
            )
            | ("read", "StartLine" | "EndLine" | "Offset" | "ByteOffset" | "Limit") => key,
            _ => return None,
        };
        let safe_text = |text: &str| read_search || safe_review_text(text, field == "CommandLine");
        let allowed = match field {
            "BypassSandbox" | "IsDaemon" => value.is_boolean(),
            "CommandLine" if private_shell => value.as_str().is_some_and(|text| valid_text(text, true)),
            "Url" => value.as_str().is_some_and(|text| {
                safe_text(text)
                    && (text.starts_with("https://") || text.starts_with("http://"))
                    && !text.contains(['?', '#', '\\', '@'])
            }),
            "Includes" | "Excludes" => value.as_array().is_some_and(|items| {
                items
                    .iter()
                    .all(|item| item.as_str().is_some_and(safe_text))
            }),
            "CaseInsensitive" | "MatchPerLine" | "IsRegex" => value.is_boolean(),
            "StartLine" | "EndLine" | "Offset" | "ByteOffset" | "Limit" | "FindingsLimit" => value.as_u64().is_some(),
            _ => value.as_str().is_some_and(safe_text),
        };
        if !allowed || fields.insert(field.to_owned(), value.clone()).is_some() {
            return None;
        }
    }
    Some(fields)
}

fn shell_fields(
    tool: &Value,
    project: &ProjectBinding,
    private_shell: bool,
    allow_scope_flags: bool,
) -> Result<Value, Denial> {
    if !matches!(tool["name"].as_str(), Some("run_command" | "run_shell_command")) {
        return Err(Denial::ShellTool);
    }
    let mut copies = ["rawInput", "args"]
        .into_iter()
        .filter_map(|key| tool.get(key).filter(|value| !value.is_null()))
        .map(|value| {
            if !allow_scope_flags
                && SHELL_SCOPE_FLAGS.iter().any(|flag| value[*flag] == true)
            {
                return Err(Denial::ShellScope);
            }
            parse_fields("execute", value, private_shell, allow_scope_flags)
                .ok_or(Denial::ShellInput)
        });
    let mut first = copies.next().ok_or(Denial::ShellMissing)??;
    if !first.get("CommandLine").is_some_and(Value::is_string) {
        return Err(Denial::ShellMissing);
    }
    if let Some(other) = copies.next() {
        let other = other?;
        if let Some(other_command) = other.get("CommandLine")
            && first.get("CommandLine") != Some(other_command)
        {
            return Err(Denial::ShellConflict);
        }
        if let Some(cwd) = other.get("Cwd").and_then(Value::as_str) {
            let root = Path::new(&project.root);
            let resolve = |text| {
                displayable_path(text, Some(root))
                    .map(|path| root.join(path))
                    .ok_or(Denial::ShellDirectory)
            };
            if resolve(cwd)?
                != resolve(first.get("Cwd").and_then(Value::as_str).unwrap_or("."))?
            {
                return Err(Denial::ShellConflict);
            }
        }
        for flag in SHELL_SCOPE_FLAGS {
            let Some(value) = other.get(*flag) else {
                continue;
            };
            if let Some(existing) = first.get(*flag) {
                if existing != value {
                    return Err(Denial::ShellConflict);
                }
            } else {
                first.insert((*flag).to_owned(), value.clone());
            }
        }
    }
    for flag in SHELL_SCOPE_FLAGS {
        if first.get(*flag).is_some_and(|value| value == false) {
            first.remove(*flag);
        }
    }
    let input = Value::Object(first);
    if input.to_string().len() > REVIEW_INPUT_LIMIT {
        return Err(Denial::ShellSize);
    }
    Ok(input)
}

fn review_input(tool: &Value, project: &ProjectBinding, bearer: Option<&str>) -> Option<Value> {
    let name = tool["name"]
        .as_str()
        .filter(|name| review_tool_name(name))?;
    let kind = tool["kind"].as_str()?;
    if kind == "execute" {
        let input = shell_fields(tool, project, false, false).ok()?;
        if bearer.is_some_and(|token| input.as_object().unwrap().values()
            .filter_map(Value::as_str).any(|text| text.contains(token))) {
            return None;
        }
        return Some(json!({"tool":name,"input":input,"kind":kind}));
    }
    let raw = tool.get("rawInput").filter(|v| !v.is_null());
    let args = tool.get("args").filter(|v| !v.is_null());
    let input = review_fields(kind, raw.or(args)?)?;
    if !input.values().any(Value::is_string) {
        return None;
    }
    if let Some(args) = args.filter(|_| raw.is_some())
        && review_fields(kind, args)?
            .iter()
            .any(|(key, value)| input.get(key) != Some(value))
    {
        return None;
    }
    let mut input = Value::Object(input);
    if !matches!(kind, "read" | "search") && input.to_string().len() > REVIEW_INPUT_LIMIT {
        return None;
    }
    match kind {
        "fetch" => {
            let url = reqwest::Url::parse(input["Url"].as_str()?).ok()?;
            if !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return None;
            }
            // Any path segment can carry a credential. Keep only the origin
            // for review, after checking the unredacted argument copies agree.
            input["Url"] = json!(fetch_origin(&url)?);
        }
        "read" | "search" => {
            project_read_search(&mut input, Some(Path::new(&project.root)), bearer);
        }
        _ => return None,
    }
    Some(json!({"tool":name,"input":input,"kind":kind}))
}

#[derive(Debug, PartialEq)]
pub(super) enum MemberShell {
    AllowOnce,
    Review(Value),
}

pub(super) fn member_shell(
    tool: &Value,
    project: &ProjectBinding,
    item: &str,
    bearer: &str,
    yolo: bool,
) -> Result<MemberShell, Denial> {
    if tool["kind"] != "execute" {
        return Err(Denial::ShellInput);
    }
    let raw = tool.get("rawInput").filter(|v| !v.is_null());
    let args = tool.get("args").filter(|v| !v.is_null());
    for input in [raw, args].into_iter().flatten() {
        for key in ["CommandLine", "command", "command_line", "cwd", "Cwd", "working_directory"] {
            if input[key].as_str().is_some_and(|text| text.contains(bearer)
                || (!yolo && crate::execution_view::sensitive_bash(text))) {
                return Err(Denial::ShellSensitive);
            }
        }
    }
    let reviewed = shell_fields(tool, project, yolo, true)?;
    let input = &reviewed;
    let root = Path::new(&project.root);
    let cwd = input["Cwd"].as_str().unwrap_or(".");
    let directory = root.join(displayable_path(cwd, Some(root)).ok_or(Denial::ShellDirectory)?);
    if !directory.starts_with(root) || !directory.is_dir()
        || directory.canonicalize().ok().as_ref() != Some(&directory) {
        return Err(Denial::ShellDirectory);
    }
    let command = shell_command(input).ok_or(Denial::ShellInput)?;
    // A one-shot ACP reply contains no command. Display heuristics such as
    // token length must never reject a private search for a long symbol.
    if yolo && crate::permission_bounds::yolo_shell(&input["CommandLine"], root, &directory) {
        return Ok(MemberShell::AllowOnce);
    }
    if crate::execution_view::sensitive_bash(command) {
        return Err(Denial::ShellSensitive);
    }
    // A slash is a base64 character. Exclude only complete verified project
    // path arguments from this heuristic. Review still receives the original.
    let opaque = |word: &str| {
        if !token_shaped(word) { return false; }
        if !word.contains('/') || word.contains("://") { return true; }
        let Some(path) = displayable_path(word, Some(root)) else { return true; };
        let path = directory.join(path);
        let Ok(relative) = path.strip_prefix(root) else { return true; };
        if relative.iter().any(|name| token_shaped(&name.to_string_lossy())) {
            return true;
        }
        !path.canonicalize().is_ok_and(|resolved| resolved.starts_with(root))
    };
    // Recognize standalone quoted paths, without decoding escapes or changing
    // the command that the reviewer sees. Never interpret shell expressions.
    let boundary = |ch: char| {
        ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '(' | ')' | '<' | '>')
    };
    let mut rest = command.trim_start_matches(boundary);
    while !rest.is_empty() && token_shaped(rest) {
        let (word, tail) = if let Some(quote @ ('\'' | '"')) = rest.chars().next() {
            let end = rest[1..].find(quote).ok_or(Denial::ShellInput)? + 1;
            let tail = &rest[end + 1..];
            if tail.is_empty() || tail.starts_with(boundary) {
                (&rest[1..end], tail)
            } else {
                rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len()))
            }
        } else {
            rest.split_at(rest.find(boundary).unwrap_or(rest.len()))
        };
        if opaque(word) {
            return Err(Denial::ShellSensitive);
        }
        rest = tail.trim_start_matches(boundary);
    }
    let mut input = json!({"command":command});
    if directory != root {
        input["cwd"] = json!(directory);
    }
    for flag in SHELL_SCOPE_FLAGS {
        if reviewed[flag] == true {
            input[flag] = json!(true);
        }
    }
    Ok(MemberShell::Review(json!({"tool_name":"Bash","input":input,"tool_use_id":item})))
}

#[cfg(test)]
fn member_shell_args(tool: &Value, project: &ProjectBinding, item: &str, bearer: &str) -> Result<Value, Denial> {
    match member_shell(tool, project, item, bearer, false)? {
        MemberShell::Review(args) => Ok(args),
        MemberShell::AllowOnce => panic!("Ask first must never auto-approve a command"),
    }
}

fn current(store: &Store, receipt: &Receipt, project: &ProjectBinding) -> Result<bool, String> {
    if receipt.phase != Phase::Running
        || receipt.cancel_requested
        || store.execution_project(&receipt.session)? != *project
    {
        return Ok(false);
    }
    let session = store.session_by_id(&receipt.session)?;
    Ok(receipt
        .configuration
        .as_ref()
        .and_then(|s| s.session_contract.as_ref())
        .zip(session.contract.as_ref())
        .is_some_and(|(admitted, current)| {
            admitted.generation == current.generation
                && admitted.revision == current.revision
                && admitted.grants_revoked_at == current.grants_revoked_at
                && admitted.lead_task == current.lead_task
                && admitted.members.get("lead") == current.members.get("lead")
        }))
}

pub(super) fn record(
    app: &App,
    root: &Receipt,
    project: &ProjectBinding,
    (request, item): (&str, &str),
    tool: &Value,
    tool_identity: ToolIdentity,
    bearer: Option<&str>,
) -> Result<Permission, String> {
    let mut store = app.store.lock().map_err(|_| "State lock failed")?;
    let mut receipt = store.get(&root.id)?.ok_or("Antigravity receipt missing")?;
    if !current(&store, &receipt, project)? {
        return Ok(Permission::Deny);
    }
    if tool_identity == ToolIdentity::Session {
        // The bridge authenticates and authorizes the actual MCP call.
        return Ok(Permission::Allow);
    }
    if !store.trusted_project(&project.root)? {
        return Ok(Permission::Deny);
    }
    if tool_identity == ToolIdentity::External {
        return Ok(Permission::Allow);
    }
    // A foreign MCP identity cannot inherit native YOLO authority.
    if tool_identity == ToolIdentity::UnrecognizedMcp {
        return Ok(Permission::Deny);
    }
    if outside_workspace(tool, project) {
        let project = &store.authorized_binding(project)?;
        let allowed = bearer
            .and_then(|token| external_target(tool, project, true, token))
            .is_some_and(|target| target.allowed(&store, project));
        return Ok(if allowed {
            Permission::Allow
        } else {
            Permission::Deny
        });
    }
    if crate::agy::lead_yolo(&receipt) || workspace_write(tool, project) {
        return Ok(Permission::Allow);
    }
    let Some(mut params) = review_input(tool, project, bearer) else {
        return Ok(Permission::Deny);
    };
    if crate::native_approval::at_capacity(&receipt) {
        return Ok(Permission::Deny);
    }
    let thread = receipt.thread.clone().ok_or("Antigravity thread missing")?;
    let turn = receipt.turn.clone().ok_or("Antigravity turn missing")?;
    params["identity"] = json!([thread, turn, item, request]);
    let id = Uuid::new_v4().to_string();
    let decision = Decision {
        id: id.clone(),
        native: Some(NativeApproval {
            transport: Some(NativeTransport::AgyAcp),
            method: METHOD.into(),
            summary: format!(
                "Antigravity requests {}",
                params["tool"].as_str().unwrap_or_default()
            ),
            parameters: params.to_string(),
            file_proposal: None,
            resolution_provenance: None,
            permission: None,
            identity: None,
            always_note: None,
        }),
        task: None,
        session: receipt.session.clone(),
        command: receipt.id.clone(),
        attempt: receipt.attempt.clone(),
        generation: receipt.generation.clone(),
        thread,
        turn,
        item: item.into(),
        request: request.into(),
        revision: 1,
        state: DecisionState::Pending,
        file: None,
        questions: vec![],
        resolution: None,
        dispatch_ms: None,
        delivered_ms: None,
        grant_consumed: false,
        detail: "Review the Antigravity tool request.".into(),
    };
    validate(&decision)?;
    receipt.decisions.push(decision);
    store.save(&mut receipt)?;
    Ok(Permission::Review(id))
}

pub(crate) fn validate(decision: &Decision) -> Result<(), String> {
    let native = decision
        .native
        .as_ref()
        .ok_or("Antigravity approval missing")?;
    if native.method != METHOD
        || native.parameters.len() > 4600
        || native.permission.is_some()
        || native.identity.is_some()
        || native.file_proposal.is_some()
        || native.always_note.is_some()
        || decision.file.is_some()
        || !decision.questions.is_empty()
        || decision.task.is_some()
    {
        return Err("Invalid Antigravity approval".into());
    }
    let params: Value =
        serde_json::from_str(&native.parameters).map_err(|_| "Invalid Antigravity approval")?;
    if params["identity"]
        != json!([
            decision.thread,
            decision.turn,
            decision.item,
            decision.request
        ])
        || !params["tool"]
            .as_str()
            .is_some_and(|name| crate::agy::valid_id(name, 128))
        || !params["input"].is_object()
    {
        return Err("Antigravity approval identity mismatch".into());
    }
    Ok(())
}

pub(crate) fn action_view(
    native: &NativeApproval,
    project: Option<&ProjectBinding>,
) -> Option<(&'static str, Value)> {
    let params: Value = serde_json::from_str(&native.parameters).ok()?;
    let kind = params["kind"].as_str()?;
    let tool = params["tool"]
        .as_str()
        .filter(|name| review_tool_name(name))?;
    // Older envelopes can contain full URLs or extra fields. Project only the
    // fetch origin or the same allowlisted arguments used to record new reviews.
    let input = match kind {
        "fetch" => {
            let url = ["Url", "url", "URL"]
                .iter()
                .find_map(|key| params["input"][*key].as_str())?;
            json!({"Url":fetch_origin(&reqwest::Url::parse(url).ok()?)?})
        }
        "execute" | "read" | "search" => {
            let mut input = Value::Object(review_fields(kind, &params["input"])?);
            if matches!(kind, "read" | "search") {
                // Current and historical Deck bearers have the token shape
                // checked here. The public view needs no live credentials.
                project_read_search(
                    &mut input,
                    project.map(|binding| Path::new(&binding.root)),
                    None,
                );
            }
            input
        }
        _ => return None,
    };
    if kind == "execute" {
        let command = shell_command(&input)?;
        return Some((
            "bash",
            json!({
                "tool":tool,
                "command":crate::execution_view::bash_display(command),
                "input":crate::execution_view::bounded(&input, 0)
            }),
        ));
    }
    Some(("agy_tool_call", json!({"tool":tool,"input":input})))
}

pub(super) fn claim(
    store: &mut Store,
    receipt: &mut Receipt,
    project: &ProjectBinding,
    id: &str,
) -> Result<Option<bool>, String> {
    if !current(store, receipt, project)? || !store.trusted_project(&project.root)? {
        if invalidate(
            receipt,
            id,
            "Antigravity permission authority changed before release.",
        ) {
            store.save(receipt)?;
        }
        return Ok(Some(false));
    }
    let state = receipt
        .decisions
        .iter()
        .find(|d| d.id == id)
        .map(|d| &d.state);
    match state {
        Some(DecisionState::Invalidated) | None => return Ok(Some(false)),
        Some(DecisionState::Responded) => {}
        _ => return Ok(None),
    }
    Ok(store
        .authorize_response(&receipt.id, id, &receipt.generation)?
        .map(|d| {
            d.resolution
                .is_some_and(|r| r.response == DecisionResponse::AllowOnce)
        }))
}

pub(super) fn invalidate(receipt: &mut Receipt, id: &str, reason: &str) -> bool {
    if let Some(decision) = receipt.decisions.iter_mut().find(|d| {
        d.id == id && matches!(d.state, DecisionState::Pending | DecisionState::Responded)
    }) {
        decision.state = DecisionState::Invalidated;
        decision.detail = reason.into();
        return true;
    }
    false
}

pub(super) fn delivered(receipt: &mut Receipt, id: &str, allow: bool) {
    if let Some(decision) = receipt
        .decisions
        .iter_mut()
        .find(|d| d.id == id && d.state == DecisionState::Dispatching)
    {
        decision.state = DecisionState::Delivered;
        decision.delivered_ms = Some(crate::now());
        decision.grant_consumed = allow;
        decision.detail = "Response sent to Antigravity. Tool outcome is unconfirmed.".into();
    }
}

pub(super) fn settle(receipt: &mut Receipt) {
    crate::decisions::invalidate_native_attempt(
        receipt,
        "Antigravity stopped before permission release.",
    );
    for decision in receipt.decisions.iter_mut().filter(|d| d.task.is_none()) {
        if decision.state == DecisionState::Dispatching {
            decision.state = DecisionState::Uncertain;
            decision.detail = "Antigravity stopped before response delivery was confirmed.".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only writable roles with one consistent ordinary path may edit.
    #[test]
    fn member_local_edit_variants_respect_role_and_target() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = ProjectBinding { root: root.display().to_string(), id:"test".into(), identity:None };
        std::fs::write(root.join("source.rs"), "before").unwrap();
        for mut tool in [
            json!({"kind":"edit","name":"edit_file","rawInput":{"Path":"source.rs","Target":"before","Replacement":"after"}}),
            json!({"kind":"edit","name":"write_to_file","rawInput":{"TargetFile":"new.rs","CodeContent":"new"}}),
        ] {
            assert!(member_workspace_permission(&tool,&project,true));
            assert!(!member_workspace_permission(&tool,&project,false));
            tool["locations"]=json!([{"path":"other.rs"}]);
            assert!(!member_workspace_permission(&tool,&project,true));
            tool["locations"]=json!([]);
            tool["rawInput"]["SearchPath"]=json!("other.rs");
            assert!(!member_workspace_permission(&tool,&project,true));
        }
    }

    // Protects foreground commands from rejection due to provider metadata,
    // without treating a scope change or conflicting copy as the same command.
    #[test]
    fn member_shell_preserves_antigravity_foreground_command() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectBinding {
            root: dir.path().canonicalize().unwrap().display().to_string(),
            id: "fixture".into(),
            identity: None,
        };
        let command = "pwd && wc -l frontend/src/quota.tsx";
        let args = json!({"CommandLine":command, "WaitMsBeforeAsync":500,
            "toolSummary":"Only a description, not the command"});
        let mut tool = json!({"name":"run_command","kind":"execute","rawInput":args,"args":args});
        let review = |v: &Value| member_shell_args(v, &project, "item", "private-sentinel");
        assert_eq!(review(&tool).unwrap()["input"], json!({"command":command}));
        tool["args"]["BypassSandbox"] = json!(false);
        tool["args"]["IsDaemon"] = json!(false);
        tool["args"]["NotificationTimeoutSeconds"] = json!(10);
        assert_eq!(review(&tool).unwrap()["input"], json!({"command":command}));
        assert_eq!(review_input(&tool, &project, None).unwrap()["input"], json!({"CommandLine":command}));
        for key in ["IsDaemon", "BypassSandbox"] {
            let mut changed = tool.clone();
            changed["args"][key] = json!(true);
            let mut expected = json!({"command":command});
            expected[key] = json!(true);
            assert_eq!(review(&changed).unwrap()["input"], expected);
            assert!(review_input(&changed, &project, None).is_none());
        }
        tool["args"]["CommandLine"] = json!("pwd");
        assert_eq!(review(&tool), Err(Denial::ShellConflict));
    }

    // Protects exact command and directory agreement across the legacy ACP aliases.
    #[test]
    fn member_shell_distinguishes_execution_metadata_from_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectBinding {
            root: dir.path().canonicalize().unwrap().display().to_string(),
            id: "fixture".into(),
            identity: None,
        };
        let raw = json!({"CommandLine":"npm test","Cwd":format!("{}/", project.root),
            "Blocking":true,"WaitMsBeforeAsync":0,"explanation":"Run the project tests"});
        let review = |raw: &Value, args: &Value| member_shell_args(
            &json!({"kind":"execute","name":"run_command","rawInput":raw,"args":args}),
            &project, "test", "private-sentinel",
        );
        assert_eq!(review(&raw, &raw).unwrap()["input"], json!({"command":"npm test"}));
        let private_cwd = json!({"kind":"execute","name":"run_command",
            "rawInput":{"CommandLine":"pwd","Cwd":"private-sentinel"}});
        assert!(review_input(&private_cwd, &project, Some("private-sentinel")).is_none());
        let args = json!({"command":"npm test","cwd":".","WaitMsBeforeAsync":500});
        assert_eq!(review(&raw, &args).unwrap()["input"], json!({"command":"npm test"}));
        for conflict in [json!({"command":"npm test && echo second"}), json!({"Cwd":"elsewhere"})] {
            assert_eq!(review(&raw, &conflict), Err(Denial::ShellConflict));
        }
        for (key, val) in [("Blocking",json!("true")), ("stdin",json!("data"))] {
            let mut invalid = raw.clone();
            invalid[key] = val;
            assert_eq!(review(&invalid, &invalid), Err(Denial::ShellInput));
        }
    }

    // Protects private YOLO searches from display-only refusals while retaining
    // Ask first, internal bearer, scope, command agreement and Git safeguards.
    #[test]
    fn yolo_shell_keeps_arguments_private_without_skipping_authority_checks() {
        let tmp = tempfile::tempdir().unwrap();
        let project = ProjectBinding {
            root: tmp.path().canonicalize().unwrap().display().to_string(),
            id: "test".into(),
            identity: None,
        };
        let request = |command: &str| json!({"kind":"execute","name":"run_command",
            "rawInput":{"CommandLine":command,"Cwd":"."}});
        let decide = |tool: &Value| member_shell(tool, &project, "item", "private-sentinel", true);
        for command in ["grep automatic_predecessor_issue src", "rg 'authorization' src"] {
            let tool = request(command);
            assert_eq!(decide(&tool), Ok(MemberShell::AllowOnce));
            assert_eq!(member_shell_args(&tool, &project, "item", "private-sentinel"), Err(Denial::ShellSensitive));
        }
        assert_eq!(decide(&request("echo private-sentinel")), Err(Denial::ShellSensitive));
        let mut tool = request("pwd");
        tool["args"] = json!({"command":"echo private-sentinel"});
        assert_eq!(decide(&tool), Err(Denial::ShellSensitive));
        tool["args"] = json!({"command":"whoami"});
        assert_eq!(decide(&tool), Err(Denial::ShellConflict));
        tool["args"] = json!({"BypassSandbox":true});
        assert_eq!(decide(&tool), Ok(MemberShell::AllowOnce));
        assert_eq!(
            member_shell_args(&tool, &project, "item", "private-sentinel")
                .unwrap()["input"],
            json!({"command":"pwd","BypassSandbox":true})
        );
        assert!(review_input(&tool, &project, None).is_none());
        assert!(matches!(decide(&request("git clean -fd")), Ok(MemberShell::Review(_))));
        assert_eq!(decide(&request("git clean -fd && rg authorization src")), Err(Denial::ShellSensitive));
    }

    // Protects ACP member IsDaemon/BypassSandbox normalization, one-shot review
    // visibility, YOLO eligibility, conflict/type rejection and lead isolation.
    #[test]
    fn member_shell_scope_options_follow_session_consent() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        let project = ProjectBinding {
            root: root.display().to_string(),
            id: "test".into(),
            identity: None,
        };
        let command = "printf ok";
        let ask = |tool: &Value| member_shell(tool, &project, "item", "private-sentinel", false);
        let yolo = |tool: &Value| member_shell(tool, &project, "item", "private-sentinel", true);

        // Split flags across envelopes: omitted fields must not conflict with explicit values.
        let both = json!({
            "kind":"execute",
            "name":"run_command",
            "rawInput":{"CommandLine":command,"Cwd":"src","BypassSandbox":true},
            "args":{"command":command,"cwd":"src","IsDaemon":true}
        });
        assert_eq!(yolo(&both), Ok(MemberShell::AllowOnce));
        let reviewed = match ask(&both) {
            Ok(MemberShell::Review(args)) => args,
            other => panic!("expected review with both scope flags, got {other:?}"),
        };
        assert_eq!(
            reviewed["input"],
            json!({"command":command,"cwd":root.join("src"),"BypassSandbox":true,"IsDaemon":true})
        );
        // Lead pathway must stay closed to scope flags.
        assert!(review_input(&both, &project, None).is_none());
        let lead_native = NativeApproval {
            transport: Some(NativeTransport::AgyAcp),
            method: METHOD.into(),
            summary: "lead".into(),
            parameters: json!({
                "kind":"execute",
                "tool":"run_command",
                "input":{"CommandLine":command,"BypassSandbox":true,"IsDaemon":true}
            })
            .to_string(),
            file_proposal: None,
            resolution_provenance: None,
            permission: None,
            identity: None,
            always_note: None,
        };
        assert!(action_view(&lead_native, Some(&project)).is_none());

        // Null behaves as omitted; explicit false in both or one stays unflagged.
        for (raw_val, args_val, expected_true) in [
            (json!(null), json!(true), true),
            (json!(true), json!(null), true),
            (json!(false), json!(null), false),
            (json!(false), json!(false), false),
        ] {
            for flag in ["BypassSandbox", "IsDaemon"] {
                let mut raw = json!({"CommandLine":command});
                raw[flag] = raw_val.clone();
                let mut args = json!({"command":command});
                args[flag] = args_val.clone();
                let tool = json!({
                    "kind":"execute",
                    "name":"run_command",
                    "rawInput":raw,
                    "args":args
                });
                assert_eq!(yolo(&tool), Ok(MemberShell::AllowOnce));
                let mut expected = json!({"command":command});
                if expected_true {
                    expected[flag] = json!(true);
                }
                assert_eq!(
                    member_shell_args(&tool, &project, "item", "private-sentinel").unwrap()["input"],
                    expected
                );
            }
        }

        // Contradictory explicit booleans must be rejected as ShellConflict.
        for (raw_val, args_val) in [(false, true), (true, false)] {
            for flag in ["BypassSandbox", "IsDaemon"] {
                let mut raw = json!({"CommandLine":command});
                raw[flag] = json!(raw_val);
                let mut args = json!({"command":command});
                args[flag] = json!(args_val);
                let tool = json!({
                    "kind":"execute",
                    "name":"run_command",
                    "rawInput":raw,
                    "args":args
                });
                assert_eq!(ask(&tool), Err(Denial::ShellConflict));
                assert_eq!(yolo(&tool), Err(Denial::ShellConflict));
            }
        }

        // Malformed flag types in either envelope must be rejected as ShellInput.
        for invalid in [json!("true"), json!(1), json!({}), json!([])] {
            for flag in ["BypassSandbox", "IsDaemon"] {
                let mut raw = json!({"CommandLine":command});
                raw[flag] = invalid.clone();
                let raw_bad = json!({
                    "kind":"execute",
                    "name":"run_command",
                    "rawInput":raw
                });
                assert_eq!(ask(&raw_bad), Err(Denial::ShellInput));
                assert_eq!(yolo(&raw_bad), Err(Denial::ShellInput));
                let mut args = json!({"command":command});
                args[flag] = invalid.clone();
                let args_bad = json!({
                    "kind":"execute",
                    "name":"run_command",
                    "rawInput":{"CommandLine":command},
                    "args":args
                });
                assert_eq!(ask(&args_bad), Err(Denial::ShellInput));
                assert_eq!(yolo(&args_bad), Err(Denial::ShellInput));
            }
        }

        // Protected Git, bearer tokens and directory escapes keep their safeguards with flags.
        let git_flagged = json!({
            "kind":"execute",
            "name":"run_command",
            "rawInput":{"CommandLine":"git clean -fd","BypassSandbox":true,"IsDaemon":true}
        });
        assert_eq!(
            yolo(&git_flagged),
            Ok(MemberShell::Review(json!({
                "tool_name":"Bash",
                "input":{"command":"git clean -fd","BypassSandbox":true,"IsDaemon":true},
                "tool_use_id":"item"
            })))
        );
        let bearer_flagged = json!({
            "kind":"execute",
            "name":"run_command",
            "rawInput":{"CommandLine":"echo private-sentinel","BypassSandbox":true}
        });
        assert_eq!(yolo(&bearer_flagged), Err(Denial::ShellSensitive));
        let escape_flagged = json!({
            "kind":"execute",
            "name":"run_command",
            "rawInput":{"CommandLine":command,"Cwd":"..","IsDaemon":true}
        });
        assert_eq!(yolo(&escape_flagged), Err(Denial::ShellDirectory));
        let sensitive_ask = json!({
            "kind":"execute",
            "name":"run_command",
            "rawInput":{"CommandLine":"grep automatic_predecessor_issue src","IsDaemon":true}
        });
        assert_eq!(yolo(&sensitive_ask), Ok(MemberShell::AllowOnce));
        assert_eq!(ask(&sensitive_ask), Err(Denial::ShellSensitive));
    }

    // Protects: identical harmless requests under YOLO and Ask first while
    // retaining protected Git review and bearer, conflict and directory checks.
    #[test]
    fn member_shell_compares_yolo_and_ask_first_for_identical_requests() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = ProjectBinding {
            root: root.display().to_string(),
            id: "test".into(),
            identity: None,
        };
        let decide = |tool: &Value, yolo: bool| {
            member_shell(tool, &project, "item", "private-sentinel", yolo)
        };
        let request = |command: &str| {
            json!({
                "kind":"execute",
                "name":"run_command",
                "rawInput":{
                    "CommandLine":command,
                    "Cwd":".",
                    "WaitMsBeforeAsync":0,
                    "toolSummary":"Harmless fixture check",
                    "IsDaemon":false,
                    "BypassSandbox":false
                }
            })
        };

        for harmless in ["pwd && wc -l frontend/src/quota.tsx", "git status", "git worktree list"] {
            let tool = request(harmless);
            assert_eq!(decide(&tool, true), Ok(MemberShell::AllowOnce), "{harmless}");
            assert_eq!(
                decide(&tool, false),
                Ok(MemberShell::Review(json!({
                    "tool_name":"Bash",
                    "input":{"command":harmless},
                    "tool_use_id":"item"
                }))),
                "{harmless}"
            );
        }

        for protected in ["git clean -fd", "git reset --hard"] {
            let tool = request(protected);
            let expected = Ok(MemberShell::Review(json!({
                "tool_name":"Bash",
                "input":{"command":protected},
                "tool_use_id":"item"
            })));
            assert_eq!(decide(&tool, true), expected, "{protected} in yolo");
            assert_eq!(decide(&tool, false), expected, "{protected} in ask");
        }

        for yolo in [true, false] {
            assert_eq!(decide(&request("echo private-sentinel"), yolo), Err(Denial::ShellSensitive));
            let mut conflict = request("pwd");
            conflict["args"] = json!({"command":"whoami"});
            assert_eq!(decide(&conflict, yolo), Err(Denial::ShellConflict));
            let mut escaped = request("pwd");
            escaped["rawInput"]["Cwd"] = json!("..");
            assert_eq!(decide(&escaped, yolo), Err(Denial::ShellDirectory));
        }
    }

    // Shell review must preserve exact paths and reject opaque arguments.
    #[test]
    fn member_shell_reviews_project_paths_without_disclosing_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("nested-long-project-folder");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("source.rs"), "test").unwrap();
        let project = ProjectBinding { root:root.display().to_string(), id:"test".into(), identity:None };
        let args=|command:&str| member_shell_args(&json!({"kind":"execute","name":"run_command",
            "rawInput":{"CommandLine":command,"Cwd":format!("{}/",project.root)}}),&project,"item","private-sentinel");
        let command=format!("cat {}/source.rs",project.root);
        let tool = json!({"kind":"execute","name":"run_shell_command","rawInput":null,
            "args":{"command":"cat source.rs","cwd":".","description":"Read project source","timeout":1000}});
        assert_eq!(member_shell_args(&tool, &project, "item", "private-sentinel").unwrap()["input"]["command"], "cat source.rs");
        let tool = json!({"kind":"execute","name":"run_command","rawInput":{
            "CommandLine":"cat source.rs","Cwd":project.root,"SafeToAutoRun":false,
            "WaitMsBeforeAsync":null,"Explanation":"Read project source"}});
        assert_eq!(member_shell_args(&tool, &project, "item", "private-sentinel").unwrap()["input"]["command"], "cat source.rs");
        std::fs::create_dir(root.join("src")).unwrap();
        let mut nested = tool.clone();
        nested["rawInput"]["Cwd"] = json!("src");
        let reviewed = member_shell_args(&nested, &project, "item", "private-sentinel").unwrap();
        assert_eq!(reviewed["input"]["cwd"], json!(root.join("src")));
        assert_eq!(reviewed["input"]["command"], "cat source.rs");
        for cwd in ["..", "/tmp", "missing"] {
            nested["rawInput"]["Cwd"] = json!(cwd);
            assert_eq!(member_shell_args(&nested, &project, "item", "private-sentinel"), Err(Denial::ShellDirectory));
        }
        let mut unsafe_tool = tool.clone();
        unsafe_tool["rawInput"]["CommandLine"] = json!("echo private-sentinel");
        assert_eq!(member_shell_args(&unsafe_tool, &project, "item", "private-sentinel"), Err(Denial::ShellSensitive));
        let mut conflicting = tool.clone();
        conflicting["args"] = json!({"command":"different"});
        assert_eq!(member_shell_args(&conflicting, &project, "item", "private-sentinel"), Err(Denial::ShellConflict));
        assert_eq!(args(&command).unwrap()["input"]["command"],command);
        std::fs::create_dir_all(root.join("crates/host/src")).unwrap();
        std::fs::write(root.join("crates/host/src/agy_approval.rs"), "test").unwrap();
        for op in ["; pwd", "|wc -l", "&&pwd", ">/dev/null", "||pwd"] {
            let compound = format!("cat crates/host/src/agy_approval.rs{op}");
            assert_eq!(args(&compound).unwrap()["input"]["command"], compound);
            let secret = format!("{compound};echo abcdefghijklmno1234567890000");
            assert_eq!(args(&secret), Err(Denial::ShellSensitive));
        }
        std::fs::write(root.join("source file.rs"), "test").unwrap();
        for quote in ["'", "\""] {
            let quoted = format!("cat {quote}{}/source file.rs{quote}", project.root);
            assert_eq!(args(&quoted).unwrap()["input"]["command"], quoted);
            let compound = format!("{quoted}; echo done");
            assert_eq!(args(&compound).unwrap()["input"]["command"], compound);
            assert!(args(&format!("{quoted}; echo abcdefghijklmno1234567890000")).is_err());
        }
        for extra in ["private-sentinel","abcdefghijklmno1234567890000","eyAbcd.a.b"] {
            assert!(args(&format!("{command} {extra}")).is_err());
        }
    }

    #[test]
    fn external_path_workspace_aliases() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = ProjectBinding {
            root: root.to_str().unwrap().into(),
            id: "fixture".into(),
            identity: None,
        };
        let list =
            |path: &str| json!({"name":"list_dir","kind":"read","rawInput":{"DirectoryPath":path}});
        std::fs::create_dir(root.join("src")).unwrap();
        assert!(member_workspace_permission(&list("src/"), &project, false));
        for name in [".git", ".deck", ".tools", ".atl", ".claude", "src"] {
            std::os::unix::fs::symlink(root.join(name), root.join("link")).unwrap();
            if name != "src" {
                std::fs::create_dir(root.join(name)).unwrap();
            }
            for path in ["link/", "link/.", "link", "link/new"] {
                let tool = list(path);
                assert!(
                    !member_workspace_permission(&tool, &project, false),
                    "{path}"
                );
                assert!(outside_workspace(&tool, &project), "{path}");
            }
            std::fs::remove_file(root.join("link")).unwrap();
        }
    }

    // Protects single-file grep_search parity inside and outside the project root,
    // plus args fallback when ACP serializes absent rawInput as null. Fails if
    // read-only/dir-only constraints or malformed/conflicting envelopes relax.
    #[test]
    fn member_read_search_parity_and_null_raw_input_fallback() {
        let tmp = crate::external_path::external_tempdir();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("project");
        let sibling = base.join("sibling-worktree");
        let logs = base.join("external-logs");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir(&sibling).unwrap();
        std::fs::create_dir(&logs).unwrap();
        std::fs::write(sibling.join(".git"), "gitdir: fixture").unwrap();
        let inside_file = root.join("src/app.rs");
        let sibling_file = sibling.join("lib.rs");
        let log_file = logs.join("run.log");
        std::fs::write(&inside_file, "needle").unwrap();
        std::fs::write(&sibling_file, "needle").unwrap();
        std::fs::write(&log_file, "needle").unwrap();
        std::os::unix::fs::symlink(&sibling_file, root.join("escape.rs")).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/config"), "private").unwrap();
        let project = ProjectBinding {
            root: root.to_str().unwrap().into(),
            id: "fixture".into(),
            identity: None,
        };
        let allow_read = |tool: &Value| {
            if matches!(tool["name"].as_str(), Some("read_file" | "view_file")) {
                member_file_read(tool, &project, "unused-bearer").is_ok()
            } else {
                member_workspace_permission(tool, &project, false)
                    || external_target(tool, &project, false, "unused-bearer").is_some()
            }
        };

        // Single-file grep_search succeeds both inside and outside the project root.
        for path in [
            "src/app.rs".to_owned(),
            inside_file.display().to_string(),
            "../sibling-worktree/lib.rs".to_owned(),
            sibling_file.display().to_string(),
            "../external-logs/run.log".to_owned(),
            log_file.display().to_string(),
        ] {
            let grep = json!({"name":"grep_search","kind":"search","rawInput":{"SearchPath":path,"Query":"needle"}});
            assert!(allow_read(&grep), "grep_search should allow {path}");
        }
        // Directory grep_search works inside root but stays rejected outside.
        assert!(allow_read(&json!({"name":"grep_search","kind":"search","rawInput":{"SearchPath":"src","Query":"needle"}})));
        assert!(!allow_read(&json!({"name":"grep_search","kind":"search","rawInput":{"SearchPath":sibling,"Query":"needle"}})));
        // Dir-only and file-only native tools keep their target-type restrictions.
        for name in ["list_dir", "find_by_name", "glob", "search_files"] {
            assert!(!allow_read(&json!({"name":name,"kind":if name == "list_dir" {"read"} else {"search"},"rawInput":{"SearchPath":"src/app.rs","Query":"needle"}})), "{name}");
        }
        assert!(!allow_read(&json!({"name":"list_dir","kind":"read","rawInput":{"DirectoryPath":"src/app.rs"}})));
        assert!(!allow_read(&json!({"name":"read_file","kind":"read","rawInput":{"Path":"src"}})));
        // Symlink escape and protected .git metadata stay denied.
        for bad in ["escape.rs", ".git/config", "../sibling-worktree/.git"] {
            assert!(!allow_read(&json!({"name":"grep_search","kind":"search","rawInput":{"SearchPath":bad,"Query":"needle"}})), "{bad}");
            assert!(!allow_read(&json!({"name":"read_file","kind":"read","rawInput":{"Path":bad}})), "{bad}");
        }

        // Absent rawInput serialized as null falls back to valid args for reads/lists/grep.
        for tool in [
            json!({"name":"read_file","kind":"read","rawInput":null,"args":{"Path":"src/app.rs"}}),
            json!({"name":"read_file","kind":"read","rawInput":null,"args":{"Path":sibling_file}}),
            json!({"name":"read_file","kind":"read","rawInput":null,"args":{"Path":"../external-logs/run.log"}}),
            json!({"name":"list_dir","kind":"read","rawInput":null,"args":{"DirectoryPath":sibling}}),
            json!({"name":"grep_search","kind":"search","rawInput":null,"args":{"SearchPath":log_file,"Query":"needle"}}),
        ] {
            assert!(allow_read(&tool), "null rawInput fallback should allow {tool}");
        }
        // Fail closed for missing both, malformed non-null rawInput, conflicts, and edits.
        for denied in [
            json!({"name":"read_file","kind":"read","rawInput":null,"args":null}),
            json!({"name":"read_file","kind":"read","rawInput":[],"args":{"Path":sibling_file}}),
            json!({"name":"read_file","kind":"read","rawInput":null,"args":{"Path":sibling_file},"locations":[{"path":log_file}]}),
            json!({"name":"list_dir","kind":"read","rawInput":null,"args":null}),
            json!({"name":"grep_search","kind":"search","rawInput":null,"args":{"SearchPath":sibling,"Query":"needle"}}),
        ] {
            assert!(!allow_read(&denied), "should deny {denied}");
        }
        let null_edit = json!({"name":"edit_file","kind":"edit","rawInput":null,"args":{"Path":sibling_file,"Target":"needle","Replacement":"after"}});
        assert!(!member_workspace_permission(&null_edit, &project, true));
        assert!(external_target(&null_edit, &project, true, "unused-bearer").is_none());
        // External Cwd for member shell remains rejected.
        let ext_shell = json!({"name":"run_command","kind":"execute","rawInput":{"CommandLine":"ls","Cwd":sibling}});
        assert_eq!(member_shell(&ext_shell, &project, "item", "unused-bearer", true), Err(Denial::ShellDirectory));
    }

    #[test]
    fn external_path_workspace_fallback_names() {
        let project = ProjectBinding {
            root: "/project".into(),
            id: "fixture".into(),
            identity: None,
        };
        for name in ["replace", "find_by_name", "glob", "search_files"] {
            let tool = json!({"name":name,"rawInput":{"Path":".git/config"}});
            assert!(outside_workspace(&tool, &project), "{name}");
        }
    }

    #[test]
    fn agy_permission_outcome_cancels_ambiguous_option_ids() {
        // Protects ACP permission replies. Fails if a denial or approval is
        // sent with an option ID that the request also uses for another kind.
        let distinct = json!([
            {"optionId": "allow", "kind": "allow_once"},
            {"optionId": "deny", "kind": "reject_once"},
        ]);
        assert_eq!(
            outcome(&distinct, true),
            json!({"outcome":{"outcome":"selected","optionId":"allow"}})
        );
        assert_eq!(
            outcome(&distinct, false),
            json!({"outcome":{"outcome":"selected","optionId":"deny"}})
        );
        let shared = json!([
            {"optionId": "same", "kind": "allow_once"},
            {"optionId": "same", "kind": "reject_once"},
        ]);
        let cancelled = json!({"outcome":{"outcome":"cancelled"}});
        assert_eq!(outcome(&shared, false), cancelled);
        assert_eq!(outcome(&shared, true), cancelled);
        assert_eq!(outcome(&Value::Null, false), cancelled);
    }

    #[test]
    fn agy_review_rejects_fetch_credentials() {
        let review = |input: Value| {
            review_input(
                &json!({"name":"read_url_content","kind":"fetch","rawInput":input}),
                &ProjectBinding::default(),
                None,
            )
        };
        assert!(
            review(json!({"Url":"https://example.invalid/page",
            "Headers":{"X-Fake":"AGY_FIXTURE_PLANTED_VALUE"}}))
            .is_none()
        );
        assert!(review(json!({"Url":"https://example.invalid/page?opaque=hidden"})).is_none());
        assert!(review(json!({"Url":"https://account:hidden@example.invalid/page"})).is_none());
        assert!(review(json!({"Url":"https://example.invalid/page"})).is_some());
    }
    #[test]
    fn agy_read_and_search_review_projects_only_displayable_values() {
        // Protects read/search review and persistence. Fails if an unsafe
        // value is retained or if redaction prevents a Decision.
        let project = ProjectBinding {
            root: "/project".into(),
            ..Default::default()
        };
        let review = |kind, input| {
            review_input(
                &json!({"name":"fixture_search","kind":kind,"rawInput":input}),
                &project,
                None,
            )
            .map(|params| params["input"].clone())
        };

        let encoded = "https%3A%2F%2Fhost%2Ftoken";
        let read = review("read", json!({"Path":encoded})).expect("encoded path needs review");
        assert!(!read.to_string().contains(encoded));
        for path in [
            "HtTpS://host/private-path",
            "data:text/plain,private",
            "file:/private",
            "//host/private",
            "user:pass@host/private",
            "/project-other/private",
            "/project/../private",
            "../private",
        ] {
            let read = review("read", json!({"Path":path})).expect("redacted path needs review");
            assert!(!read.to_string().contains(path));
        }
        let search = review(
            "search",
            json!({
                "Path":"src//./lib.rs",
                "SearchPath":"/project/src//./lib.rs",
                "Query":"café (文字|42)",
                "Includes":["*.txt","src//lib.rs","src//*.rs",encoded],
            }),
        )
        .expect("project paths and queries need review");
        assert_eq!(search["Path"], "src/lib.rs");
        assert_eq!(search["SearchPath"], "/project/src/lib.rs");
        assert_eq!(search["Query"], "café (文字|42)");
        assert_eq!(search["Includes"][0], "*.txt");
        assert_eq!(search["Includes"][1], "src/lib.rs");
        assert!(!search.to_string().contains("src//*.rs"));
        assert!(!search.to_string().contains(encoded));

        for query in [
            encoded.to_owned(),
            "prefix HTTPS://host/private".into(),
            "data:private".into(),
            "//host/private".into(),
            "user@host".into(),
            "f".repeat(201),
        ] {
            let search = review("search", json!({"Query":query})).expect("query needs review");
            assert!(!search.to_string().contains(&query));
            assert!(
                search["Query"]
                    .as_str()
                    .unwrap()
                    .contains(&query.chars().count().to_string())
            );
        }
    }
}
