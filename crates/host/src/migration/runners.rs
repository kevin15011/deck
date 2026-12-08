//! Plan individual runner contributions and patch only their byte ranges.
use super::fs as safe;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs::{File, Permissions},
    io::{self, Read, Write},
    ops::Range,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

const MAX_CONFIG: usize = 8 * 1024 * 1024;
const MAX_MANAGED_FILE: usize = 64 * 1024 * 1024;
const MAX_RUNNER_BYTES: usize = 128 * 1024 * 1024;
const HOOKS: &[&str] = &[
    "deck-rtk-hook.cjs",
    "developer-team-execution.js",
    "rtk-rewrite.sh",
];
const PLUGINS: &[&str] = &["deck-model-variants.js", "developer-team-execution.js"];

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Locations {
    pub codex: PathBuf,
    pub claude: PathBuf,
    pub claude_json: PathBuf,
    pub gemini: PathBuf,
    pub opencode_config: Option<PathBuf>,
    pub opencode_dirs: Vec<PathBuf>,
}

impl Locations {
    pub fn protected(&self) -> impl Iterator<Item = &Path> {
        [&self.codex, &self.claude, &self.claude_json, &self.gemini]
            .into_iter()
            .map(PathBuf::as_path)
            .chain(self.opencode_config.as_deref())
            .chain(self.opencode_dirs.iter().map(PathBuf::as_path))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Edit {
    pub id: String,
    pub runner: String,
    pub path: PathBuf,
    pub selector: String,
    pub target: String,
    pub action: String,
    pub summary: String,
}

#[derive(Clone, Copy)]
enum Format {
    Json,
    Jsonc,
    Toml,
    Markdown,
    ManagedFile,
}

impl Format {
    fn max_size(self) -> usize {
        match self {
            Self::ManagedFile => MAX_MANAGED_FILE,
            _ => MAX_CONFIG,
        }
    }
}

struct Change {
    edit: Edit,
    spans: Vec<Range<usize>>,
}

pub(super) struct Candidate {
    path: PathBuf,
    stamp: safe::Stamp,
    before: Vec<u8>,
    format: Format,
    changes: Vec<Change>,
}

fn fail(path: &Path, reason: &str) -> String {
    format!("{}: {reason}", path.display())
}

fn digest(bytes: &[u8]) -> String {
    crate::tasks::digest(bytes)
}

fn read(path: &Path, max_size: usize) -> Result<Option<(File, safe::Stamp, Vec<u8>)>, String> {
    let file = match safe::entry(path, libc::O_RDONLY) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(fail(path, "unsafe or unreadable runner configuration")),
    };
    let meta = file
        .metadata()
        .map_err(|_| fail(path, "metadata unavailable"))?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o022 != 0
        || meta.len() > max_size as u64
    {
        return Err(fail(
            path,
            "runner file ownership, permissions or size are unsafe",
        ));
    }
    let stamp = safe::Stamp::of(&meta);
    let mut bytes = Vec::new();
    (&file)
        .take(max_size as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| fail(path, "read failed"))?;
    if bytes.len() > max_size
        || safe::Stamp::of(
            &file
                .metadata()
                .map_err(|_| fail(path, "metadata unavailable"))?,
        ) != stamp
    {
        return Err(fail(path, "runner file changed during scan"));
    }
    Ok(Some((file, stamp, bytes)))
}

fn mentions_root(text: &str, roots: &[PathBuf]) -> bool {
    // Only a path component boundary qualifies. In particular, deck2,
    // deck-next, and independently installed MCP executables are preserved.
    text.split(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '}' | ')' | ',' | '=' | ']')
    })
    .any(|token| {
        let token = token.trim_start_matches(['{', '@', '(', '[']);
        let path = Path::new(
            token
                .strip_prefix("file://")
                .or_else(|| token.strip_prefix("file:"))
                .unwrap_or(token),
        );
        path.is_absolute() && roots.iter().any(|root| path.starts_with(root))
    })
}

fn command_legacy(command: &str, runner: &str, roots: &[PathBuf]) -> bool {
    let words: Vec<_> = command
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '&' | '|'))
        .filter(|w| !w.is_empty())
        .collect();
    if words.windows(3).any(|w| {
        w[0].rsplit('/').next() == Some("rtk")
            && w[1] == "hook"
            && matches!(w[2], "codex" | "claude" | "antigravity" | "agy")
    }) {
        return false;
    }
    mentions_root(command, roots)
        || words.iter().any(|word| {
            let filename = word.rsplit('/').next().unwrap_or("");
            matches!(
                filename,
                "deck-rtk-hook.cjs" | "developer-team-execution.js"
            ) || runner == "claude"
                && filename == "rtk-rewrite.sh"
                && roots.iter().any(|root| Path::new(word).starts_with(root))
        })
}

