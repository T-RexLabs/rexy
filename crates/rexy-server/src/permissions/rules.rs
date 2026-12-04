//! Operator rules that allow, ask about, or deny commands.

use super::scan::{file_name, Simple};
use std::fmt;

/// A command pattern such as `cargo test *` or `npm run test:*`.
///
/// Words match one argument each, and `*` inside a word matches any text in
/// that argument. A `*` word matches any number of arguments, so `git push *`
/// also matches a bare `git push`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    text: String,
    words: Vec<String>,
}

impl Pattern {
    /// Parses a pattern, rejecting one without words.
    ///
    /// # Errors
    /// Returns a message when the pattern is empty or starts with `*`, which
    /// would match every program.
    pub fn parse(text: &str) -> Result<Self, String> {
        let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        match words.first() {
            None => Err("A command rule needs a program, such as \"cargo test *\".".to_owned()),
            Some(program) if program.starts_with('*') => Err(format!(
                "The command rule {text:?} starts with *, so it would match every program."
            )),
            Some(_) => Ok(Self {
                text: words.join(" "),
                words,
            }),
        }
    }

    /// The pattern as the operator wrote it, with spacing normalized.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    fn matches(&self, argv: &[&str]) -> bool {
        words_match(&self.words, argv)
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

/// Command rules from `permissions.commands`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// Commands that run without asking unless a fixed risk check applies.
    pub allow: Vec<Pattern>,
    /// Commands that always ask.
    pub ask: Vec<Pattern>,
    /// Commands that never run.
    pub deny: Vec<Pattern>,
}

impl Rules {
    /// The first deny rule that matches any spelling of the command.
    #[must_use]
    pub fn denied(&self, simple: &Simple) -> Option<&Pattern> {
        first_match(&self.deny, simple)
    }

    /// The first ask rule that matches any spelling of the command.
    #[must_use]
    pub fn asked(&self, simple: &Simple) -> Option<&Pattern> {
        first_match(&self.ask, simple)
    }

    /// The first allow rule that matches the command exactly as written.
    ///
    /// A program written with a path, such as `./cargo`, never matches a rule
    /// for `cargo`, because the path may name a different program.
    #[must_use]
    pub fn allowed(&self, simple: &Simple) -> Option<&Pattern> {
        let argv = words(&simple.argv);
        self.allow.iter().find(|pattern| pattern.matches(&argv))
    }
}

fn first_match<'a>(patterns: &'a [Pattern], simple: &Simple) -> Option<&'a Pattern> {
    let spellings = spellings(&simple.argv);
    patterns
        .iter()
        .find(|pattern| spellings.iter().any(|argv| pattern.matches(argv)))
}

fn words(argv: &[String]) -> Vec<&str> {
    argv.iter().map(String::as_str).collect()
}

/// The command as written, with its program's file name, and for Git without
/// global options, so `/usr/bin/git -C . push` matches `git push *`.
#[must_use]
pub fn spellings(argv: &[String]) -> Vec<Vec<&str>> {
    let mut spellings = vec![words(argv)];
    let Some(program) = argv.first() else {
        return spellings;
    };
    let name = file_name(program);
    let mut named = spellings[0].clone();
    named[0] = name;
    if name == "git" {
        named = git_without_options(&named);
    }
    if named != spellings[0] {
        spellings.push(named);
    }
    spellings
}

/// Git options that take the next argument as their value.
const GIT_VALUE_OPTIONS: [&str; 7] = [
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--config-env",
    "--super-prefix",
];

/// Removes the options between `git` and its subcommand.
#[must_use]
pub fn git_without_options<'a>(argv: &[&'a str]) -> Vec<&'a str> {
    let mut index = 1;
    while let Some(word) = argv.get(index) {
        if !word.starts_with('-') {
            break;
        }
        index += if GIT_VALUE_OPTIONS.contains(word) {
            2
        } else {
            1
        };
    }
    let mut kept = vec![argv[0]];
    kept.extend(argv.iter().skip(index));
    kept
}

fn words_match(pattern: &[String], argv: &[&str]) -> bool {
    match pattern.split_first() {
        None => argv.is_empty(),
        Some((first, rest)) if first == "*" => {
            (0..=argv.len()).any(|skipped| words_match(rest, &argv[skipped..]))
        }
        Some((first, rest)) => argv
            .split_first()
            .is_some_and(|(word, others)| glob(first, word) && words_match(rest, others)),
    }
}

/// Matches one word where `*` stands for any text.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(first) = parts.next() else {
        return text.is_empty();
    };
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple(words: &[&str]) -> Simple {
        Simple {
            argv: words.iter().map(|word| (*word).to_owned()).collect(),
            redirects: Vec::new(),
        }
    }

    fn rules(allow: &[&str], ask: &[&str], deny: &[&str]) -> Rules {
        let parse = |texts: &[&str]| {
            texts
                .iter()
                .filter_map(|text| Pattern::parse(text).ok())
                .collect()
        };
        Rules {
            allow: parse(allow),
            ask: parse(ask),
            deny: parse(deny),
        }
    }

    #[test]
    fn matches_words_and_trailing_wildcards() {
        let rules = rules(&["cargo test *", "npm run test:*"], &[], &[]);
        assert!(rules.allowed(&simple(&["cargo", "test"])).is_some());
        assert!(rules
            .allowed(&simple(&["cargo", "test", "-p", "x"]))
            .is_some());
        assert!(rules
            .allowed(&simple(&["npm", "run", "test:unit"]))
            .is_some());
        assert!(rules.allowed(&simple(&["cargo", "testx"])).is_none());
        assert!(rules.allowed(&simple(&["npm", "run", "build"])).is_none());
    }

    #[test]
    fn allow_rules_need_the_program_as_written() {
        let rules = rules(&["cargo *"], &[], &[]);
        assert!(rules.allowed(&simple(&["./cargo", "test"])).is_none());
        assert!(rules.allowed(&simple(&["/tmp/x/cargo", "test"])).is_none());
    }

    #[test]
    fn deny_rules_see_through_paths_and_git_options() {
        let rules = rules(&[], &[], &["git push *", "curl *"]);
        assert!(rules.denied(&simple(&["/usr/bin/curl", "x"])).is_some());
        assert!(rules.denied(&simple(&["git", "-C", ".", "push"])).is_some());
        assert!(rules
            .denied(&simple(&[
                "git",
                "--no-pager",
                "-c",
                "a=b",
                "push",
                "origin"
            ]))
            .is_some());
        assert!(rules.denied(&simple(&["git", "status"])).is_none());
    }

    #[test]
    fn rejects_patterns_that_match_everything() {
        assert!(Pattern::parse("  ").is_err());
        assert!(Pattern::parse("* rm").is_err());
        assert_eq!(
            Pattern::parse(" cargo   test ").map(|pattern| pattern.to_string()),
            Ok("cargo test".to_owned())
        );
    }

    #[test]
    fn globs_inside_words() {
        assert!(glob("a*c", "abc"));
        assert!(glob("a*c", "ac"));
        assert!(glob("*.rs", "main.rs"));
        assert!(!glob("a*c", "ab"));
        assert!(!glob("ab*ba", "aba"));
    }
}
