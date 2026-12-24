//! Classify verified ACP shell effects. An unsupported segment makes the whole request fresh.
use super::bash::{self, Separator};
use std::{
    collections::BTreeSet,
    iter::Peekable,
    path::{Component, Path, PathBuf},
    str::Chars,
};

const MAX_COMMAND_BYTES: usize = 16_384;

const RTK_SUPPORTED: &[&str] = &[
    "bun", "cargo", "cat", "find", "git", "grep", "head", "ls", "rg", "tail", "wc",
];

const FIND_DENIED: &[&str] = &[
    "-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprint", "-fprint0", "-fprintf", "-fls",
];

const CARGO_DENIED_PREFIXES: &[&str] = &[
    "--config",
    "--manifest-path",
    "--target-dir",
    "--out",
    "--artifact-dir",
    "--exec",
    "--cwd",
    "--preload",
    "--ext-diff",
    "--textconv",
    "--git-dir",
    "--work-tree",
    "--exec-path",
];

const BUN_DENIED_PREFIXES: &[&str] = &[
    "--config",
    "--preload",
    "--cwd",
    "--root",
    "--env-file",
    "--exec",
    "--output",
    "--outfile",
    "--target",
];

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    Intrinsic,
    Consent { capabilities: BTreeSet<String> },
    Fresh { reason: &'static str },
    Blocked { reason: &'static str },
}

pub(super) fn classify(command: &str, root: &Path, cwd: &Path, rtk: Option<&Path>, read_only: bool) -> Effect {
    if command.trim().is_empty() || command.len() > MAX_COMMAND_BYTES || command.contains('\0') {
        return Effect::Blocked {
            reason: "invalid_command",
        };
    }
    if crate::execution_view::sensitive_bash(command) {
        return Effect::Fresh { reason: "sensitive" };
    }
    match effects(command, root, cwd, rtk) {
        None => Effect::Fresh {
            reason: "unverified_effect",
        },
        Some(set) if set.is_empty() => Effect::Intrinsic,
        Some(set) if read_only && set.iter().any(|c| c != "git.inspect") => Effect::Fresh {
            reason: "read_only_role",
        },
        Some(capabilities) => Effect::Consent { capabilities },
    }
}

fn effects(command: &str, root: &Path, cwd: &Path, rtk: Option<&Path>) -> Option<BTreeSet<String>> {
    let canonical_root = root.canonicalize().ok()?;
    let mut current_cwd = cwd.canonicalize().ok()?;
    if !current_cwd.is_dir() || !current_cwd.starts_with(&canonical_root) {
        return None;
    }
    checked_path(
        &canonical_root,
        &canonical_root,
        current_cwd.to_str()?,
        false,
        &mut 4096,
    )?;
    let rtk_path = configured_rtk(rtk);
    let tokens = tokenize(command.trim_matches([' ', '\t', '\n']))?;
    if tokens.len() > 512 {
        return None;
    }
    let mut out = BTreeSet::new();
    let mut words: Vec<&Word> = Vec::new();
    let mut saw_stderr_redirect = false;
    let mut in_pipeline = false;
    let mut trailing_terminator = false;
    let mut allow_cd = true;
    let initial_cwd = current_cwd.clone();
    let end = Token::Separator(Separator::End);
    for token in tokens.iter().chain(std::iter::once(&end)) {
        let separator = match token {
            Token::Word(word) => {
                if saw_stderr_redirect || word.text.chars().any(unsafe_char) {
                    return None;
                }
                words.push(word);
                continue;
            }
            Token::StderrRedirect => {
                if words.is_empty() || saw_stderr_redirect {
                    return None;
                }
                saw_stderr_redirect = true;
                continue;
            }
            Token::Separator(separator) => *separator,
        };
        // After a failed cd, a sequence may resume in the original directory.
        // Only permit that ambiguity when both canonical directories coincide.
        if current_cwd != initial_cwd && !matches!(separator, Separator::And | Separator::Pipe | Separator::End) {
            return None;
        }
        if words.is_empty() {
            return (!saw_stderr_redirect && trailing_terminator && matches!(separator, Separator::End))
                .then_some(out);
        }
        let capability = classify_segment(
            &words,
            &canonical_root,
            &mut current_cwd,
            rtk_path,
            in_pipeline,
            allow_cd,
            separator,
        )?;
        allow_cd = false;
        if let Some(name) = capability {
            out.insert(name);
        }
        words.clear();
        saw_stderr_redirect = false;
        trailing_terminator = matches!(separator, Separator::Next);
        in_pipeline = match separator {
            Separator::End => return Some(out),
            Separator::Pipe => true,
            Separator::And | Separator::Or | Separator::Next => false,
            Separator::Open | Separator::Close => return None,
        };
    }
    None
}

enum Token {
    Word(Word),
    StderrRedirect,
    Separator(Separator),
}

struct Word {
    text: String,
    quoted: bool,
    unquoted_glob: bool,
}

fn tokenize(command: &str) -> Option<Vec<Token>> {
    let mut chars = command.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(ch) = chars.next() {
        let separator = match ch {
            ' ' | '\t' => continue,
            '\n' | ';' => Separator::Next,
            '(' => Separator::Open,
            ')' => Separator::Close,
            '|' => {
                if chars.next_if_eq(&'|').is_some() {
                    Separator::Or
                } else {
                    Separator::Pipe
                }
            }
            '&' if chars.next_if_eq(&'&').is_some() => Separator::And,
            '<' | '>' | '&' => return None,
            _ => {
                if ch == '2' && take_stderr_redirect(&mut chars)? {
                    tokens.push(Token::StderrRedirect);
                    continue;
                }
                let mut word = Word {
                    text: String::new(),
                    quoted: false,
                    unquoted_glob: false,
                };
                append(ch, &mut chars, &mut word)?;
                while let Some(next) = chars.next_if(|c| !boundary(*c)) {
                    append(next, &mut chars, &mut word)?;
                }
                tokens.push(Token::Word(word));
                continue;
            }
        };
        tokens.push(Token::Separator(separator));
    }
    Some(tokens)
}

fn boundary(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | ';' | '(' | ')' | '|' | '&' | '<')
}

fn take_stderr_redirect(chars: &mut Peekable<Chars<'_>>) -> Option<bool> {
    let mut probe = chars.clone();
    if !">/dev/null".chars().all(|ch| probe.next() == Some(ch)) {
        return Some(false);
    }
    if probe.peek().is_some_and(|ch| !boundary(*ch)) {
        return None;
    }
    *chars = probe;
    Some(true)
}

fn append(ch: char, chars: &mut Peekable<Chars<'_>>, word: &mut Word) -> Option<()> {
    if matches!(ch, '\'' | '"') {
        word.quoted = true;
        return quoted(chars, ch, &mut word.text);
    }
    if ch == '*' {
        word.unquoted_glob = true;
        word.text.push(ch);
        return Some(());
    }
    if ch.is_ascii_alphanumeric() || "_./:=+@%,-".contains(ch) {
        word.text.push(ch);
        return Some(());
    }
    None
}