fn points_to_legacy(value: &Value, roots: &[PathBuf]) -> bool {
    ["command", "args", "cwd", "path", "url"]
        .into_iter()
        .any(|key| match &value[key] {
            Value::String(text) => mentions_root(text, roots),
            Value::Array(values) => values
                .iter()
                .filter_map(Value::as_str)
                .any(|text| mentions_root(text, roots)),
            _ => false,
        })
}

fn reserved_plugin(value: &str) -> bool {
    let name = value.rsplit('/').next().unwrap_or(value);
    PLUGINS.contains(&name)
        || name == "deck-model-variants"
        || name.starts_with("deck-model-variants@")
}

#[derive(Clone)]
enum Part {
    Key(String),
    Index(usize),
}
impl Part {
    fn key(&self) -> Option<&str> {
        match self {
            Self::Key(key) => Some(key),
            Self::Index(_) => None,
        }
    }
}

struct JsonNode {
    span: Range<usize>,
    children: Vec<JsonEntry>,
}
struct JsonEntry {
    part: Part,
    start: usize,
    comma: Option<usize>,
    value: JsonNode,
}

fn whitespace(raw: &[u8], cursor: &mut usize) {
    while raw.get(*cursor).is_some_and(u8::is_ascii_whitespace) {
        *cursor += 1;
    }
}

fn string_end(raw: &[u8], cursor: &mut usize) {
    *cursor += 1;
    while raw[*cursor] != b'"' {
        *cursor += if raw[*cursor] == b'\\' { 2 } else { 1 };
    }
    *cursor += 1;
}

// The normalized input is already validated by serde. Keep offsets into the
// original text so comments, line endings and unrelated tokens survive.
fn json_node(raw: &[u8], cursor: &mut usize) -> JsonNode {
    whitespace(raw, cursor);
    let start = *cursor;
    let mut children = Vec::new();
    match raw[*cursor] {
        b'{' | b'[' => {
            let object = raw[*cursor] == b'{';
            let end = if object { b'}' } else { b']' };
            *cursor += 1;
            whitespace(raw, cursor);
            while raw[*cursor] != end {
                let start = *cursor;
                let part = if object {
                    string_end(raw, cursor);
                    let key = serde_json::from_slice(&raw[start..*cursor]).unwrap();
                    whitespace(raw, cursor);
                    *cursor += 1;
                    Part::Key(key)
                } else {
                    Part::Index(children.len())
                };
                let value = json_node(raw, cursor);
                whitespace(raw, cursor);
                let comma = (raw[*cursor] == b',').then_some(*cursor);
                children.push(JsonEntry {
                    part,
                    start,
                    comma,
                    value,
                });
                if comma.is_some() {
                    *cursor += 1;
                    whitespace(raw, cursor);
                }
            }
            *cursor += 1;
        }
        b'"' => string_end(raw, cursor),
        _ => {
            while raw
                .get(*cursor)
                .is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b',' | b']' | b'}'))
            {
                *cursor += 1;
            }
        }
    }
    JsonNode {
        span: start..*cursor,
        children,
    }
}

fn json_target(
    path: &[Part],
    value: &Value,
    runner: &str,
    roots: &[PathBuf],
) -> Option<&'static str> {
    let path = if runner == "claude"
        && path.first().and_then(Part::key) == Some("projects")
        && path.len() >= 3
    {
        &path[2..]
    } else {
        path
    };
    let head = path.first()?.key()?;
    let last = path.last()?;
    let agy_hook = runner == "gemini" && head == "rtk-rewrite";
    if path.len() == 2
        && matches!(head, "mcpServers" | "mcp_servers" | "mcp")
        && last.key().is_some()
        && points_to_legacy(value, roots)
    {
        return Some("Deck 1 MCP registration");
    }
    if path.len() == 5
        && (head == "hooks" || agy_hook)
        && path[3].key() == Some("hooks")
        && matches!(last, Part::Index(_))
        && value["command"]
            .as_str()
            .is_some_and(|command| command_legacy(command, runner, roots))
    {
        return Some("Deck 1 hook command");
    }
    if runner == "opencode" && path.len() == 2 {
        if head == "plugin"
            && matches!(last, Part::Index(_))
            && value
                .as_str()
                .or_else(|| value.get(0).and_then(Value::as_str))
                .is_some_and(|entry| reserved_plugin(entry) || mentions_root(entry, roots))
        {
            return Some("Deck 1 plugin registration");
        }
        if head == "agent" && last.key().is_some_and(|name| name.starts_with("deck-")) {
            return Some("Deck 1 agent registration");
        }
    }
    None
}

