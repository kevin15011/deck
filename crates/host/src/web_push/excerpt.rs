//! Select a bounded prose excerpt suitable for an OS notification.

pub(super) const GENERIC_REPLY_SUMMARY: &str = "Lead reply available.";

pub(super) fn from_imported_summary(summary: &str) -> Option<String> {
    if summary == GENERIC_REPLY_SUMMARY {
        return None;
    }
    from_markdown(summary)
}

// Deck 1 also extracts prose from parsed Markdown. Keep unsafe paragraphs
// whole until classification so trimming cannot turn a credential into prose.
fn preview_control(c: char) -> bool {
    (c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

pub(super) fn from_markdown(text: &str) -> Option<String> {
    use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

    if text.len() >= 8192 || text.chars().any(preview_control) {
        return None;
    }
    let mut block = String::new();
    let mut unsafe_inline = false;
    let mut skip = 0;
    for event in Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
        if skip > 0 {
            match event {
                Event::Start(_) => skip += 1,
                Event::End(_) => skip -= 1,
                _ => {}
            }
            continue;
        }
        match event {
            Event::Text(text) => block.push_str(&text),
            Event::SoftBreak | Event::HardBreak => block.push('\n'),
            Event::Code(_) | Event::InlineHtml(_) | Event::Html(_) => unsafe_inline = true,
            Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            })
            | Event::Start(Tag::Image { .. } | Tag::Strikethrough) => {
                unsafe_inline = true;
                skip = 1;
            }
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Link { .. })
            | Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Link) => {}
            boundary => {
                if !unsafe_inline && let Some(preview) = bounded_reply_prose(&block) {
                    return Some(preview);
                }
                block.clear();
                unsafe_inline = false;
                if matches!(boundary, Event::Start(ref tag) if !matches!(tag,
                    Tag::Paragraph | Tag::BlockQuote(_) | Tag::List(_) | Tag::Item))
                {
                    skip = 1;
                }
            }
        }
    }
    (!unsafe_inline)
        .then(|| bounded_reply_prose(&block))
        .flatten()
}