fn quoted(chars: &mut Peekable<Chars<'_>>, quote: char, word: &mut String) -> Option<()> {
    while let Some(ch) = chars.next() {
        if ch == quote {
            return Some(());
        }
        if quote == '"' {
            match ch {
                '$' | '`' => return None,
                '\\' => {
                    let next = chars.next()?;
                    if matches!(next, '$' | '`') || unsafe_char(next) {
                        return None;
                    }
                    match next {
                        '"' | '\\' => word.push(next),
                        _ => {
                            word.push('\\');
                            word.push(next);
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }
        if unsafe_char(ch) {
            return None;
        }
        word.push(ch);
    }
    None
}

fn safe_grep_glob_flag(word: &str) -> bool {
    let Some(pattern) = word
        .strip_prefix("--include=")
        .or_else(|| word.strip_prefix("--exclude="))
        .or_else(|| word.strip_prefix("--exclude-dir="))
    else {
        return false;
    };
    !pattern.is_empty()
        && !pattern.contains('/')
        && !pattern.contains("..")
        && pattern
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-*+".contains(&b))
}

// Check each existing component, including every match of an active wildcard.
// Missing literal tails cannot currently name a file. Never follow a link or
// let a wildcard introduce a switch. Bound both depth and directory scans.
fn checked_path(root: &Path, cwd: &Path, text: &str, expand: bool, budget: &mut usize) -> Option<()> {
    let path = cwd.join(text);
    let relative = path.strip_prefix(root).ok()?;
    let mut dirs = vec![root.to_owned()];
    for part in relative.components() {
        let Component::Normal(name) = part else { return None };
        let pattern = name.to_str()?;
        let mut next = vec![];
        for parent in dirs {
            *budget = budget.checked_sub(1)?;
            if expand && pattern.contains('*') {
                match parent.read_dir() {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => return None,
                    Ok(entries) => {
                        for entry in entries {
                            *budget = budget.checked_sub(1)?;
                            let entry = entry.ok()?;
                            let name = entry.file_name();
                            let name = name.to_str()?;
                            if (!name.starts_with('.') || pattern.starts_with('.'))
                                && crate::connected_opencode::execution::glob(pattern, name)
                            {
                                next.push(entry.path());
                            }
                        }
                    }
                }
            } else {
                next.push(parent.join(name));
            }
        }
        for path in &next {
            let name = path.file_name()?.to_str()?.to_ascii_lowercase();
            if name.starts_with('.') && !name.bytes().all(|b| b == b'.')
                || name.ends_with(".pem")
                || name.ends_with(".key")
                || matches!(
                    name.as_str(),
                    "id_rsa" | "id_ed25519" | "credentials" | "credentials.json"
                )
            {
                return None;
            }
            match path.symlink_metadata() {
                Ok(m) if m.is_file() || m.is_dir() => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                _ => return None,
            }
        }
        dirs = next;
    }
    Some(())
}

fn operands(head: &str, args: &[&Word], root: &Path, cwd: &Path) -> Option<()> {
    let mut budget = 4096usize;
    let mut literal = false;
    for (i, word) in args.iter().enumerate() {
        let arg = word.text.as_str();
        // In this exact form the quoted regexp cannot be a path operand.
        // stat() on long expressions otherwise fails with ENAMETOOLONG.
        if head == "rg" && i == 1 && args[0].text == "-n" && word.quoted
            && !word.unquoted_glob && !arg.starts_with('-') && !arg.contains('/')
        {
            continue;
        }
        if arg == "--" && head != "find" {
            // Only treat this as a terminator where no option can consume it.
            literal = i == 0 || (head == "grep" && i == 1 && !args[0].text.starts_with('-'));
            continue;
        }
        if !literal
            && head == "grep"
            && ["--include=", "--exclude=", "--exclude-dir="]
                .iter()
                .any(|p| arg.starts_with(p))
        {
            if !safe_grep_glob_flag(arg) {
                return None;
            }
            // Shell expansion of the *entire* option could change its value.
            if word.unquoted_glob {
                for entry in cwd.read_dir().ok()? {
                    budget = budget.checked_sub(1)?;
                    if crate::connected_opencode::execution::glob(arg, entry.ok()?.file_name().to_str()?) {
                        return None;
                    }
                }
            }
            continue;
        }
        if word.unquoted_glob
            && (!matches!(
                head,
                "cat" | "head" | "tail" | "ls" | "wc" | "grep" | "rg" | "sort" | "sed" | "echo" | "find"
            ) || arg.starts_with('/')
                || arg.contains("**")
                || word.quoted
                || !literal && (arg.starts_with('-') || !arg.split_once('*')?.0.contains('/')))
        {
            return None;
        }
        if !literal && arg.starts_with('-') && (arg.contains('/') || arg.contains("..")) {
            return None;
        }
        checked_path(root, cwd, arg, word.unquoted_glob, &mut budget)?;
    }
    Some(())
}

fn bidi_override(ch: char) -> bool {
    matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn unsafe_char(ch: char) -> bool {
    ch.is_control() || bidi_override(ch)
}

fn configured_rtk(rtk: Option<&Path>) -> Option<&str> {
    let path = rtk?;
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    let text = path.to_str()?;
    (!text.is_empty() && !text.chars().any(unsafe_char)).then_some(text)
}

fn classify_segment(
    words: &[&Word],
    root: &Path,
    cwd: &mut PathBuf,
    rtk: Option<&str>,
    in_pipeline: bool,
    allow_cd: bool,
    separator: Separator,
) -> Option<Option<String>> {
    let [first, rest @ ..] = words else {
        return None;
    };
    if first.unquoted_glob {
        return None;
    }
    let (head, args) = if first.text == "time" && !first.quoted {
        if in_pipeline {
            return None;
        }
        let [next, next_args @ ..] = rest else {
            return None;
        };
        if next.unquoted_glob || next.text.starts_with('-') || matches!(next.text.as_str(), "time" | "cd") {
            return None;
        }
        (next, next_args)
    } else {
        (first, rest)
    };
    let (head, args) = if let Some(rtk_path) = rtk
        && head.text == rtk_path
    {
        let [wrapped, wrapped_args @ ..] = args else {
            return None;
        };
        if wrapped.unquoted_glob || !RTK_SUPPORTED.contains(&wrapped.text.as_str()) {
            return None;
        }
        (wrapped, wrapped_args)
    } else {
        (head, args)
    };
    let head = head.text.as_str();
    let argv: Vec<&str> = args.iter().map(|w| w.text.as_str()).collect();
    let argv = argv.as_slice();
    if head == "git" {
        if args.iter().any(|w| w.unquoted_glob) {
            return None;
        }
        return git_safe(argv, root, cwd);
    }
    if bash::visible_protected_git(&argv.join(" "), root, cwd) {
        return None;
    }
    operands(head, args, root, cwd)?;
    let safe = match head {
        "cd" => {
            let [dir] = argv else { return None };
            if !allow_cd
                || in_pipeline
                || dir.starts_with('-')
                || dir.is_empty()
                || !matches!(separator, Separator::And | Separator::End | Separator::Next)
                || !dir.starts_with(['.', '/']) && std::env::var_os("CDPATH").is_some()
            {
                return None;
            }
            let next = bash::resolve_within(root, cwd, dir)?;
            if matches!(separator, Separator::Next) && next != *cwd {
                return None;
            }
            *cwd = next;
            true
        }
        "cargo" => return cargo_safe(argv).map(Some),
        "bun" => return bun_safe(argv).map(Some),
        "date" => matches!(argv, [] | ["-u" | "--utc"]),
        "du" => argv.iter().all(|arg| !arg.starts_with('-') || matches!(*arg, "--" | "-s" | "-h" | "-sh" | "-hs")),
        "pgrep" => argv.split_last().is_some_and(|(pattern, flags)| {
            !pattern.starts_with('-') && flags.iter().all(|flag| {
                flag.strip_prefix('-').is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b"aflxc".contains(&b)))
            })
        }),
        "rg" => rg_safe(
            argv,
            std::env::var_os("RIPGREP_CONFIG_PATH").is_some_and(|v| !v.is_empty()),
        ),
        "grep" => argv.iter().all(|a| {
            !a.starts_with('-')
                || safe_grep_glob_flag(a)
                || matches!(
                    *a,
                    "--" | "--line-number"
                        | "--ignore-case"
                        | "--recursive"
                        | "--fixed-strings"
                        | "--extended-regexp"
                )
                || a[1..].bytes().all(|b| b"niroFlvEHhscwxaABCmPeq0123456789".contains(&b))
        }),
        "sed" => sed_safe(argv),
        "find" => find_safe(argv),
        "sort" => sort_safe(argv),
        "uniq" => uniq_safe(argv),
        "tail" => tail_safe(argv),
        "printf" => printf_safe(argv),
        "wc" => !argv
            .iter()
            .any(|a| a.starts_with("--") && *a != "--" && *a != "--lines"),
        "ls" => !argv
            .iter()
            .any(|a| a.starts_with('-') && (a.contains('L') || a.starts_with("--d"))),
        "cat" | "head" | "pwd" | "echo" | "true" | "nl" => true,
        _ => false,
    };
    safe.then_some(None)
}

fn git_safe(args: &[&str], root: &Path, cwd: &Path) -> Option<Option<String>> {
    let mut i = 0;
    let mut effective_cwd = cwd.to_path_buf();
    while let Some(arg) = args.get(i) {
        match *arg {
            "-C" => {
                let dir = args.get(i + 1)?;
                effective_cwd = bash::resolve_within(root, &effective_cwd, dir)?;
                checked_path(root, root, effective_cwd.to_str()?, false, &mut 4096)?;
                i += 2;
            }
            "--no-pager" => {
                i += 1;
            }
            flag if flag.starts_with('-') => return None,
            _ => break,
        }
    }
    let [sub, rest @ ..] = &args[i..] else {
        return None;
    };
    let mut budget = 4096;
    for arg in rest {
        if let Some((_, path)) = arg.split_once(':')
            && !arg.starts_with('-')
        {
            checked_path(root, &effective_cwd, path, false, &mut budget)?;
        }
        checked_path(root, &effective_cwd, arg, false, &mut budget)?;
    }
    let safe = match *sub {
        "grep" => {
            !rest.is_empty()
                && rest
                    .iter()
                    .all(|arg| !arg.starts_with('-') || matches!(*arg, "-n" | "-i" | "-F" | "-l" | "-w" | "--"))
        }
        "status" => git_status_flags_safe(rest),
        "diff" => git_diff_flags_safe(rest),
        "log" | "show" => git_log_flags_safe(rest),
        "rev-parse" => return git_rev_parse_flags_safe(rest).then_some(None),
        "branch" => {
            matches!(
                rest,
                [] | ["--show-current"] | ["-a"] | ["-r"] | ["--all"] | ["--remotes"]
            ) || matches!(rest, ["--list" | "-l", patterns @ ..] if patterns.iter().all(|arg| !arg.starts_with('-')))
        }
        _ => false,
    };
    safe.then(|| Some("git.inspect".into()))
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn safe_diff_long_flag(arg: &str) -> bool {
    matches!(
        arg,
        "--stat"
            | "--numstat"
            | "--shortstat"
            | "--summary"
            | "--name-only"
            | "--name-status"
            | "--compact-summary"
            | "--check"
            | "--patch"
            | "--no-patch"
            | "--patch-with-stat"
            | "--patch-with-raw"
            | "--raw"
            | "--cached"
            | "--staged"
            | "--word-diff"
            | "--color"
            | "--no-color"
            | "--no-ext-diff"
            | "--no-textconv"
            | "--no-renames"
            | "--renames"
            | "--no-prefix"
            | "--full-index"
            | "--relative"
            | "--abbrev"
            | "--no-abbrev"
            | "--ignore-all-space"
            | "--ignore-space-change"
            | "--ignore-space-at-eol"
            | "--ignore-blank-lines"
            | "--minimal"
            | "--patience"
            | "--histogram"
            | "--exit-code"
            | "--quiet"
            | "--binary"
            | "--text"
            | "--find-renames"
            | "--find-copies"
            | "--cumulative"
            | "--dirstat"
            | "--no-indent-heuristic"
            | "--indent-heuristic"
            | "--function-context"
    ) || arg.strip_prefix("--unified=").is_some_and(is_digits)
        || arg.strip_prefix("--abbrev=").is_some_and(is_digits)
        || arg
            .strip_prefix("--color=")
            .is_some_and(|v| matches!(v, "never" | "always" | "auto"))
        || arg
            .strip_prefix("--word-diff=")
            .is_some_and(|v| matches!(v, "color" | "plain" | "porcelain" | "none"))
        || arg
            .strip_prefix("--diff-algorithm=")
            .is_some_and(|v| matches!(v, "myers" | "minimal" | "patience" | "histogram"))
        || arg
            .strip_prefix("--diff-filter=")
            .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b"ACDMRTUXB*acdmrtuxb".contains(&b)))
        || arg
            .strip_prefix("--ignore-submodules=")
            .is_some_and(|v| matches!(v, "none" | "untracked" | "dirty" | "all"))
        || arg
            .strip_prefix("--submodule=")
            .is_some_and(|v| matches!(v, "short" | "log" | "diff"))
        || arg
            .strip_prefix("--stat=")
            .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b','))
        || arg
            .strip_prefix("--find-renames=")
            .or_else(|| arg.strip_prefix("--find-copies="))
            .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'%'))
}

