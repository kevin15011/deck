//! Literal command-family parser for OpenCode `opencode_shell` consent.
//! Fails closed on any ambiguity, shell expansion, redirection, wrapper,
//! interpreter, helper execution, config override, or protected Git action.
use super::bash::{self, Separator};
use std::{
    collections::BTreeSet,
    iter::Peekable,
    path::{Component, Path, PathBuf},
    str::Chars,
};

const MAX_COMMAND_BYTES: usize = 16_384;

const STANDALONE_READ_TOOLS: &[&str] = &[
    "basename",
    "cat",
    "cksum",
    "cmp",
    "comm",
    "cut",
    "dirname",
    "du",
    "df",
    "echo",
    "expand",
    "false",
    "fold",
    "grep",
    "egrep",
    "fgrep",
    "head",
    "id",
    "ls",
    "md5sum",
    "nl",
    "paste",
    "pwd",
    "readlink",
    "realpath",
    "rev",
    "sha1sum",
    "sha256sum",
    "shasum",
    "stat",
    "tac",
    "tr",
    "true",
    "unexpand",
    "wc",
    "whoami",
    "uname",
];

const RTK_SUPPORTED: &[&str] = &[
    "bun", "cargo", "cat", "diff", "find", "git", "grep", "head", "ls", "rg", "tail", "wc",
];