fn collect_json(
    node: &JsonNode,
    value: &Value,
    path: &mut Vec<Part>,
    candidate: &mut Candidate,
    runner: &'static str,
    roots: &[PathBuf],
) -> Result<(), String> {
    let mut keys = BTreeSet::new();
    for entry in &node.children {
        if let Some(key) = entry.part.key()
            && !keys.insert(key)
        {
            return Err("duplicate runner configuration key".into());
        }
    }
    // Build each edit independently. Its preceding separator is needed only
    // when it is the last selected entry at apply time (handled by the group).
    for (index, entry) in node.children.iter().enumerate() {
        let value = match &entry.part {
            Part::Key(key) => &value[key],
            Part::Index(index) => &value[index],
        };
        path.push(entry.part.clone());
        if let Some(target) = json_target(path, value, runner, roots) {
            let selector = path.iter().fold(String::new(), |mut ptr, part| {
                ptr.push('/');
                match part {
                    Part::Key(key) => ptr.push_str(&key.replace('~', "~0").replace('/', "~1")),
                    Part::Index(index) => ptr.push_str(&index.to_string()),
                }
                ptr
            });
            let following = entry.comma;
            let preceding = index.checked_sub(1).and_then(|i| node.children[i].comma);
            let mut spans = vec![entry.start..entry.value.span.end];
            spans.push(following.map_or(0..0, |i| i..i + 1));
            spans.push(preceding.map_or(0..0, |i| i..i + 1));
            candidate.add(runner, selector, target, spans);
        } else {
            collect_json(&entry.value, value, path, candidate, runner, roots)?;
        }
        path.pop();
    }
    Ok(())
}

fn parsed_toml(raw: &str) -> Result<toml::Value, String> {
    toml::from_str(raw).map_err(|_| "Invalid runner TOML".into())
}

fn toml_section(line: &str) -> Option<Vec<String>> {
    let header = line.trim();
    if !header.starts_with('[') {
        return None;
    }
    let mut node = parsed_toml(&format!("{header}\ndeck_migration_header = true")).ok()?;
    let mut path = Vec::new();
    loop {
        if let Some(array) = node.as_array_mut() {
            node = array.pop()?;
        }
        let table = node.as_table_mut()?;
        if table.len() != 1 {
            return None;
        }
        let key = table.keys().next()?.to_owned();
        if key == "deck_migration_header" && table[&key].as_bool() == Some(true) {
            return Some(path);
        }
        node = table.remove(&key)?;
        path.push(key);
    }
}

fn collect_toml(
    candidate: &mut Candidate,
    raw: &str,
    runner: &'static str,
    roots: &[PathBuf],
) -> Result<(), String> {
    let parsed = parsed_toml(raw)?;
    let Some(servers) = parsed.get("mcp_servers").and_then(toml::Value::as_table) else {
        return Ok(());
    };
    let mut offset = 0;
    let mut headers = Vec::new();
    for line in raw.split_inclusive('\n') {
        if let Some(path) = toml_section(line) {
            headers.push((offset, path));
        }
        offset += line.len();
    }
    for (key, entry) in servers {
        let as_json = serde_json::to_value(entry).map_err(|_| "Invalid runner MCP registration")?;
        if !points_to_legacy(&as_json, roots) {
            continue;
        }
        let mut spans = Vec::new();
        for (index, (start, path)) in headers.iter().enumerate() {
            if path.first().is_some_and(|p| p == "mcp_servers") && path.get(1) == Some(key) {
                let end = headers.get(index + 1).map_or(raw.len(), |h| h.0);
                // Preserve free-standing comments and blank lines bordering a
                // removed table. Final semantic validation fences multiline TOML.
                let mut tail = *start;
                let mut content = *start;
                for line in raw[*start..end].split_inclusive('\n') {
                    tail += line.len();
                    if !line.trim().is_empty() && !line.trim_start().starts_with('#') {
                        content = tail - (line.len() - line.trim_end_matches(['\r', '\n']).len());
                    }
                }
                spans.push(*start..content);
            }
        }
        if spans.is_empty() {
            return Err("Deck 1 MCP contribution uses an unsupported inline TOML table".into());
        }
        candidate.add(
            runner,
            format!("mcp_servers.{key}"),
            "Deck 1 MCP registration",
            spans,
        );
    }
    Ok(())
}

fn collect_markdown(candidate: &mut Candidate, raw: &str, runner: &'static str, roots: &[PathBuf]) {
    let mut offset = 0;
    let mut block = None;
    for line in raw.split_inclusive('\n') {
        let marker = line.trim().to_ascii_lowercase();
        let managed = marker.starts_with("<!--")
            && marker.ends_with("-->")
            && (marker.contains("deck") || marker.contains("rtk"));
        if managed && (marker.contains(":start") || marker.contains("begin")) {
            block = Some(offset);
        }
        if managed && (marker.contains(":end") || marker.contains("end ")) {
            if let Some(start) = block.take() {
                let end = offset + line.len();
                let body = &raw[start..end];
                if (HOOKS.iter().any(|name| body.contains(name)) || mentions_root(body, roots))
                    && !body.contains("rtk hook ")
                {
                    candidate.add(
                        runner,
                        format!("byte:{start}"),
                        "Deck 1 managed instructions",
                        vec![start..end],
                    );
                }
            }
        } else if block.is_none() && marker.starts_with('@') && mentions_root(line, roots) {
            candidate.add(
                runner,
                format!("byte:{offset}"),
                "Deck 1 instruction include",
                vec![offset..offset + line.len()],
            );
        }
        offset += line.len();
    }
}