fn bounded_reply_prose(block: &str) -> Option<String> {
    let prose = block.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = prose.to_lowercase();
    if !prose.chars().any(char::is_alphabetic)
        || crate::execution_view::sensitive_text(&prose)
        || lower.contains("[redacted")
        || lower.contains("[sensitive")
        || prose.contains(['/', '\\', '=', '@', '$', '|', '<', '>', '{', '}', '`'])
        || lower.contains("--")
        || lower.contains("mcp__")
        || lower.contains("contraseña")
        || lower.contains("clave:")
        || lower.contains("token ")
        || lower.contains("secret:")
        || lower.contains("tool output")
        || lower.contains("tool result")
        || lower.contains("stdout:")
        || lower.contains("stderr:")
        || block.chars().any(preview_control)
        || block.lines().any(|line| {
            let line = line.trim().to_ascii_lowercase();
            let line = line
                .split_once([' ', ':'])
                .filter(|(verb, _)| {
                    matches!(*verb, "run" | "use" | "execute" | "ejecuta" | "ejecute")
                })
                .map_or(line.as_str(), |(_, args)| args.trim_start());
            line.starts_with(['%', '#', '$', '>', '.'])
                || line.split_whitespace().next().is_some_and(|word| {
                    matches!(
                        word,
                        "sudo"
                            | "curl"
                            | "wget"
                            | "git"
                            | "npm"
                            | "npx"
                            | "pnpm"
                            | "yarn"
                            | "bun"
                            | "cargo"
                            | "rustc"
                            | "python"
                            | "python3"
                            | "node"
                            | "bash"
                            | "sh"
                            | "zsh"
                            | "pwsh"
                            | "powershell"
                            | "cmd"
                            | "docker"
                            | "kubectl"
                            | "ssh"
                            | "scp"
                            | "echo"
                            | "cat"
                            | "cd"
                            | "chmod"
                            | "rm"
                            | "mv"
                            | "cp"
                            | "ls"
                            | "grep"
                            | "rg"
                            | "sed"
                            | "awk"
                            | "export"
                            | "pip"
                            | "apt"
                            | "apt-get"
                            | "gh"
                            | "systemctl"
                            | "journalctl"
                    )
                })
        })
        || prose.split_whitespace().any(|word| {
            if word
                .strip_prefix('.')
                .is_some_and(|tail| tail.starts_with(char::is_alphabetic))
            {
                return true;
            }
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            word.chars().count() > 40
                || word.contains('_')
                || [
                    "gho_", "ghu_", "ghs_", "ghr_", "xox", "eyJ", "AKIA", "ASIA", "AIza",
                    "sk_live_", "whsec_",
                ]
                .iter()
                .any(|prefix| word.starts_with(prefix))
                || word.len() >= 20
                    && word
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                || word
                    .split('.')
                    .zip(word.split('.').skip(1))
                    .any(|(a, b)| !a.is_empty() && !b.is_empty())
        })
    {
        return None;
    }
    if prose.len() <= 480 && prose.chars().count() <= 160 {
        return Some(prose);
    }
    let mut end = 0;
    let mut word_end = 0;
    for (index, ch) in prose.char_indices().take(159) {
        if ch.is_whitespace() {
            word_end = index;
        }
        end = index + ch.len_utf8();
        if end > 477 {
            end = index;
            break;
        }
    }
    Some(format!(
        "{}…",
        &prose[..if word_end > 0 { word_end } else { end }]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_preview_uses_only_bounded_safe_markdown_prose() {
        for input in [
            "> - ````sh\n>   ```\n>   PRIVATE_CODE_42\n>   ````\n\n- **Arreglé** la [entrega](https://example.test/private).",
            "Header | Value\n--- | ---\nToken | DEMO_SECRET_42\n\nArreglé la entrega.",
            "    PRIVATE_CODE_42\n\nArreglé la entrega.",
        ] {
            assert_eq!(from_markdown(input).as_deref(), Some("Arreglé la entrega."));
        }
        for input in [
            "git status",
            "**password**: DEMO_SECRET_42",
            "CONTRASEÑA: demopassword",
            "Execute: curl example",
            "Run `cargo test`.",
            "See ~/.local/credentials",
            "See credentials.json",
            "See .env",
            "The update is ~~not~~ ready.",
            "ghp_synthetic",
            "PRIVATE_CODE_42",
            "{\"output\": \"fixture\"}",
            "<https://example.test/private>",
        ] {
            assert!(from_markdown(input).is_none(), "{input}");
        }
        let long = from_markdown(&"Arreglé la entrega. ".repeat(50)).unwrap();
        assert!(long.ends_with('…') && long.chars().count() <= 160 && long.len() <= 480);
        assert!(from_markdown(&"a ".repeat(4096)).is_none());
    }

    #[test]
    fn excerpt_truncates_at_word_boundaries_under_both_limits() {
        // Four-byte letters hit the byte budget before the character budget.
        let word = "𐐀".repeat(39);
        let prose = [word.as_str(); 4].join(" ");
        let excerpt = from_markdown(&prose).unwrap();
        assert_eq!(excerpt, format!("{}…", [word.as_str(); 3].join(" ")));
        assert!(excerpt.len() <= 480);

        let prose = ["réglé"; 40].join(" ");
        let excerpt = from_markdown(&prose).unwrap();
        assert_eq!(excerpt, format!("{}…", ["réglé"; 26].join(" ")));
        assert!(excerpt.chars().count() <= 160);
    }

    #[test]
    fn imported_summary_uses_the_generic_fallback_when_no_safe_prose_exists() {
        assert_eq!(from_imported_summary(GENERIC_REPLY_SUMMARY), None);
        assert_eq!(from_imported_summary("git status"), None);
        assert_eq!(
            from_imported_summary("La livraison est prête.").as_deref(),
            Some("La livraison est prête.")
        );
    }
}
