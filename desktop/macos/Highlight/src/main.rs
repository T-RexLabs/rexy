//! One bounded document on stdin. Only UTF-8 byte ranges and theme roles leave this process.
use std::io::{self, Read, Write};
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

const LIMIT: usize = 1 << 20;
const ROLES: &[&str] = &[
    "attribute",
    "comment",
    "constant",
    "constructor",
    "function",
    "keyword",
    "number",
    "operator",
    "property",
    "punctuation",
    "string",
    "tag",
    "type",
    "variable.builtin",
    "boolean",
    "module",
];

fn grammar(ext: &str) -> Option<HighlightConfiguration> {
    use tree_sitter_javascript as js;
    use tree_sitter_typescript as ts;
    let (language, rules) = match ext {
        "ts" | "tsx" | "mts" | "cts" => {
            let jsx = ext == "tsx";
            let lang = if jsx {
                ts::LANGUAGE_TSX
            } else {
                ts::LANGUAGE_TYPESCRIPT
            };
            (
                lang,
                [
                    js::HIGHLIGHT_QUERY,
                    if jsx { js::JSX_HIGHLIGHT_QUERY } else { "" },
                    ts::HIGHLIGHTS_QUERY,
                ]
                .join("\n"),
            )
        }
        "js" | "jsx" | "mjs" | "cjs" => (
            js::LANGUAGE,
            [js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY].join("\n"),
        ),
        "rs" => (
            tree_sitter_rust::LANGUAGE,
            tree_sitter_rust::HIGHLIGHTS_QUERY.into(),
        ),
        "swift" => (
            tree_sitter_swift::LANGUAGE,
            tree_sitter_swift::HIGHLIGHTS_QUERY.into(),
        ),
        "css" => (
            tree_sitter_css::LANGUAGE,
            tree_sitter_css::HIGHLIGHTS_QUERY.into(),
        ),
        "html" | "htm" => (
            tree_sitter_html::LANGUAGE,
            tree_sitter_html::HIGHLIGHTS_QUERY.into(),
        ),
        "py" | "pyi" => (
            tree_sitter_python::LANGUAGE,
            tree_sitter_python::HIGHLIGHTS_QUERY.into(),
        ),
        "go" => (
            tree_sitter_go::LANGUAGE,
            tree_sitter_go::HIGHLIGHTS_QUERY.into(),
        ),
        "json" => (
            tree_sitter_json::LANGUAGE,
            tree_sitter_json::HIGHLIGHTS_QUERY.into(),
        ),
        "bash" | "sh" => (
            tree_sitter_bash::LANGUAGE,
            tree_sitter_bash::HIGHLIGHT_QUERY.into(),
        ),
        _ => return None,
    };
    let mut config = HighlightConfiguration::new(language.into(), ext, &rules, "", "").ok()?;
    config.configure(ROLES);
    Some(config)
}

fn spans(ext: &str, text: &str, mut output: impl Write) -> io::Result<()> {
    let Some(config) = grammar(ext) else {
        return Ok(());
    };
    let mut parser = Highlighter::new();
    let mut stack = Vec::new();
    let mut count = 0;
    let events = parser
        .highlight(&config, text.as_bytes(), None, |_| None)
        .map_err(io::Error::other)?;
    for event in events {
        match event.map_err(io::Error::other)? {
            HighlightEvent::HighlightStart(role) => stack.push(ROLES[role.0]),
            HighlightEvent::HighlightEnd => {
                stack.pop();
            }
            HighlightEvent::Source { start, end } => {
                if let Some(role) = stack.last() {
                    writeln!(output, "{start} {end} {role}")?;
                    count += 1;
                    if count >= 60_000 {
                        break;
                    }
                }
            }
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut text = String::new();
    io::stdin()
        .take(LIMIT as u64 + 1)
        .read_to_string(&mut text)?;
    if text.len() <= LIMIT {
        if let Some(ext) = std::env::args().nth(1) {
            spans(&ext, &text, io::BufWriter::new(io::stdout().lock()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_queries_cover_every_language() {
        for ext in [
            "js", "ts", "tsx", "rs", "swift", "css", "html", "py", "go", "json", "sh",
        ] {
            assert!(grammar(ext).is_some(), "{ext}");
        }
        assert!(grammar("txt").is_none());
    }
    #[test]
    fn outputs_offsets_and_roles_only() {
        let mut output = Vec::new();
        spans("tsx", "const title = <h1>private</h1>;", &mut output).unwrap();
        let data = String::from_utf8(output).unwrap();
        assert!(data.contains("keyword") && data.contains("tag"), "{data}");
        assert!(!data.contains("private") && !data.contains("title"));
    }
}