impl Candidate {
    fn add(
        &mut self,
        runner: &'static str,
        selector: String,
        target: &'static str,
        spans: Vec<Range<usize>>,
    ) {
        let id = digest(
            serde_json::to_string(&(&self.path, &selector, target))
                .unwrap()
                .as_bytes(),
        );
        let remove_file = matches!(self.format, Format::ManagedFile);
        self.changes.push(Change {
            edit: Edit {
                id,
                runner: runner.into(),
                path: self.path.clone(),
                selector,
                target: target.into(),
                action: if remove_file {
                    "remove_file"
                } else {
                    "remove_entry"
                }
                .into(),
                summary: if remove_file {
                    "Remove a Deck 1 integration file"
                } else {
                    "Remove a Deck 1 configuration contribution"
                }
                .into(),
            },
            spans,
        });
    }

    pub fn edits(&self) -> impl Iterator<Item = &Edit> {
        self.changes.iter().map(|change| &change.edit)
    }

    pub fn fingerprint(&self) -> (String, &safe::Stamp) {
        (digest(&self.before), &self.stamp)
    }

    fn render(&self, skipped: &BTreeSet<String>) -> Result<Option<Patch>, String> {
        let selected: Vec<_> = self
            .changes
            .iter()
            .filter(|entry| !skipped.contains(&entry.edit.id))
            .collect();
        if selected.is_empty() {
            return Ok(None);
        }
        let ids = selected
            .iter()
            .map(|change| change.edit.id.clone())
            .collect();
        let after = if matches!(self.format, Format::ManagedFile) {
            None
        } else {
            let json = matches!(self.format, Format::Json | Format::Jsonc);
            let mut ranges = Vec::new();
            for change in &selected {
                if json {
                    let [entry, following, preceding] = &change.spans[..] else {
                        unreachable!()
                    };
                    ranges.push(entry.clone());
                    ranges.push(following.clone());
                    if following.is_empty() {
                        // Walk backwards across a trailing run of deletions
                        // until the preceding separator belongs to a kept item.
                        let mut previous = preceding;
                        while !previous.is_empty() {
                            if let Some(changed) =
                                selected.iter().find(|other| &other.spans[1] == previous)
                            {
                                previous = &changed.spans[2];
                            } else {
                                ranges.push(previous.clone());
                                break;
                            }
                        }
                    }
                } else {
                    ranges.extend(change.spans.iter().cloned());
                }
            }
            ranges.retain(|range| !range.is_empty());
            ranges.sort_unstable_by_key(|range| (range.start, range.end));
            let mut written = 0;
            let mut output = Vec::new();
            for range in ranges {
                if range.start >= written {
                    output.extend_from_slice(&self.before[written..range.start]);
                }
                written = written.max(range.end);
            }
            output.extend_from_slice(&self.before[written..]);
            self.validate_output(&output, &selected)?;
            Some(output)
        };
        Ok(Some(Patch {
            record: Record {
                path: self.path.clone(),
                stamp: self.stamp.clone(),
                before: digest(&self.before),
                after: after.as_deref().map(digest),
                ids,
                mode: 0,
            },
            after,
        }))
    }