const FIND_DENIED: &[&str] = &[
    "-exec",
    "-execdir",
    "-ok",
    "-okdir",
    "-delete",
    "-fprint",
    "-fprint0",
    "-fprintf",
    "-fls",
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

pub(super) fn families(
    command: &str,
    root: &Path,
    cwd: &Path,
    rtk: Option<&Path>,
) -> Option<BTreeSet<String>> {
    if command.trim().is_empty()
        || command.len() > MAX_COMMAND_BYTES
        || command.chars().any(|c| {
            (c.is_control() && !matches!(c, '\t' | '\n')) || bidi_override(c)
        })
    {
        return None;
    }
    let canonical_root = std::fs::canonicalize(root).ok()?;
    let mut current_cwd = std::fs::canonicalize(cwd).ok()?;
    if !canonical_root.is_dir()
        || !current_cwd.is_dir()
        || !current_cwd.starts_with(&canonical_root)
    {
        return None;
    }
    if bash::visible_protected_git(command, &canonical_root, &current_cwd) {
        return None;
    }
    let rtk_path = configured_rtk(rtk);
    let tokens = tokenize(command.trim())?;
    let mut out = BTreeSet::new();
    let mut words: Vec<&Word> = Vec::new();
    let mut saw_stderr_redirect = false;
    let mut in_pipeline = false;
    let mut trailing_terminator = false;
    let mut allow_cd = true;
    let mut saw_leading_cd = false;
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
        if saw_leading_cd && !matches!(separator, Separator::And | Separator::Pipe | Separator::End)
        {
            return None;
        }
        if words.is_empty() {
            return (!saw_stderr_redirect
                && trailing_terminator
                && matches!(separator, Separator::End))
            .then_some(out);
        }
        let family = classify_segment(
            &words,
            &canonical_root,
            &mut current_cwd,
            rtk_path,
            in_pipeline,
            allow_cd,
            separator,
        )?;
        if family == "cd" {
            saw_leading_cd = true;
        }
        allow_cd = false;
        out.insert(family);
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
    for suffix in [">/dev/null", ">&1"] {
        let mut probe = chars.clone();
        if suffix.chars().all(|expected| probe.next() == Some(expected)) {
            return if probe.peek().is_some_and(|ch| !boundary(*ch)) {
                None
            } else {
                *chars = probe;
                Some(true)
            };
        }
    }
    Some(false)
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

fn safe_path_glob(word: &str) -> bool {
    let Some(first_glob) = word.find('*') else {
        return false;
    };
    let prefix = &word[..first_glob];
    !prefix.starts_with('-')
        && !prefix.starts_with('/')
        && prefix.contains('/')
        && !word.split('/').any(|c| c == "..")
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

fn args_globs_safe(head: &str, args: &[&Word]) -> bool {
    if matches!(head, "grep" | "egrep" | "fgrep") {
        return args.iter().all(|w| {
            if ["--include=", "--exclude=", "--exclude-dir="]
                .iter()
                .any(|prefix| w.text.starts_with(prefix))
            {
                safe_grep_glob_flag(&w.text)
            } else {
                !w.unquoted_glob || safe_path_glob(&w.text)
            }
        });
    }
    if !args.iter().any(|w| w.unquoted_glob) {
        return true;
    }
    if matches!(head, "rg" | "sed" | "find" | "sort" | "tail")
        || (STANDALONE_READ_TOOLS.contains(&head) && head != "tr")
    {
        return args
            .iter()
            .filter(|w| w.unquoted_glob)
            .all(|w| safe_path_glob(&w.text));
    }
    false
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
) -> Option<String> {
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
        if next.unquoted_glob
            || next.text.starts_with('-')
            || matches!(next.text.as_str(), "time" | "cd")
        {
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
    if !args_globs_safe(head.text.as_str(), args) {
        return None;
    }
    let argv: Vec<&str> = args.iter().map(|w| w.text.as_str()).collect();
    classify_allowed(
        head.text.as_str(),
        &argv,
        root,
        cwd,
        in_pipeline,
        allow_cd,
        separator,
    )
}

fn classify_allowed(
    head: &str,
    args: &[&str],
    root: &Path,
    cwd: &mut PathBuf,
    in_pipeline: bool,
    allow_cd: bool,
    separator: Separator,
) -> Option<String> {
    if head.is_empty()
        || bash::is_git_helper(head)
        || !head
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return None;
    }
    match head {
        "cd" => {
            if !allow_cd || in_pipeline || !matches!(separator, Separator::And | Separator::End) {
                return None;
            }
            let [dir] = args else {
                return None;
            };
            if dir.starts_with('-') {
                return None;
            }
            *cwd = bash::resolve_within(root, cwd, dir)?;
            Some("cd".to_string())
        }
        "git" => git_safe(args, root, cwd),
        "diff" => plain_diff_safe(args).then(|| "diff".to_string()),
        "cargo" => cargo_safe(args),
        "bun" => bun_safe(args),
        "rg" => rg_safe(args).then(|| "rg".to_string()),
        "sed" => sed_safe(args).then(|| "sed".to_string()),
        "find" => find_safe(args).then(|| "find".to_string()),
        "sort" => sort_safe(args).then(|| "sort".to_string()),
        "uniq" => uniq_safe(args).then(|| "uniq".to_string()),
        "tail" => tail_safe(args).then(|| "tail".to_string()),
        "printf" => printf_safe(args).then(|| "printf".to_string()),
        _ if STANDALONE_READ_TOOLS.contains(&head) => Some(head.to_string()),
        _ => None,
    }
}

// GNU diff can invoke a pager via -l, including clustered and abbreviated forms.
fn plain_diff_safe(args: &[&str]) -> bool {
    args.iter().take_while(|arg| **arg != "--").all(|arg| {
        !arg.starts_with('-')
            || matches!(*arg, "-" | "--brief" | "--unified" | "--recursive" | "--context"
                | "--ignore-case" | "--ignore-space-change" | "--ignore-all-space"
                | "--ignore-blank-lines" | "--new-file" | "--text" | "--color=never")
            || arg[1..].bytes().all(|b| b"abBcdiNpqrsuwy".contains(&b))
    })
}

fn git_safe(args: &[&str], root: &Path, cwd: &Path) -> Option<String> {
    let mut i = 0;
    let mut effective_cwd = cwd.to_path_buf();
    while let Some(arg) = args.get(i) {
        match *arg {
            "-C" => {
                let dir = args.get(i + 1)?;
                effective_cwd = bash::resolve_within(root, &effective_cwd, dir)?;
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
    match *sub {
        "status" => git_status_flags_safe(rest).then(|| "git status".to_string()),
        "diff" => git_diff_flags_safe(rest).then(|| "git diff".to_string()),
        "log" => git_log_flags_safe(rest).then(|| "git log".to_string()),
        "show" => git_log_flags_safe(rest).then(|| "git show".to_string()),
        "blame" => git_blame_flags_safe(rest).then(|| "git blame".to_string()),
        "ls-files" => git_ls_files_flags_safe(rest).then(|| "git ls-files".to_string()),
        "rev-parse" => git_rev_parse_flags_safe(rest).then(|| "git rev-parse".to_string()),
        "describe" => git_describe_flags_safe(rest).then(|| "git describe".to_string()),
        "branch" | "tag" => {
            let listing = rest.is_empty()
                || matches!(rest.first(), Some(&("--list" | "-l")))
                    && rest[1..].iter().all(|arg| !arg.starts_with('-'));
            listing.then(|| format!("git {sub}"))
        }
        "stash" => match rest {
            ["list", tail @ ..] if git_log_flags_safe(tail) => Some("git stash list".to_string()),
            ["show", tail @ ..] if git_diff_flags_safe(tail) => Some("git stash show".to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn safe_blame_range(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b',' | b'+' | b'-' | b'$'))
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
        || arg.strip_prefix("--diff-filter=").is_some_and(|v| {
            !v.is_empty() && v.bytes().all(|b| b"ACDMRTUXB*acdmrtuxb".contains(&b))
        })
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

fn git_blame_flags_safe(rest: &[&str]) -> bool {
    let mut expect_range = false;
    for arg in rest {
        if expect_range {
            if !safe_blame_range(arg) {
                return false;
            }
            expect_range = false;
            continue;
        }
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            let ok = matches!(
                *arg,
                "--porcelain"
                    | "--line-porcelain"
                    | "--incremental"
                    | "--show-name"
                    | "--show-number"
                    | "--show-email"
                    | "--show-stats"
                    | "--minimal"
                    | "--no-progress"
                    | "--abbrev"
            ) || arg.strip_prefix("--abbrev=").is_some_and(is_digits)
                || arg.starts_with("--date=");
            if !ok {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            let mut chars = arg[1..].chars();
            while let Some(ch) = chars.next() {
                match ch {
                    'l' | 't' | 'n' | 's' | 'e' | 'f' | 'w' | 'p' => {}
                    'L' => {
                        let tail = chars.as_str();
                        if tail.is_empty() {
                            expect_range = true;
                        } else if !safe_blame_range(tail) {
                            return false;
                        }
                        break;
                    }
                    _ => return false,
                }
            }
        }
    }
    !expect_range
}

fn git_ls_files_flags_safe(rest: &[&str]) -> bool {
    for arg in rest {
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            let ok = matches!(
                *arg,
                "--cached"
                    | "--deleted"
                    | "--modified"
                    | "--others"
                    | "--ignored"
                    | "--stage"
                    | "--unmerged"
                    | "--killed"
                    | "--exclude-standard"
                    | "--full-name"
                    | "--error-unmatch"
                    | "--directory"
                    | "--no-empty-directory"
                    | "--eol"
                    | "--deduplicate"
                    | "--recurse-submodules"
                    | "--abbrev"
            ) || arg.strip_prefix("--abbrev=").is_some_and(is_digits);
            if !ok {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            if !arg[1..]
                .chars()
                .all(|ch| matches!(ch, 'c' | 'd' | 'm' | 'o' | 'i' | 's' | 'u' | 'k' | 't' | 'v' | 'z'))
            {
                return false;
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

fn git_describe_flags_safe(rest: &[&str]) -> bool {
    for arg in rest {
        if *arg == "--" {
            break;
        }
        if arg.starts_with("--") {
            let ok = matches!(
                *arg,
                "--tags"
                    | "--all"
                    | "--long"
                    | "--abbrev"
                    | "--always"
                    | "--first-parent"
                    | "--contains"
                    | "--dirty"
                    | "--broken"
                    | "--exact-match"
            ) || arg.strip_prefix("--abbrev=").is_some_and(is_digits)
                || arg.strip_prefix("--candidates=").is_some_and(is_digits)
                || arg.starts_with("--match=")
                || arg.starts_with("--exclude=")
                || arg.starts_with("--dirty=");
            if !ok {
                return false;
            }
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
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
        if *sub == "clippy"
            && matches!(
                *arg,
                "--fix" | "--allow-dirty" | "--allow-staged" | "--allow-no-vcs"
            )
        {
            return None;
        }
    }
    Some(format!("cargo {sub}"))
}

fn bun_safe(args: &[&str]) -> Option<String> {
    match args {
        ["run", "typecheck"] => Some("bun typecheck".to_string()),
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
            Some("bun test".to_string())
        }
        _ => None,
    }
}

fn rg_safe(args: &[&str]) -> bool {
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
            if matches!(
                *arg,
                "--pre" | "--pre-glob" | "--hostname-bin" | "--search-zip"
            ) || arg.starts_with("--pre=")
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
                    'A' | 'B' | 'C' | 'd' | 'e' | 'E' | 'f' | 'g' | 'j' | 'm' | 'M' | 'r' | 't'
                        | 'T'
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
    !args.iter().any(|arg| FIND_DENIED.contains(arg))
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
            if arg.starts_with("--o") || arg.starts_with("--co") || arg.starts_with("--te") {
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
    use super::families;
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

    // Protects: captured OpenCode 2.4.4 read-only shell shapes normalize to sorted
    // command families with quoted regex, pipelines, sequences and range-print sed.
    #[test]
    fn captured_corpus_extracts_bounded_families() {
        let (root, _outside, _sub) = fixture();
        let root = root.path();
        for (command, expected) in [
            ("diff -ru a b", &["diff"][..]),
            ("diff --brief a b", &["diff"][..]),
            ("rg -n \"A|B\" file | head -160", &["head", "rg"][..]),
            ("rg -n \"A|B\" file | head -120", &["head", "rg"][..]),
            ("rg -n 'foo\\|bar' file", &["rg"][..]),
            (r#"grep -n "Foo\|Bar\b\|\.x" file | head -100"#, &["grep", "head"][..]),
            (
                r#"grep -rn "A\|B" src --include=*.tsx --include=*.ts | head -40"#,
                &["grep", "head"][..],
            ),
            (
                r#"grep -rn "A\|B" src --exclude=*.min.js --exclude-dir=node_modules*"#,
                &["grep"][..],
            ),
            (
                r#"rg -n "A|B" frontend/src/*.test.ts* docs/*.md | head -160"#,
                &["head", "rg"][..],
            ),
            ("cat file 2>/dev/null | head -60", &["cat", "head"][..]),
            (
                r#"time bun test test.ts -t "A|B" 2>&1 | head -30"#,
                &["bun test", "head"][..],
            ),
            ("ls docs/*.md", &["ls"][..]),
            ("cat ./docs/*.md", &["cat"][..]),
            ("wc -l crates/*/src/*.rs", &["wc"][..]),
            ("sed -n 1,20p docs/*.md", &["sed"][..]),
            ("find docs/*.md", &["find"][..]),
            ("sort docs/*.txt", &["sort"][..]),
            ("tail -n 20 docs/*.log", &["tail"][..]),
            ("echo docs/*.md", &["echo"][..]),
            ("ls 2>/dev/null", &["ls"][..]),
            ("ls 2>&1", &["ls"][..]),
            ("ls 2>/dev/null; cat f 2>&1", &["cat", "ls"][..]),
            ("ls 2>/dev/null && cat f 2>/dev/null", &["cat", "ls"][..]),
            ("ls 2>/dev/null\n", &["ls"][..]),
            ("ls 2>/dev/null;", &["ls"][..]),
            (r#"echo "a\"b""#, &["echo"][..]),
            (r#"echo "a\\b""#, &["echo"][..]),
            (r#"echo "a\\"; ls"#, &["echo", "ls"][..]),
            (r#"echo "a\"; ls""#, &["echo"][..]),
            (r#"rg -n "a\nb" file"#, &["rg"][..]),
            ("time ls", &["ls"][..]),
            ("time bun test test.ts", &["bun test"][..]),
            ("time git status --short | head -20", &["git status", "head"][..]),
            ("time ls && time cat f", &["cat", "ls"][..]),
            (r#"echo "time""#, &["echo"][..]),
            (r#"rg "time" file"#, &["rg"][..]),
            ("bun run typecheck", &["bun typecheck"][..]),
            (
                "time bun run typecheck 2>&1 | head -20",
                &["bun typecheck", "head"][..],
            ),
            ("rg -g '*.zip' foo", &["rg"][..]),
            ("rg -gz foo", &["rg"][..]),
            ("grep -rn --include='*.tsx' | head -40", &["grep", "head"][..]),
            ("grep -n -A25 | head -100", &["grep", "head"][..]),
            ("sed -n 1,45p f", &["sed"][..]),
            ("sed -n 620,680p f", &["sed"][..]),
            ("sed -n '120,$p' f", &["sed"][..]),
            (
                "sed -n 1,45p f ; echo --- ; ls ; cat f | head -60",
                &["cat", "echo", "head", "ls", "sed"][..],
            ),
            ("nl -ba | sed -n 1,45p", &["nl", "sed"][..]),
            ("git diff --stat", &["git diff"][..]),
            ("git diff -p", &["git diff"][..]),
            ("git diff -pU3", &["git diff"][..]),
            ("git diff -w --no-ext-diff --no-textconv --stat", &["git diff"][..]),
            ("git status --short | head -40", &["git status", "head"][..]),
            ("git status -sb", &["git status"][..]),
            ("git --no-pager diff --stat", &["git diff"][..]),
            ("git log --format=%H -n 5", &["git log"][..]),
            ("git log -pn 5", &["git log"][..]),
            ("git show --stat HEAD", &["git show"][..]),
            ("git blame -L 1,10 file.rs", &["git blame"][..]),
            ("git ls-files", &["git ls-files"][..]),
            ("git rev-parse --show-toplevel", &["git rev-parse"][..]),
            ("git describe --tags --always", &["git describe"][..]),
            ("git branch --list", &["git branch"][..]),
            ("git tag --list", &["git tag"][..]),
            ("git stash list", &["git stash list"][..]),
            ("git stash list -n 5", &["git stash list"][..]),
            ("git stash show -p", &["git stash show"][..]),
            ("git diff -- --output=file.patch", &["git diff"][..]),
            ("cargo test -p deck2 --lib native::", &["cargo test"][..]),
            ("cargo test -- --nocapture", &["cargo test"][..]),
            ("cargo check --locked", &["cargo check"][..]),
            ("cargo build --release", &["cargo build"][..]),
            ("cargo clippy --all-targets", &["cargo clippy"][..]),
            ("bun test src/permission-selection.test.tsx", &["bun test"][..]),
            ("find . -name '*.rs'", &["find"][..]),
            ("sort -k1,2 -t: f", &["sort"][..]),
            ("sort -k 1 -u f", &["sort"][..]),
            ("sort -- -o", &["sort"][..]),
            ("uniq -c in.txt", &["uniq"][..]),
            ("uniq -f 1 in.txt", &["uniq"][..]),
            ("tail -n 20 f", &["tail"][..]),
            ("printf '%s\\n' hi", &["printf"][..]),
            ("printf -- -v", &["printf"][..]),
            ("git status\n", &["git status"][..]),
        ] {
            assert_eq!(families(command, root, root, None), Some(set(expected)), "{command}");
        }
    }

    // Protects: cwd, cd and git -C must remain inside the canonical project root.
    #[test]
    fn enforces_project_cwd_and_git_c_boundaries() {
        let (root, outside, sub) = fixture();
        let root = root.path();
        assert_eq!(
            families("git -C . status", root, root, None),
            Some(set(&["git status"]))
        );
        assert_eq!(
            families("git -C sub diff --stat", root, root, None),
            Some(set(&["git diff"]))
        );
        assert_eq!(
            families("git -C .. status", root, &sub, None),
            Some(set(&["git status"]))
        );
        assert_eq!(
            families("cd sub", root, root, None),
            Some(set(&["cd"]))
        );
        assert_eq!(
            families("cd sub && git diff --stat", root, root, None),
            Some(set(&["cd", "git diff"]))
        );
        assert_eq!(
            families("cd sub && git -C .. diff --stat", root, root, None),
            Some(set(&["cd", "git diff"]))
        );
        assert_eq!(
            families("cd sub && git status --short | head -40", root, root, None),
            Some(set(&["cd", "git status", "head"]))
        );
        assert_eq!(
            families("cd sub && ls && git -C .. status", root, root, None),
            Some(set(&["cd", "git status", "ls"]))
        );
        assert_eq!(
            families("cd sub && git -C .. diff --stat | head -20", root, root, None),
            Some(set(&["cd", "git diff", "head"]))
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
            assert_eq!(families(command, root, root, None), None, "{command}");
        }
        assert_eq!(families("git -C ../.. status", root, &sub, None), None);
        assert_eq!(families("ls", root, outside.path(), None), None);
        #[cfg(unix)]
        {
            assert_eq!(families("cd escape && ls", root, root, None), None);
            assert_eq!(families("git -C escape status", root, root, None), None);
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
            families(
                "/opt/deck/bin/rtk git status --short | head -40",
                root,
                root,
                Some(rtk),
            ),
            Some(set(&["git status", "head"]))
        );
        assert_eq!(
            families("/opt/deck/bin/rtk cargo test -p deck2", root, root, Some(rtk)),
            Some(set(&["cargo test"]))
        );
        assert_eq!(
            families("time /opt/deck/bin/rtk bun test test.ts", root, root, Some(rtk)),
            Some(set(&["bun test"]))
        );
        assert_eq!(
            families("/opt/deck/bin/rtk bun run typecheck", root, root, Some(rtk)),
            Some(set(&["bun typecheck"]))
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
            "/opt/deck/bin/rtk git branch --list",
        ] {
            assert_eq!(families(command, root, root, Some(rtk)), None, "{command}");
        }
        assert_eq!(
            families("/opt/deck/bin/rtk git status", root, root, None),
            None
        );
        assert_eq!(
            families("rtk git status", root, root, Some(Path::new("rtk"))),
            None
        );
        assert_eq!(
            families(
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
            "bun run build",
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
            assert_eq!(families(command, root, root, None), None, "{command}");
        }
    }
}