/// Returns `Some(true)` to break (consumed rest of cluster), `Some(false)` to continue,
/// or `None` to reject the flag.
fn safe_diff_short_flag(ch: char, tail: &str, expect_digits: &mut bool) -> Option<bool> {
    match ch {
        'p' | 'u' | 's' | 'w' | 'b' | 'a' | 'z' | 'R' | 'c' => Some(false),
        'U' => {
            if tail.is_empty() {
                *expect_digits = true;
            } else if !is_digits(tail) {
                return None;
            }
            Some(true)
        }
        'M' | 'C' | 'B' => {
            if !tail.is_empty() && !tail.bytes().all(|b| b.is_ascii_digit() || b == b'%') {
                return None;
            }
            Some(true)
        }
        _ => None,
    }
}

fn git_diff_flags_safe(rest: &[&str]) -> bool {
    let mut expect_digits = false;
    for arg in rest {
        if expect_digits {
            if !is_digits(arg) {
                return false;
            }
            expect_digits = false;
            continue;
        }
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            if !safe_diff_long_flag(arg) {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                match safe_diff_short_flag(ch, chars.as_str(), &mut expect_digits) {
                    Some(true) => break,
                    Some(false) => {}
                    None => return false,
                }
            }
        }
    }
    !expect_digits
}