    fn validate_output(&self, output: &[u8], selected: &[&Change]) -> Result<(), String> {
        let parse = |bytes: &[u8]| -> Result<Value, String> {
            let raw =
                std::str::from_utf8(bytes).map_err(|_| "Invalid runner configuration encoding")?;
            match self.format {
                Format::Json => serde_json::from_str(raw).map_err(|_| "Invalid runner JSON".into()),
                Format::Jsonc => crate::connected_opencode::source::jsonc(raw),
                Format::Toml => serde_json::to_value(parsed_toml(raw)?)
                    .map_err(|_| "Invalid runner TOML value".into()),
                _ => unreachable!(),
            }
        };
        let mut expected = match self.format {
            Format::Markdown => return Ok(()),
            _ => parse(&self.before)?,
        };
        if matches!(self.format, Format::Toml) {
            for change in selected {
                let key = change.edit.selector.strip_prefix("mcp_servers.").unwrap();
                expected["mcp_servers"].as_object_mut().unwrap().remove(key);
            }
            if expected["mcp_servers"]
                .as_object()
                .is_some_and(|servers| servers.is_empty())
            {
                expected.as_object_mut().unwrap().remove("mcp_servers");
                let mut actual = parse(output)?;
                if actual["mcp_servers"]
                    .as_object()
                    .is_some_and(|servers| servers.is_empty())
                {
                    actual.as_object_mut().unwrap().remove("mcp_servers");
                }
                return (actual == expected)
                    .then_some(())
                    .ok_or_else(|| fail(&self.path, "TOML patch changed unrelated settings"));
            }
        } else {
            // Descending original entry position keeps array indices stable.
            let mut ordered = selected.to_vec();
            ordered.sort_unstable_by_key(|change| std::cmp::Reverse(change.spans[0].start));
            for change in ordered {
                let (parent, key) = change.edit.selector.rsplit_once('/').unwrap();
                let parent = expected.pointer_mut(parent).unwrap();
                if let Some(array) = parent.as_array_mut() {
                    array.remove(key.parse::<usize>().unwrap());
                } else {
                    parent
                        .as_object_mut()
                        .unwrap()
                        .remove(&key.replace("~1", "/").replace("~0", "~"));
                }
            }
        }
        (parse(output)? == expected)
            .then_some(())
            .ok_or_else(|| fail(&self.path, "runner patch changed unrelated settings"))
    }
}

fn directory_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    let dir = match safe::entry(path, libc::O_RDONLY | libc::O_DIRECTORY) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(fail(path, "unsafe runner directory")),
    };
    let mut entries = Vec::new();
    for entry in
        crate::platform::fs::read_dir_fd(&dir).map_err(|_| fail(path, "cannot list runner directory"))?
    {
        let entry = entry.map_err(|_| fail(path, "cannot read runner directory entry"))?;
        if entries.len() == 4096 {
            return Err(fail(path, "runner directory exceeds scan bound"));
        }
        entries.push(path.join(entry.file_name()));
    }
    entries.sort();
    Ok(entries)
}