fn git_log_flags_safe(rest: &[&str]) -> bool {
    let mut expect_digits = false;
    for arg in rest {
        if expect_digits {
            if !is_digits(arg) {
                return false;
            }
            expect_digits = false;
            continue;
        }
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            let ok = safe_diff_long_flag(arg)
                || matches!(
                    *arg,
                    "--oneline"
                        | "--graph"
                        | "--decorate"
                        | "--no-decorate"
                        | "--all"
                        | "--first-parent"
                        | "--merges"
                        | "--no-merges"
                        | "--reverse"
                        | "--abbrev-commit"
                        | "--no-abbrev-commit"
                        | "--topo-order"
                        | "--date-order"
                        | "--author-date-order"
                        | "--follow"
                        | "--no-notes"
                        | "--fixed-strings"
                        | "--regexp-ignore-case"
                        | "--extended-regexp"
                )
                || arg.strip_prefix("--max-count=").is_some_and(is_digits)
                || arg.strip_prefix("--skip=").is_some_and(is_digits)
                || arg
                    .strip_prefix("--decorate=")
                    .is_some_and(|v| matches!(v, "short" | "full" | "auto" | "no"))
                || [
                    "--format=",
                    "--pretty=",
                    "--since=",
                    "--after=",
                    "--until=",
                    "--before=",
                    "--author=",
                    "--committer=",
                    "--grep=",
                    "--date=",
                ]
                .iter()
                .any(|prefix| arg.starts_with(prefix));
            if !ok {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            if is_digits(&arg[1..]) {
                continue;
            }
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                match ch {
                    'i' | 'E' | 'F' => {}
                    'n' => {
                        let tail = chars.as_str();
                        if tail.is_empty() {
                            expect_digits = true;
                        } else if !is_digits(tail) {
                            return false;
                        }
                        break;
                    }
                    _ => match safe_diff_short_flag(ch, chars.as_str(), &mut expect_digits) {
                        Some(true) => break,
                        Some(false) => {}
                        None => return false,
                    },
                }
            }
        }
    }
    !expect_digits
}

fn git_status_flags_safe(rest: &[&str]) -> bool {
    for arg in rest {
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            let ok = matches!(
                *arg,
                "--short"
                    | "--long"
                    | "--branch"
                    | "--porcelain"
                    | "--porcelain=v1"
                    | "--porcelain=v2"
                    | "--show-stash"
                    | "--verbose"
                    | "--ignored"
                    | "--no-column"
                    | "--untracked-files"
                    | "--untracked-files=no"
                    | "--untracked-files=normal"
                    | "--untracked-files=all"
                    | "--ignore-submodules"
            ) || arg
                .strip_prefix("--ignore-submodules=")
                .is_some_and(|v| matches!(v, "none" | "untracked" | "dirty" | "all"));
            if !ok {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                match ch {
                    's' | 'b' | 'z' | 'v' => {}
                    'u' => {
                        let tail = chars.as_str();
                        if !tail.is_empty() && !matches!(tail, "no" | "normal" | "all") {
                            return false;
                        }
                        break;
                    }
                    _ => return false,
                }
            }
        }
    }
    true
}

fn git_rev_parse_flags_safe(rest: &[&str]) -> bool {
    for arg in rest {
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            let ok = matches!(
                *arg,
                "--show-toplevel"
                    | "--show-prefix"
                    | "--show-cdup"
                    | "--show-superproject-working-tree"
                    | "--git-dir"
                    | "--git-common-dir"
                    | "--absolute-git-dir"
                    | "--is-inside-work-tree"
                    | "--is-inside-git-dir"
                    | "--is-bare-repository"
                    | "--abbrev-ref"
                    | "--short"
                    | "--verify"
                    | "--quiet"
                    | "--symbolic"
                    | "--symbolic-full-name"
                    | "--all"
                    | "--branches"
                    | "--tags"
                    | "--remotes"
            ) || arg.strip_prefix("--short=").is_some_and(is_digits);
            if !ok {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 && *arg != "-q" {
            return false;
        }
    }
    true
}

fn cargo_safe(args: &[&str]) -> Option<String> {
    let [sub, rest @ ..] = args else {
        return None;
    };
    if !matches!(*sub, "test" | "check" | "build" | "clippy") {
        return None;
    }
    for arg in rest {
        if *arg == "--" {
            break;
        }
        if CARGO_DENIED_PREFIXES.iter().any(|prefix| arg.starts_with(prefix))
            || arg.starts_with("-Z")
            || arg.starts_with("-C")
            || arg.starts_with("-c")
        {
            return None;
        }
        if *sub == "clippy" && matches!(*arg, "--fix" | "--allow-dirty" | "--allow-staged" | "--allow-no-vcs") {
            return None;
        }
    }
    Some(format!("cargo.{sub}"))
}

fn bun_safe(args: &[&str]) -> Option<String> {
    match args {
        ["run", script @ ("typecheck" | "build")] => Some(format!("bun.{script}")),
        ["test", rest @ ..] => {
            for arg in rest {
                if *arg == "--" {
                    break;
                }
                if BUN_DENIED_PREFIXES.iter().any(|prefix| arg.starts_with(prefix))
                    || arg.starts_with("-c")
                    || arg.starts_with("-r")
                    || arg.starts_with("-o")
                {
                    return None;
                }
            }
            Some("bun.test".to_string())
        }
        _ => None,
    }
}

fn rg_safe(args: &[&str], configured: bool) -> bool {
    if configured && args.first() != Some(&"--no-config") {
        return false;
    }
    if args.iter().any(|a| {
        a.starts_with("--ignore-file")
            || a.starts_with("--file")
            || a.starts_with("--follow")
            || a.starts_with('-') && !a.starts_with("--") && a.contains(['L', 'f'])
    }) {
        return false;
    }
    // A value-taking option such as --regexp can consume "--". Inspect
    // every argument so that a later helper option cannot be hidden.
    let mut expect_value = false;
    for arg in args {
        expect_value = false;
        if arg.starts_with("--") {
            if matches!(*arg, "--pre" | "--pre-glob" | "--hostname-bin" | "--search-zip")
                || arg.starts_with("--pre=")
                || arg.starts_with("--pre-glob=")
                || arg.starts_with("--hostname-bin=")
                || arg.starts_with("--search-zip=")
            {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                if ch == 'z' {
                    return false;
                }
                if matches!(
                    ch,
                    'A' | 'B' | 'C' | 'd' | 'e' | 'E' | 'f' | 'g' | 'j' | 'm' | 'M' | 'r' | 't' | 'T'
                ) {
                    expect_value = chars.as_str().is_empty();
                    break;
                }
            }
        }
    }
    !expect_value
}

fn sed_safe(args: &[&str]) -> bool {
    matches!(args, ["-n", script, files @ ..]
        if bash::print_range(script) && files.iter().all(|file| !file.starts_with('-')))
}

fn find_safe(args: &[&str]) -> bool {
    !args
        .iter()
        .any(|arg| FIND_DENIED.contains(arg) || matches!(*arg, "-L" | "-H" | "-follow" | "-files0-from"))
}

fn sort_safe(args: &[&str]) -> bool {
    let mut expect_value = false;
    for arg in args {
        if expect_value {
            expect_value = false;
            continue;
        }
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            // Unknown long options may consume "--" and expose a later -o.
            if !matches!(
                *arg,
                "--reverse"
                    | "--numeric-sort"
                    | "--unique"
                    | "--stable"
                    | "--version-sort"
                    | "--human-numeric-sort"
                    | "--ignore-case"
            ) {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                if matches!(ch, 'o' | 'T') {
                    return false;
                }
                if matches!(ch, 'k' | 't' | 'S') {
                    expect_value = chars.as_str().is_empty();
                    break;
                }
            }
        }
    }
    !expect_value
}