fn configuration_files(
    locations: &Locations,
) -> (BTreeMap<PathBuf, (&'static str, Format)>, Vec<String>) {
    let mut files = BTreeMap::new();
    let mut errors = Vec::new();
    for (base, runner, names) in [
        (
            &locations.codex,
            "codex",
            &[
                ("config.toml", Format::Toml),
                ("hooks.json", Format::Json),
                ("AGENTS.md", Format::Markdown),
                ("RTK.md", Format::Markdown),
            ][..],
        ),
        (
            &locations.claude,
            "claude",
            &[
                ("settings.json", Format::Json),
                ("CLAUDE.md", Format::Markdown),
                ("RTK.md", Format::Markdown),
                ("hooks/rtk-rewrite.sh", Format::ManagedFile),
            ][..],
        ),
        (
            &locations.gemini,
            "gemini",
            &[
                ("config/mcp_config.json", Format::Json),
                ("settings.json", Format::Json),
                ("config/plugins/rtk/hooks.json", Format::Json),
                ("config/plugins/rtk/rules/AGENTS.md", Format::Markdown),
            ][..],
        ),
    ] {
        for (name, format) in names {
            files.entry(base.join(name)).or_insert((runner, *format));
        }
    }
    files
        .entry(locations.claude_json.clone())
        .or_insert(("claude", Format::Json));
    for dir in &locations.opencode_dirs {
        for name in ["config.json", "opencode.json", "opencode.jsonc"] {
            files
                .entry(dir.join(name))
                .or_insert(("opencode", Format::Jsonc));
        }
    }
    if let Some(path) = &locations.opencode_config {
        files
            .entry(path.clone())
            .or_insert(("opencode", Format::Jsonc));
    }
    let plugin_dirs = locations.opencode_dirs.iter().flat_map(|dir| {
        [
            (dir.join("plugin"), "opencode"),
            (dir.join("plugins"), "opencode"),
        ]
    });
    for (dir, runner) in [
        (locations.codex.join("agents"), "codex"),
        (locations.codex.join("deck/hooks"), "codex"),
        (locations.gemini.join("config/plugins/rtk"), "gemini"),
    ]
    .into_iter()
    .chain(plugin_dirs)
    {
        match directory_files(&dir) {
            Ok(paths) => {
                for path in paths {
                    let name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
                    let candidate = match runner {
                        "codex" => {
                            HOOKS.contains(&name)
                                || name.starts_with("deck-") && name.ends_with(".toml")
                        }
                        "gemini" => {
                            HOOKS.contains(&name)
                                || matches!(
                                    name,
                                    "index.js" | "rtk.js" | "plugin.json" | "manifest.json"
                                )
                        }
                        _ => PLUGINS.contains(&name) || name == "rtk.ts",
                    };
                    if candidate {
                        files.entry(path).or_insert((runner, Format::ManagedFile));
                    }
                }
            }
            Err(error) => errors.push(error),
        }
    }
    (files, errors)
}

pub(super) fn scan(
    locations: &Locations,
    roots: &[PathBuf],
    forbidden: &[PathBuf],
) -> (Vec<Candidate>, Vec<String>) {
    let (files, mut errors) = configuration_files(locations);
    let mut candidates = Vec::new();
    let mut total = 0;
    for (path, (runner, format)) in files {
        if !path.is_absolute()
            || !path
                .to_str()
                .is_some_and(|s| !s.chars().any(char::is_control))
            || forbidden.iter().any(|root| path.starts_with(root))
        {
            errors.push(fail(
                &path,
                "runner file overlaps protected storage or project",
            ));
            continue;
        }
        let (_, stamp, bytes) = match read(&path, format.max_size()) {
            Ok(Some(file)) => file,
            Ok(None) => continue,
            Err(issue) => {
                errors.push(issue);
                continue;
            }
        };
        total += bytes.len();
        if total > MAX_RUNNER_BYTES {
            errors.push(fail(&path, "runner files exceed the combined scan bound"));
            break;
        }
        let candidate = (|| {
            let mut candidate = Candidate {
                path: path.clone(),
                stamp,
                before: bytes,
                format,
                changes: Vec::new(),
            };
            // Zero-byte files can be intentional placeholders.
            if !candidate.before.is_empty() {
                let text = String::from_utf8(candidate.before.clone())
                    .map_err(|_| "non-UTF-8 runner file")?;
                match format {
                    Format::Json | Format::Jsonc => {
                        let (value, normalized): (Value, Vec<u8>) =
                            if matches!(format, Format::Jsonc) {
                                (
                                    crate::connected_opencode::source::jsonc(&text)?,
                                    crate::connected_opencode::source::jsonc_bytes(&text, true)?,
                                )
                            } else {
                                (
                                    serde_json::from_str(&text)
                                        .map_err(|_| "invalid runner JSON")?,
                                    text.into_bytes(),
                                )
                            };
                        let mut cursor = 0;
                        let tree = json_node(&normalized, &mut cursor);
                        collect_json(
                            &tree,
                            &value,
                            &mut Vec::new(),
                            &mut candidate,
                            runner,
                            roots,
                        )?;
                    }
                    Format::Toml => collect_toml(&mut candidate, &text, runner, roots)?,
                    Format::Markdown => collect_markdown(&mut candidate, &text, runner, roots),
                    Format::ManagedFile => {
                        let name = path.file_name().and_then(OsStr::to_str).unwrap();
                        let native = text.contains("rtk hook ") || text.contains("rtk-owned:");
                        let branded = text.contains("Deck 1")
                            || text.contains("deck-v1")
                            || mentions_root(&text, roots)
                            || text.contains("deck-rtk-hook.cjs")
                            || text.contains("developer-team-execution.js");
                        let reserved = matches!(
                            name,
                            "deck-rtk-hook.cjs"
                                | "developer-team-execution.js"
                                | "deck-model-variants.js"
                        );
                        if !native && (reserved || branded) {
                            candidate.add(runner, "file".into(), "Deck 1 integration file", vec![]);
                        }
                    }
                }
            }
            Ok::<_, String>(candidate)
        })();
        match candidate {
            Ok(candidate) => candidates.push(candidate),
            Err(reason) => errors.push(fail(&path, &reason)),
        }
    }
    (candidates, errors)
}

fn collect_paths(text: &str, roots: &[PathBuf], paths: &mut BTreeSet<PathBuf>) {
    for root in roots {
        let Some(prefix) = root.to_str() else {
            continue;
        };
        for (at, _) in text.match_indices(prefix) {
            let tail = &text[at + prefix.len()..];
            let delimiter = |c: char| {
                matches!(
                    c,
                    '"' | '\'' | '\\' | ';' | '&' | '|' | ',' | ')' | '}' | ']' | '?' | '#' | ':'
                )
            };
            if tail.starts_with('/') {
                let end = tail
                    .char_indices()
                    .find(|&(offset, c)| offset >= libc::PATH_MAX as usize || delimiter(c))
                    .map_or(tail.len(), |(offset, _)| offset);
                let span = tail[..end].trim_end();
                // Check both a shell argument and a quoted path containing spaces.
                for suffix in [span, span.split_whitespace().next().unwrap_or_default()] {
                    let mut path = root.clone();
                    for component in Path::new(suffix).components() {
                        match component {
                            std::path::Component::Normal(part) => path.push(part),
                            std::path::Component::ParentDir => {
                                path.pop();
                            }
                            _ => {}
                        }
                    }
                    if path.starts_with(root) {
                        paths.insert(path);
                    }
                }
            } else if tail.starts_with(|c: char| c.is_whitespace() || delimiter(c))
                || tail.is_empty()
            {
                paths.insert(root.clone());
            }
        }
    }
}

fn collect_json_paths(value: &Value, roots: &[PathBuf], paths: &mut BTreeSet<PathBuf>) {
    match value {
        Value::String(text) => collect_paths(text, roots, paths),
        Value::Array(values) => {
            for value in values {
                collect_json_paths(value, roots, paths);
            }
        }
        Value::Object(values) => {
            for (key, value) in values {
                collect_paths(key, roots, paths);
                collect_json_paths(value, roots, paths);
            }
        }
        _ => {}
    }
}

/// Read surviving configuration independently of the list of editable sections.
/// Unreadable or invalid files make it unsafe to decide what can be unlinked.
pub(super) fn references(
    locations: &Locations,
    roots: &[PathBuf],
) -> Result<BTreeSet<PathBuf>, String> {
    let (files, errors) = configuration_files(locations);
    if let Some(error) = errors.into_iter().next() {
        return Err(error);
    }
    let mut paths = BTreeSet::new();
    let mut total = 0;
    for (path, (_, format)) in files {
        let Some((_, _, bytes)) = read(&path, format.max_size())? else {
            continue;
        };
        total += bytes.len();
        if total > MAX_RUNNER_BYTES {
            return Err("Runner files exceed the combined scan bound".into());
        }
        if bytes.is_empty() {
            continue;
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| fail(&path, "non-UTF-8 runner file"))?;
        collect_paths(text, roots, &mut paths);
        let invalid = || fail(&path, "invalid runner configuration");
        let decoded = match format {
            Format::Json => serde_json::from_str(text).map_err(|_| invalid())?,
            Format::Jsonc => {
                crate::connected_opencode::source::jsonc(text).map_err(|_| invalid())?
            }
            Format::Toml => serde_json::to_value(parsed_toml(text).map_err(|_| invalid())?)
                .map_err(|_| invalid())?,
            Format::Markdown | Format::ManagedFile => continue,
        };
        collect_json_paths(&decoded, roots, &mut paths);
    }
    Ok(paths)
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Record {
    pub path: PathBuf,
    stamp: safe::Stamp,
    before: String,
    after: Option<String>,
    pub ids: Vec<String>,
    mode: u32,
}
impl Record {
    fn max_size(&self) -> usize {
        // Managed files are removed whole. Persisted removal records have no postimage.
        if self.after.is_none() {
            MAX_MANAGED_FILE
        } else {
            MAX_CONFIG
        }
    }
}

pub(super) struct Patch {
    pub record: Record,
    after: Option<Vec<u8>>,
}

fn backup_name(index: usize) -> String {
    format!("{index}.original")
}

pub(super) fn prune_backups(records: &[Record], directory: &Path) -> Result<(), String> {
    let unavailable = |_| "Cannot prune private runner rollback copies".to_string();
    match safe::entry(directory, libc::O_RDONLY | libc::O_DIRECTORY) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(unavailable(error)),
        Ok(_) => {}
    }
    let dir = crate::history::migration_input::private_root(directory)?;
    for index in 0..records.len() {
        match safe::unlink(&dir, OsStr::new(&backup_name(index)), false) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(unavailable(error)),
        }
    }
    let parent = safe::directory(directory.parent().ok_or("Missing rollback parent")?)
        .map_err(unavailable)?;
    safe::unlink(
        &parent,
        directory.file_name().ok_or("Missing rollback directory")?,
        true,
    )
    .map_err(unavailable)
}