fn uniq_safe(args: &[&str]) -> bool {
    let mut expect_value = false;
    let mut after_double_dash = false;
    let mut positional = 0usize;
    for arg in args {
        if expect_value {
            expect_value = false;
            continue;
        }
        if !after_double_dash && *arg == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && arg.starts_with("--") {
            if matches!(*arg, "--skip-fields" | "--skip-chars" | "--check-chars") {
                expect_value = true;
            }
            continue;
        }
        if !after_double_dash && arg.starts_with('-') && arg.len() > 1 {
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                if matches!(ch, 'f' | 's' | 'w') {
                    expect_value = chars.as_str().is_empty();
                    break;
                }
            }
            continue;
        }
        positional += 1;
        if positional > 1 {
            return false;
        }
    }
    !expect_value
}

fn tail_safe(args: &[&str]) -> bool {
    let mut expect_value = false;
    for arg in args {
        if expect_value {
            expect_value = false;
            continue;
        }
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            if *arg == "--follow" || arg.starts_with("--follow=") {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                if matches!(ch, 'f' | 'F') {
                    return false;
                }
                if matches!(ch, 'n' | 'c') {
                    expect_value = chars.as_str().is_empty();
                    break;
                }
            }
        }
    }
    !expect_value
}

fn printf_safe(args: &[&str]) -> bool {
    for arg in args {
        if *arg == "--" {
            break;
        }
        if arg.starts_with("-v") {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{effects, classify, Effect};
    use std::{collections::BTreeSet, path::Path};

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn fixture() -> (tempfile::TempDir, tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sub = root.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
        (root, outside, sub)
    }

    #[test]
    fn diagnostic_inspection_commands() {
        let (dir, _, _) = fixture();
        let root = dir.path();
        let mut failures = vec![];
        for (id, cmd) in [
            (5, r#"rg -n "fn (grant_sources|grant_source|reuse_permission|session_grant|bind_permission|bind_opencode_shell|permission_current|reconsider_permission|reconsider_pending_for_session|revoke_session_grants|permission_scope|set_trust|trusted_project|session_grant|same_scope)|pub\(crate\) fn (grant_sources|grant_source|reuse_permission|session_grant|bind_permission|bind_opencode_shell|permission_current|reconsider_permission|revoke_session_grants)" crates/host/src/permission_policy.rs"#),
            (51, r#"rg -n "fn (captured_corpus_extracts_bounded_effects|rejects_unsafe_or_ambiguous_commands|relay_effects_are_role_bounded|enforces_project_cwd_and_git_c_boundaries|relay_inspection_chains|unwraps_only_configured_absolute_rtk)" crates/host/src/permission_bounds/opencode.rs; rg -n "fn (ordinary_catalog_execution|opencode_cancelled_allow_once|delivered_scope_survives|selected_scope_persists|intrinsic_dispatch|scope_retry_payload|delivered_scope|opencode_shell_family|opencode_shell_rejects|session_delegation|member_shell_identity|trusted_member_native_reads)" crates/host/src/connected_opencode/composed_tests.rs crates/host/src/permission_policy.rs crates/host/src/session_contract.rs crates/host/src/connected_opencode/execution.rs crates/host/src/connected_opencode/runtime.rs"#),
            (33, "pgrep -af 'cargo|rustc' | head -20; ls -la target/debug/deck2 2>/dev/null; ls target/debug/deps 2>/dev/null | grep -c '^deck2-' ; date"),
            (35, "ls -lt target/debug/deps/deck2-* 2>/dev/null | head -8; ls -ld target/debug/incremental/deck2-* 2>/dev/null | head; du -sh target/debug 2>/dev/null"),
        ] {
            let effect = classify(cmd, root, root, None, true);
            if effect != Effect::Intrinsic {
                failures.push((id, effect));
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
        for cmd in ["date -s now", "date -f input", "date --set=now", "date --file=input",
            "date -r input", "du --files0-from=list", "du /outside", "du ../outside", "du -L escape",
            "rg --pre sh pattern", "pgrep -F file", "pgrep -az foo", "pgrep --unknown foo"] {
            assert!(matches!(classify(cmd, root, root, None, true), Effect::Fresh { .. }), "{cmd}");
        }
    }

    // The full chain has one effect. A path escape, unsafe helper or build in
    // a read-only role must invalidate any otherwise reusable subset.
    #[test]
    fn relay_effects_are_role_bounded() {
        let (dir, outside, _) = fixture();
        let root = dir.path();
        std::fs::create_dir_all(root.join("crates/host/src")).unwrap();
        std::fs::write(root.join("crates/host/src/store.rs"), "").unwrap();
        for cmd in ["head crates/host/src/*.rs", "grep -i -A 40 foo crates/host/src/store*.rs | head",
            "grep -rn foo --include=*.rs crates | head", "grep foo --include=*.md docs",
            "cat ./*.rs", "grep foo -- *.md", "echo =====; git rev-parse HEAD", "cd .; ls",
            "find . -name '*.rs' 2>/dev/null"] {
            assert_eq!(classify(cmd, root, root, None, true), Effect::Intrinsic, "{cmd}");
        }
        for (cmd, expected) in [
            ("git status && git log && git branch --show-current", &["git.inspect"][..]),
            ("cargo test | tail", &["cargo.test"]),
            ("git status && cargo test", &["cargo.test", "git.inspect"]),
        ] {
            assert_eq!(classify(cmd, root, root, None, false), Effect::Consent { capabilities: set(expected) });
            if cmd.contains("cargo") {
                assert!(matches!(classify(cmd, root, root, None, true), Effect::Fresh { .. }));
            }
        }
        for command in ["cargo test", "cargo check", "cargo build", "cargo clippy", "bun test", "bun run build", "bun run typecheck"] {
            assert!(matches!(classify(command, root, root, None, true), Effect::Fresh { .. }));
        }
        assert!(matches!(classify("", root, root, None, false), Effect::Blocked { .. }));
        assert!(!super::rg_safe(&["foo"], true));
        assert!(!super::rg_safe(&["-e", "--no-config", "foo"], true));
        assert!(super::rg_safe(&["--no-config", "foo"], true));
        std::fs::write(root.join("--include=accidental.rs"), "").unwrap();
        assert!(matches!(classify("grep foo --include=*.rs", root, root, None, true), Effect::Fresh { .. }));
        #[cfg(unix)] {
            std::os::unix::fs::symlink(outside.path(), root.join("crates/host/src/store2.rs")).unwrap();
            for cmd in ["head crates/host/src/*.rs", "cd crates && cat host/src/store*.rs", "cat escape/file"] {
                assert!(matches!(classify(cmd, root, root, None, false), Effect::Fresh { .. }));
            }
        }
    }

    #[test]
    fn relay_inspection_chains() {
        let (dir, _, _) = fixture();
        let root = dir.path();
        for (command, expected) in [
            ("git log --oneline -5 && git status --porcelain", &["git.inspect"][..]),
            ("git show -s --format=full HEAD && grep -rn foo --include=*.rs --include=*.md docs | head", &["git.inspect"]),
            ("git diff | head", &["git.inspect"]),
            ("rg foo | head", &[]),
            ("rg foo | sed -n 1,3p | head", &[]),
            ("git -C ROOT log --oneline -5 && git -C ROOT status --porcelain && git -C ROOT diff --stat", &["git.inspect"]),
            ("git grep -n foo", &["git.inspect"]),
            ("git -C ROOT diff", &["git.inspect"]),
            ("cd ROOT && ls", &[]),
            ("cd ROOT && grep foo f | head | wc -l", &[]),
            ("cd ROOT && sed -n 1p f", &[]),
            ("cd ROOT && echo ==== && sed -n 1p f", &[]),
            ("cd ROOT && head -100 tmp/opencode-permissions-verification.md 2>/dev/null; echo ====; head -60 tmp/opencode-startup-verification.md 2>/dev/null", &[]),
            ("rg foo | grep bar | head", &[]),
            ("ls | sed -n 1p || true", &[]),
        ] {
            let command = command.replace("ROOT", root.to_str().unwrap());
            assert_eq!(effects(&command, root, root, None), Some(set(expected)), "{command}");
        }
    }

    // Protects: captured OpenCode 2.4.4 read-only shell shapes normalize to sorted
    // effects with quoted regex, pipelines, sequences and range-print sed.
    #[test]
    fn captured_corpus_extracts_bounded_effects() {
        let (root, _outside, _sub) = fixture();
        let root = root.path();
        for (command, expected) in [
            (r#"find crates -maxdepth 3 -type f -name '*.rs' | head -100 && echo "---" && wc -l crates/host/src/*.rs | sort -n | tail -30"#,
                &[][..]),
            (r#"ls crates/host/src | head -50; echo ---; grep -rn "CREATE TABLE" crates/host/src | head -60"#,
                &[][..]),
            ("git show --stat 8b65a1d1 | head -80", &["git.inspect"][..]),
            (r#"grep -rn "..." crates/host/src --include='*.rs' | grep -v '_test.rs' | head -100"#,
                &[][..]),
            (r#"grep -rn "..." file1 file2 2>/dev/null | head -80"#, &[][..]),
            ("sed -n '1,140p' file; echo '---'; cat file | head -200", &[][..]),
            ("rg -n \"A|B\" file | head -160", &[][..]),
            ("rg -n \"A|B\" file | head -120", &[][..]),
            ("rg -n 'foo\\|bar' file", &[][..]),
            (r#"grep -n "Foo\|Bar\b\|\.x" file | head -100"#, &[][..]),
            (
                r#"grep -rn "A\|B" src --include=*.tsx --include=*.ts | head -40"#,
                &[][..],
            ),
            (
                r#"grep -rn "A\|B" src --exclude=*.min.js --exclude-dir=node_modules*"#,
                &[][..],
            ),
            (
                r#"rg -n "A|B" frontend/src/*.test.ts* docs/*.md | head -160"#,
                &[][..],
            ),
            ("cat file 2>/dev/null | head -60", &[][..]),
            (
                r#"time bun test test.ts -t "A|B" 2>/dev/null | head -30"#,
                &["bun.test"][..],
            ),
            ("ls docs/*.md", &[][..]),
            ("cat ./docs/*.md", &[][..]),
            ("wc -l crates/*/src/*.rs", &[][..]),
            ("sed -n 1,20p docs/*.md", &[][..]),
            ("find docs/*.md", &[][..]),
            ("sort docs/*.txt", &[][..]),
            ("tail -n 20 docs/*.log", &[][..]),
            ("echo docs/*.md", &[][..]),
            ("ls 2>/dev/null", &[][..]),
            ("ls 2>/dev/null && cat f 2>/dev/null", &[][..]),
            ("ls 2>/dev/null\n", &[][..]),
            ("ls 2>/dev/null;", &[][..]),
            (r#"echo "a\"b""#, &[][..]),
            (r#"echo "a\\b""#, &[][..]),
            (r#"echo "a\\"; ls"#, &[][..]),
            (r#"echo "a\"; ls""#, &[][..]),
            (r#"rg -n "a\nb" file"#, &[][..]),
            ("time ls", &[][..]),
            ("time bun test test.ts", &["bun.test"][..]),
            ("time git status --short | head -20", &["git.inspect"][..]),
            ("time ls && time cat f", &[][..]),
            (r#"echo "time""#, &[][..]),
            (r#"rg "time" file"#, &[][..]),
            ("bun run build", &["bun.build"][..]),
            ("bun run typecheck", &["bun.typecheck"][..]),
            ("rg -g '*.zip' foo", &[][..]),
            ("rg -gz foo", &[][..]),
            ("grep -rn --include='*.tsx' | head -40", &[][..]),
            ("grep -n -A25 | head -100", &[][..]),
            ("sed -n 1,45p f", &[][..]),
            ("sed -n 620,680p f", &[][..]),
            ("sed -n '120,$p' f", &[][..]),
            (
                "sed -n 1,45p f ; echo --- ; ls ; cat f | head -60",
                &[][..],
            ),
            ("nl -ba | sed -n 1,45p", &[][..]),
            ("git diff --stat", &["git.inspect"][..]),
            ("git diff -p", &["git.inspect"][..]),
            ("git diff -pU3", &["git.inspect"][..]),
            ("git diff -w --no-ext-diff --no-textconv --stat", &["git.inspect"][..]),
            ("git status --short | head -40", &["git.inspect"][..]),
            ("git status -sb", &["git.inspect"][..]),
            ("git --no-pager diff --stat", &["git.inspect"][..]),
            ("git log --format=%H -n 5", &["git.inspect"][..]),
            ("git log -pn 5", &["git.inspect"][..]),
            ("git show --stat HEAD", &["git.inspect"][..]),
            ("git rev-parse --show-toplevel", &[][..]),
            ("git branch --list", &["git.inspect"][..]),
            ("git diff -- --output=file.patch", &["git.inspect"][..]),
            ("cargo test -p deck2 --lib native::", &["cargo.test"][..]),
            ("cargo test -- --nocapture", &["cargo.test"][..]),
            ("cargo check --locked", &["cargo.check"][..]),
            ("cargo build --release", &["cargo.build"][..]),
            ("cargo clippy --all-targets", &["cargo.clippy"][..]),
            ("bun test src/permission-selection.test.tsx", &["bun.test"][..]),
            ("find . -name '*.rs'", &[][..]),
            ("sort -k1,2 -t: f", &[][..]),
            ("sort -k 1 -u f", &[][..]),
            ("sort -- -o", &[][..]),
            ("uniq -c in.txt", &[][..]),
            ("uniq -f 1 in.txt", &[][..]),
            ("tail -n 20 f", &[][..]),
            ("printf '%s\\n' hi", &[][..]),
            ("printf -- -v", &[][..]),
            ("git status\n", &["git.inspect"][..]),
        ] {
            assert_eq!(effects(command, root, root, None), Some(set(expected)), "{command}");
        }
    }

    // Protects: cwd, cd and git -C must remain inside the canonical project root.
    #[test]
    fn enforces_project_cwd_and_git_c_boundaries() {
        let (root, outside, sub) = fixture();
        let root = root.path();
        assert_eq!(
            effects("git -C . status", root, root, None),
            Some(set(&["git.inspect"]))
        );
        assert_eq!(
            effects("git -C sub diff --stat", root, root, None),
            Some(set(&["git.inspect"]))
        );
        assert_eq!(
            effects("git -C .. status", root, &sub, None),
            Some(set(&["git.inspect"]))
        );
        assert_eq!(
            effects("cd sub", root, root, None),
            Some(set(&[]))
        );
        assert_eq!(
            effects("cd sub && git diff --stat", root, root, None),
            Some(set(&["git.inspect"]))
        );
        assert_eq!(
            effects("cd sub && git -C .. diff --stat", root, root, None),
            Some(set(&["git.inspect"]))
        );
        assert_eq!(
            effects("cd sub && git status --short | head -40", root, root, None),
            Some(set(&["git.inspect"]))
        );
        assert_eq!(
            effects("cd sub && ls && git -C .. status", root, root, None),
            Some(set(&["git.inspect"]))
        );
        assert_eq!(
            effects("cd sub && git -C .. diff --stat | head -20", root, root, None),
            Some(set(&["git.inspect"]))
        );
        for command in [
            "git -C .. status",
            "git -C /etc status",
            "git -Csub status",
            "cd .. && ls",
            "cd sub && git -C ../.. diff --stat",
            "cd sub | ls",
            "cd sub || ls",
            "cd sub ; ls",
            "ls | cd sub",
            "true || cd sub && git -C .. status",
            "false && cd sub && git -C .. status",
            "ls && cd sub && git -C .. status",
            "ls ; cd sub && git -C .. status",
            "cd sub && ls || git -C .. status",
            "cd sub && git status || ls",
            "cd sub && true || git -C .. status",
            "cd sub && ls ; git -C .. status",
            "cd sub && ls\ngit -C .. status",
            "cd sub && ls && cd sub && git -C .. status",
            "cd sub && git status | head || ls",
            "cd sub && ls ;",
            "cd -",
            "cd",
        ] {
            assert_eq!(effects(command, root, root, None), None, "{command}");
        }
        assert_eq!(effects("git -C ../.. status", root, &sub, None), None);
        assert_eq!(effects("ls", root, outside.path(), None), None);
        #[cfg(unix)]
        {
            assert_eq!(effects("cd escape && ls", root, root, None), None);
            assert_eq!(effects("git -C escape status", root, root, None), None);
        }
    }

    // Protects: RTK unwrapping admits only the exact configured absolute executable
    // and only supported wrapped commands without nested unwrapping.
    #[test]
    fn unwraps_only_configured_absolute_rtk() {
        let (root, _outside, _sub) = fixture();
        let root = root.path();
        let rtk = Path::new("/opt/deck/bin/rtk");
        assert_eq!(
            effects(
                "/opt/deck/bin/rtk git status --short | head -40",
                root,
                root,
                Some(rtk),
            ),
            Some(set(&["git.inspect"]))
        );
        assert_eq!(
            effects("/opt/deck/bin/rtk cargo test -p deck2", root, root, Some(rtk)),
            Some(set(&["cargo.test"]))
        );
        assert_eq!(
            effects("time /opt/deck/bin/rtk bun test test.ts", root, root, Some(rtk)),
            Some(set(&["bun.test"]))
        );
        assert_eq!(
            effects("/opt/deck/bin/rtk bun run typecheck", root, root, Some(rtk)),
            Some(set(&["bun.typecheck"]))
        );
        for command in [
            "rtk git status",
            "/other/bin/rtk git status",
            "/opt/deck/bin/rtk /opt/deck/bin/rtk git status",
            "/opt/deck/bin/rtk time bun test",
            "time /opt/deck/bin/rtk time bun test",
            "/opt/deck/bin/rtk* git status",
            "/opt/deck/bin/rtk sh -c id",
            "/opt/deck/bin/rtk proxy git status",
            "/opt/deck/bin/rtk find . -delete",
            "/opt/deck/bin/rtk rg --pre=sh foo",
            "/opt/deck/bin/rtk git diff --output=x",
            "/opt/deck/bin/rtk cargo clippy --fix",
            "/opt/deck/bin/rtk git branch -D foo",
        ] {
            assert_eq!(effects(command, root, root, Some(rtk)), None, "{command}");
        }
        assert_eq!(
            effects("/opt/deck/bin/rtk git status", root, root, None),
            None
        );
        assert_eq!(
            effects("rtk git status", root, root, Some(Path::new("rtk"))),
            None
        );
        assert_eq!(
            effects(
                "/opt/../bin/rtk git status",
                root,
                root,
                Some(Path::new("/opt/../bin/rtk")),
            ),
            None
        );
    }

    // Protects: interpreters, wrappers, implicit execution, redirections,
    // substitutions, protected Git, malformed syntax and mutating flags fail closed.
    #[test]
    fn rejects_unsafe_or_ambiguous_commands() {
        let (root, _outside, _sub) = fixture();
        let root = root.path();
        for command in [
            "diff -ru a b",
            "diff --brief a b",
            "ls 2>&1",
            "ls 2>/dev/null; cat f 2>&1",
            "time bun run typecheck 2>&1 | head -20",
            "git blame -L 1,10 file.rs",
            "git ls-files",
            "git describe --tags --always",
            "git tag --list",
            "git stash list",
            "git stash list -n 5",
            "git stash show -p",
            "echo x > file", "git branch -M foo", "git branch -f foo", "git branch foo",
            "git branch --set-upstream-to=origin/main", "git push --force", "git restore f",
            "git rebase -i HEAD", "grep foo ../.env", "grep foo /*", "grep *", "head .env",
            "find -- *", "git show HEAD:.env", "cat .git/config", "head f 2>err", "grep -f/etc/passwd x", "find . -follow",
            "cat ~/file", "source scripts/env.sh", "for i in a; do echo x; done",
            "git status && cargo test 2>&1", "git status && echo $PATH", "git status && sed -i x",
            "grep x file 2>file",
            "sed -n '1,140w file' src",
            "sed -n '1,140e' src",
            "diff -l a b",
            "diff -ul a b",
            "diff --paginate a b",
            "diff --pag a b",
            "",
            "   ",
            "ls\0",
            "echo \"a\nb\"",
            "echo \"a\\\nbar\"",
            "echo \"a\x1b\"",
            "echo \"a\\\\\x1b\"",
            "echo \"a\u{202e}b\"",
            "echo \"a\\\\\u{202e}b\"",
            r#"echo "foo\\$HOME""#,
            r#"echo "foo\\\"$HOME""#,
            r#"echo "foo\\$(id)""#,
            r#"echo "foo\$HOME""#,
            r#"echo "foo\`id`""#,
            r#"echo "foo\\\`id\`""#,
            r#"echo "foo\""#,
            r#"echo "foo\"#,
            r#"echo foo\;ls"#,
            "ls > out",
            "ls >> out",
            "echo foo2>/dev/null",
            "cat 12>/dev/null",
            r#"cat "foo"2>/dev/null"#,
            "cat file 2>/dev/nullx",
            "cat file 2>/dev/null>out",
            "cat file 2>&10",
            "cat file 2>&1foo",
            "cat file 2>&1>out",
            "cat file 2> /dev/null",
            r#"cat file 2>"/dev/null""#,
            r#"cat file 2>&"1""#,
            "cat file 1>/dev/null",
            "cat file >/dev/null",
            "cat file &>/dev/null",
            "cat file 2>&2",
            "cat file 1>&2",
            "cat file 2>&-",
            "2>/dev/null",
            "2>&1",
            "2>/dev/null ls",
            "cat 2>/dev/null file",
            "ls 2>/dev/null 2>&1",
            "ls 2>/dev/null |",
            "ls ; 2>/dev/null",
            "*",
            "l*",
            "c*t f",
            "time* ls",
            "cat *.md",
            "cat a*.ts",
            "rg -n foo *.md",
            "grep -n foo *.ts",
            "ls *.ts",
            "find . -name *.rs",
            "sed -n 1,5p *.md",
            "sort *.txt",
            "tail *.log",
            "echo *.md",
            "cat /*.md",
            "cat /etc/*.conf",
            "cat ../*.md",
            "cat docs/../*.md",
            "cat .*/a",
            "rg -n foo --pre=*.sh",
            "rg -n foo --include=*.ts",
            "grep -n foo --include=foo/*.ts",
            "grep -n foo --include=../x",
            "grep -n foo --include=",
            "uniq -c docs/*.txt",
            "printf docs/*.txt",
            "cd docs/* && ls",
            "git -C docs/* status",
            "git diff docs/*.rs",
            "bun test docs/*.test.ts",
            "cargo test docs/*.rs",
            "tr a docs/*.txt",
            "time",
            "time -p ls",
            "time -- ls",
            "time time ls",
            r#""time" ls"#,
            "'time' ls",
            r#"t"i"me ls"#,
            "ls | time head",
            "time cd sub && ls",
            "time sh -c id",
            "time /bin/ls",
            "TIME ls",
            "bun run typecheck --project other.json",
            "bun run typecheck --watch",
            "bun run typecheck extra",
            "bun run typecheck2",
            "bun run build extra",
            "bun run lint",
            "bun typecheck",
            "bun --cwd /tmp run typecheck",
            "bun --preload ./x.js run typecheck",
            "bun -c x run typecheck",
            "cat < f",
            "cat <<EOF\nhi\nEOF",
            "cat <<<hi",
            "echo $(id)",
            "echo \"$HOME\"",
            "echo `id`",
            "echo $PATH",
            "ls &",
            "(ls)",
            "FOO=bar ls",
            "/bin/ls",
            "ls |",
            "ls &&",
            "ls ||",
            "; ls",
            "ls ; ; cat f",
            "rg --regexp -- --pre=sh foo",
            "rg --regexp -- -z foo",
            "rg --pre=sh foo",
            "rg --pre sh foo",
            "rg --pre-glob='*.rs' foo",
            "rg --hostname-bin=sh foo",
            "rg -z foo",
            "rg -nz foo",
            "rg --search-zip foo",
            "rg -n \"git reset\" file",
            // The shared protected-Git guard requires review on a second
            // protected token, including the literal stash selector.
            "git stash show -p 'stash@{0}'",
            "sed -i 1d f",
            "sed -n 120,$p f",
            "sed -n 1e/bin/sh f",
            "sed -n 1,45w out f",
            "sed -n 1,45p -e q f",
            "sed -n '1,45p' -i f",
            "find . -exec sh -c id ;",
            "find . -execdir id +",
            "find . -ok id ;",
            "find . -okdir id ;",
            "find . -delete",
            "find . -fprint out",
            "find . -fprint0 out",
            "find . -fprintf out p",
            "find . -fls out",
            "sort --files0-from -- -o out",
            "git grep --open-files-in-pager foo",
            "git grep -Osh foo",
            "sort -o out f",
            "sort -oout f",
            "sort -no out f",
            "sort --output=out f",
            "sort --out=out f",
            "sort --compress-program=sh f",
            "sort --comp=sh f",
            "sort -T /tmp f",
            "sort --temporary-directory=/tmp f",
            "uniq in.txt out.txt",
            "uniq -c in.txt out.txt",
            "tail -f f",
            "tail --follow=name f",
            "printf -v X hi",
            "git -c core.pager=sh diff",
            "git -p diff",
            "git -P diff",
            "git -pC sub diff",
            "git --paginate diff",
            "git --pag diff",
            "git --pa diff",
            "git --config-env=a=b status",
            "git --git-dir=/tmp/g status",
            "git --work-tree=/tmp/w status",
            "git --exec-path=/tmp status",
            "git diff --ext-diff",
            "git diff --ext",
            "git diff --ex",
            "git diff --output=a.patch",
            "git diff --out=a.patch",
            "git diff --ou=a.patch",
            "git diff --no-index /a /b",
            "git diff --no-pager --stat",
            "git diff -O/etc/passwd",
            "git diff -pO/etc/passwd",
            "git diff -pP",
            "git diff -U --ext-diff",
            "git diff -Ufoo",
            "git diff --order-file=/etc/passwd",
            "git show --textconv HEAD:a",
            "git show --tex HEAD:a",
            "git show --te HEAD:a",
            "git log --pager=sh",
            "git log --pag=sh",
            "git log --pa=sh",
            "git log --open-files-in-pager=sh",
            "git log --open",
            "git log --op",
            "git log -n --pager=sh",
            "git log -pnO/etc/passwd",
            "git log --show-signature",
            "git blame -L --ext-diff f",
            "git blame --contents /etc/passwd f",
            "git blame -S /etc/passwd f",
            "git status --porcelain=v3",
            "git ls-files -X /etc/passwd",
            "git describe --unknown",
            "git rev-parse --sq-quote",
            "git stash show --ext-diff",
            "git stash show --ou=a.patch",
            "git stash show -pO/etc/passwd",
            "git stash list --pager=sh",
            "git-status",
            "git reset --hard",
            "git checkout -- f",
            "git branch -D x",
            "git tag -d v1",
            "git stash",
            "git stash drop",
            "git worktree list",
            "git add src/a.rs",
            "git commit -m msg",
            "git fetch",
            "cargo clippy --fix",
            "cargo test --manifest-path ../other/Cargo.toml",
            "cargo build --target-dir /tmp/t",
            "cargo test --config x=y",
            "cargo -Z unstable-options test",
            "cargo run",
            "bun test --preload ./x.js",
            "bun test --config=./bunfig.toml",
            "bun test --cwd /tmp",
            "bun run dev",
            "bash -c ls",
            "sh -c ls",
            "python3 -c 1",
            "node -e 1",
            "perl -e 1",
            "ruby -e 1",
            "awk '{print}' f",
            "env ls",
            "xargs ls",
            "sudo ls",
            "eval ls",
            "exec ls",
            "source f",
            "alias a=b",
            "open -a Terminal",
            "launchctl list",
            "osascript s",
            "sandbox-exec -n no-network ls",
            "rm f",
            "mv a b",
            "cp a b",
            "tee out",
            "git diff --stat && rm -rf /",
        ] {
            assert_eq!(effects(command, root, root, None), None, "{command}");
        }
    }
}