fn preimage(record: &Record) -> Result<(File, Vec<u8>), String> {
    let (file, stamp, bytes) = read(&record.path, record.max_size())?
        .ok_or_else(|| fail(&record.path, "runner file disappeared after preview"))?;
    if stamp != record.stamp || digest(&bytes) != record.before {
        return Err(fail(&record.path, "runner file changed after preview"));
    }
    Ok((file, bytes))
}

pub(super) fn prepare(
    candidates: &[Candidate],
    skipped: &BTreeSet<String>,
    directory: &Path,
) -> Result<Vec<Patch>, String> {
    let mut patches = Vec::new();
    for candidate in candidates {
        if let Some(mut patch) = candidate.render(skipped)? {
            let (file, bytes) = preimage(&patch.record)?;
            patch.record.mode = file
                .metadata()
                .map_err(|_| "Cannot read runner permissions")?
                .mode()
                & 0o777;
            let mut backup = tempfile::NamedTempFile::new_in(directory)
                .map_err(|_| "Cannot stage private runner backup")?;
            backup
                .write_all(&bytes)
                .and_then(|()| backup.as_file().sync_all())
                .map_err(|_| "Cannot write private runner backup")?;
            backup
                .persist_noclobber(directory.join(backup_name(patches.len())))
                .map_err(|_| "Cannot persist private runner backup")?;
            patches.push(patch);
        }
    }
    File::open(directory)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| "Cannot sync runner rollback directory")?;
    Ok(patches)
}

fn replace(
    record: &Record,
    output: Option<&[u8]>,
    check: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let parent = safe::directory(record.path.parent().ok_or("Runner file has no parent")?)
        .map_err(|_| fail(&record.path, "runner parent unavailable"))?;
    let name = record.path.file_name().ok_or("Invalid runner file name")?;
    let fd_path = safe::fd_path(&parent).map_err(|_| fail(&record.path, "cannot resolve runner directory"))?;
    let staged = output
        .map(|bytes| {
            let mut temp = tempfile::NamedTempFile::new_in(&fd_path)
                .map_err(|_| "Cannot stage runner replacement")?;
            temp.write_all(bytes)
                .and_then(|()| {
                    temp.as_file()
                        .set_permissions(Permissions::from_mode(record.mode))
                })
                .and_then(|()| temp.as_file().sync_all())
                .map_err(|_| "Cannot write runner replacement")?;
            Ok::<_, String>(temp)
        })
        .transpose()?;
    check()?;
    let current_parent = safe::directory(record.path.parent().unwrap())
        .and_then(|file| file.metadata())
        .map_err(|_| "Runner parent changed")?;
    if safe::Stamp::of(&current_parent).identity()
        != safe::Stamp::of(&parent.metadata().map_err(|_| "Runner parent unavailable")?).identity()
    {
        return Err(fail(&record.path, "runner parent changed"));
    }
    if let Some(staged) = staged {
        staged
            .persist(fd_path.join(name))
            .map_err(|_| fail(&record.path, "atomic runner replacement failed"))?;
        parent
            .sync_all()
            .map_err(|_| fail(&record.path, "cannot sync runner directory"))
    } else {
        safe::unlink(&parent, name, false)
            .map_err(|_| fail(&record.path, "cannot remove legacy runner file"))
    }
}

#[cfg(test)]
type ApplyProbe = Box<dyn Fn(&Path)>;
#[cfg(test)]
thread_local! {
    pub(super) static APPLY_PROBE: std::cell::RefCell<Option<ApplyProbe>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn apply(patches: &[Patch]) -> Result<(), String> {
    for patch in patches {
        #[cfg(test)]
        APPLY_PROBE.with(|probe| {
            if let Some(probe) = probe.borrow().as_ref() {
                probe(&patch.record.path);
            }
        });
        replace(&patch.record, patch.after.as_deref(), || {
            preimage(&patch.record).map(|_| ())
        })?;
        verify(&patch.record)?;
    }
    Ok(())
}

pub(super) fn verify(record: &Record) -> Result<(), String> {
    if read(&record.path, record.max_size())?.map(|(_, _, bytes)| digest(&bytes)) != record.after {
        return Err(fail(&record.path, "runner verification failed"));
    }
    Ok(())
}

pub(super) fn rollback(records: &[Record], directory: &Path) -> Result<(), String> {
    let mut failures = Vec::new();
    for (index, record) in records.iter().enumerate().rev() {
        let restore = (|| {
            let current =
                read(&record.path, record.max_size())?.map(|(_, _, bytes)| digest(&bytes));
            if current.as_deref() == Some(record.before.as_str()) {
                return Ok(());
            }
            if current != record.after {
                return Err(fail(
                    &record.path,
                    "external runner change preserved; private rollback copy retained",
                ));
            }
            // Never follow a replacement backup or parent directory.
            let backup = safe::entry(&directory.join(backup_name(index)), libc::O_RDONLY)
                .map_err(|_| "Missing private runner rollback copy")?;
            let meta = backup
                .metadata()
                .map_err(|_| "Cannot inspect runner rollback copy")?;
            let mut bytes = Vec::new();
            if !meta.is_file()
                || meta.uid() != unsafe { libc::geteuid() }
                || meta.mode() & 0o077 != 0
                || meta.len() > record.max_size() as u64
                || backup
                    .take(record.max_size() as u64 + 1)
                    .read_to_end(&mut bytes)
                    .is_err()
                || bytes.len() > record.max_size()
                || digest(&bytes) != record.before
            {
                return Err("Invalid private runner rollback copy".into());
            }
            replace(record, Some(&bytes), || verify(record))?;
            if read(&record.path, record.max_size())?
                .map(|(_, _, bytes)| digest(&bytes))
                .as_deref()
                != Some(&record.before)
            {
                return Err(fail(
                    &record.path,
                    "restored runner file could not be verified",
                ));
            }
            Ok(())
        })();
        if let Err(issue) = restore {
            failures.push(issue);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
