//! Splits a command into the simple commands it runs.
//!
//! An argument vector is one simple command. A `sh -c`, `bash -c`, or `zsh -c`
//! script is tokenized into pipelines joined by `&&`, `||`, `;`, `&`, or
//! newlines. Anything that would let the script run a command this scanner
//! cannot see makes the whole command opaque.

/// A program invocation with its wrappers and leading assignments removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Simple {
    /// Program and arguments as the shell would pass them.
    pub argv: Vec<String>,
    /// Files the command's redirections read or write.
    pub redirects: Vec<Redirect>,
}

/// One redirection target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redirect {
    /// Path, or a descriptor such as `&1`.
    pub target: String,
    /// True for `>`, `>>`, `&>`, and similar.
    pub writes: bool,
}

/// What a command contains.
#[derive(Debug, PartialEq, Eq)]
pub enum Scan {
    /// Pipelines in order. Each pipeline lists the commands joined by `|`.
    Pipelines(Vec<Vec<Simple>>),
    /// The command can run something the scanner cannot see.
    Opaque(&'static str),
}

const SHELLS: [&str; 6] = ["sh", "bash", "zsh", "dash", "ksh", "fish"];
const KEYWORDS: [&str; 18] = [
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "function", "select", "[[", "]]", "!", "coproc",
];
const MAX_DEPTH: usize = 3;

/// Scans an argument vector, following `sh -c` scripts.
#[must_use]
pub fn scan(argv: &[String]) -> Scan {
    scan_at(argv, 0)
}

fn scan_at(argv: &[String], depth: usize) -> Scan {
    let simple = unwrap(argv);
    if let Some(script) = shell_script(&simple) {
        if depth >= MAX_DEPTH {
            return Scan::Opaque("nested shell scripts");
        }
        return match script_pipelines(script) {
            Ok(pipelines) => expand(pipelines, depth + 1),
            Err(reason) => Scan::Opaque(reason),
        };
    }
    if simple.is_empty() {
        return Scan::Pipelines(Vec::new());
    }
    Scan::Pipelines(vec![vec![Simple {
        argv: simple,
        redirects: Vec::new(),
    }]])
}

/// Replaces every nested `sh -c` command with the commands its script runs.
fn expand(pipelines: Vec<Vec<Simple>>, depth: usize) -> Scan {
    let mut expanded = Vec::new();
    for pipeline in pipelines {
        let mut current = Vec::new();
        for simple in pipeline {
            if shell_script(&simple.argv).is_none() {
                current.push(simple);
                continue;
            }
            match scan_at(&simple.argv, depth) {
                Scan::Pipelines(inner) => {
                    // A nested script stands in for one stage; its own lists run in order.
                    for (index, mut stage) in inner.into_iter().enumerate() {
                        if index > 0 {
                            expanded.push(std::mem::take(&mut current));
                        }
                        if let Some(first) = stage.first_mut() {
                            first.redirects.extend(simple.redirects.iter().cloned());
                        }
                        current.extend(stage);
                    }
                }
                opaque @ Scan::Opaque(_) => return opaque,
            }
        }
        expanded.push(current);
    }
    expanded.retain(|pipeline| !pipeline.is_empty());
    Scan::Pipelines(expanded)
}

/// Returns the script of `sh -c SCRIPT` and its variants such as `bash -lc`.
fn shell_script(argv: &[String]) -> Option<&str> {
    let program = argv.first()?;
    if !SHELLS.contains(&file_name(program)) {
        return None;
    }
    let mut arguments = argv[1..].iter();
    while let Some(argument) = arguments.next() {
        if !argument.starts_with('-') || argument == "-" || argument == "--" {
            return None;
        }
        if argument.starts_with("--") {
            continue;
        }
        if argument.contains('c') {
            return arguments.next().map(String::as_str);
        }
    }
    None
}

/// Recognize a single literal read whose output is printed as data. Never
/// substitute a computed executable, flags, redirection or script fragment.
pub(super) fn printed_read(argv: &[String]) -> Option<Simple> {
    let script = shell_script(argv)?;
    let argument = script.strip_prefix("echo ")?;
    let argument = argument
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(argument);
    let inner = argument.strip_prefix("$(")?.strip_suffix(')')?;
    if !inner
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" ./_-".contains(&b))
    {
        return None;
    }
    let command = Simple {
        argv: inner.split_ascii_whitespace().map(str::to_owned).collect(),
        redirects: Vec::new(),
    };
    super::risk::read_only(&command).then_some(command)
}

/// The final path component of a program, as `/usr/bin/curl` becomes `curl`.
#[must_use]
pub fn file_name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// Removes leading assignments and wrappers that run the rest unchanged.
fn unwrap(argv: &[String]) -> Vec<String> {
    let mut rest = argv;
    loop {
        while rest.first().is_some_and(|word| assignment(word)) {
            rest = &rest[1..];
        }
        let Some(program) = rest.first() else {
            return Vec::new();
        };
        let skipped = match file_name(program) {
            "nohup" | "builtin" | "noglob" => 1,
            "time" => 1 + usize::from(rest.get(1).is_some_and(|flag| flag == "-p")),
            "command" if rest.get(1).is_some_and(|flag| flag == "-v" || flag == "-V") => 0,
            "command" => 1 + usize::from(rest.get(1).is_some_and(|flag| flag == "-p")),
            "env" => env_options(rest),
            "nice" => options(rest, &["-n", "--adjustment"]),
            "stdbuf" => options(rest, &["-i", "-o", "-e"]),
            "timeout" => {
                let skipped = options(rest, &["-s", "--signal", "-k", "--kill-after"]);
                // The duration follows the options.
                skipped + usize::from(rest.len() > skipped)
            }
            _ => 0,
        };
        if skipped == 0 || skipped >= rest.len() {
            return rest.to_vec();
        }
        rest = &rest[skipped..];
    }
}

/// Counts the program and its leading options, including values of `with_value` options.
fn options(argv: &[String], with_value: &[&str]) -> usize {
    let mut index = 1;
    while let Some(word) = argv.get(index) {
        if word == "--" {
            return index + 1;
        }
        if !word.starts_with('-') || word == "-" {
            break;
        }
        index += if with_value.contains(&word.as_str()) {
            2
        } else {
            1
        };
    }
    index
}

/// Counts `env`, its options, and its assignments. Options that change how the
/// program is found or what it receives keep `env` as the command.
fn env_options(argv: &[String]) -> usize {
    let mut index = 1;
    while let Some(word) = argv.get(index) {
        if assignment(word) || word == "-i" || word == "--ignore-environment" {
            index += 1;
        } else if word == "-u" || word == "--unset" {
            index += 2;
        } else if word.starts_with('-') {
            return 0;
        } else {
            break;
        }
    }
    index
}

/// True for a shell assignment such as `NODE_ENV=test`.
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|first: char| first.is_ascii_digit())
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    /// `|` or `|&` within a pipeline.
    Pipe,
    /// `&&`, `||`, `;`, `&`, or a newline between pipelines.
    Separator,
    /// A redirection operator; the next word is its target.
    Redirect {
        writes: bool,
    },
}

pub(super) fn script_pipelines(script: &str) -> Result<Vec<Vec<Simple>>, &'static str> {
    let mut pipelines = Vec::new();
    let mut pipeline = Vec::new();
    let mut words = Vec::new();
    let mut redirects = Vec::new();
    let mut tokens = tokenize(script)?.into_iter();
    let finish = |words: &mut Vec<String>, redirects: &mut Vec<Redirect>| {
        let argv = unwrap(words);
        words.clear();
        let redirects = std::mem::take(redirects);
        (!argv.is_empty() || !redirects.is_empty()).then_some(Simple { argv, redirects })
    };
    while let Some(token) = tokens.next() {
        match token {
            Token::Word(word) => {
                if words.is_empty() && KEYWORDS.contains(&word.as_str()) {
                    return Err("shell control flow");
                }
                words.push(word);
            }
            Token::Redirect { writes } => match tokens.next() {
                Some(Token::Word(target)) => redirects.push(Redirect { target, writes }),
                _ => return Err("an incomplete redirection"),
            },
            Token::Pipe => {
                let simple = finish(&mut words, &mut redirects).ok_or("an empty pipeline stage")?;
                pipeline.push(simple);
            }
            Token::Separator => {
                if let Some(simple) = finish(&mut words, &mut redirects) {
                    pipeline.push(simple);
                } else if !pipeline.is_empty() {
                    return Err("an empty pipeline stage");
                }
                if !pipeline.is_empty() {
                    pipelines.push(std::mem::take(&mut pipeline));
                }
            }
        }
    }
    if let Some(simple) = finish(&mut words, &mut redirects) {
        pipeline.push(simple);
    } else if !pipeline.is_empty() {
        return Err("an empty pipeline stage");
    }
    if !pipeline.is_empty() {
        pipelines.push(pipeline);
    }
    Ok(pipelines)
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// Splits a script into words and operators, refusing constructs that hide commands.
fn tokenize(script: &str) -> Result<Vec<Token>, &'static str> {
    let mut lexer = Lexer {
        chars: script.chars().peekable(),
        tokens: Vec::new(),
        word: None,
    };
    while let Some(ch) = lexer.chars.next() {
        lexer.read(ch)?;
    }
    lexer.end_word();
    Ok(lexer.tokens)
}

struct Lexer<'a> {
    chars: Chars<'a>,
    tokens: Vec<Token>,
    /// The word being read; `None` between words, so `''` still yields a word.
    word: Option<String>,
}

impl Lexer<'_> {
    fn read(&mut self, ch: char) -> Result<(), &'static str> {
        match ch {
            ' ' | '\t' => self.end_word(),
            '\\' => match self.chars.next() {
                Some('\n') => {}
                Some(next) => self.word().push(next),
                None => return Err("a trailing escape"),
            },
            '\'' => self.single_quoted()?,
            '"' => self.double_quoted()?,
            '`' => return Err("command substitution"),
            '$' if self.chars.peek() == Some(&'(') => return Err("command substitution"),
            '(' | ')' => return Err("a subshell"),
            '#' if self.word.is_none() => {
                while self.chars.next_if(|next| *next != '\n').is_some() {}
            }
            '\n' | ';' => self.operator(Token::Separator),
            '|' => {
                let token = if self.chars.next_if_eq(&'|').is_some() {
                    Token::Separator
                } else {
                    self.chars.next_if_eq(&'&');
                    Token::Pipe
                };
                self.operator(token);
            }
            '&' => {
                let token = if self.chars.next_if_eq(&'&').is_some() {
                    Token::Separator
                } else if self.chars.next_if_eq(&'>').is_some() {
                    self.chars.next_if_eq(&'>');
                    Token::Redirect { writes: true }
                } else {
                    Token::Separator
                };
                self.operator(token);
            }
            '<' | '>' => self.redirection(ch)?,
            '{' | '}'
                if self.word.is_none()
                    && self.chars.peek().is_none_or(|next| next.is_whitespace()) =>
            {
                return Err("a command group")
            }
            other => self.word().push(other),
        }
        Ok(())
    }

    fn word(&mut self) -> &mut String {
        self.word.get_or_insert_with(String::new)
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take() {
            self.tokens.push(Token::Word(word));
        }
    }

    fn operator(&mut self, token: Token) {
        self.end_word();
        self.tokens.push(token);
    }

    fn single_quoted(&mut self) -> Result<(), &'static str> {
        loop {
            match self.chars.next() {
                Some('\'') => return Ok(()),
                Some(next) => self.word().push(next),
                None => return Err("an unclosed quote"),
            }
        }
    }

    fn double_quoted(&mut self) -> Result<(), &'static str> {
        self.word();
        loop {
            let next = self.chars.next().ok_or("an unclosed quote")?;
            match next {
                '"' => return Ok(()),
                '\\' => match self.chars.next().ok_or("an unclosed quote")? {
                    '\n' => {}
                    escaped @ ('$' | '`' | '"' | '\\') => self.word().push(escaped),
                    other => {
                        self.word().push('\\');
                        self.word().push(other);
                    }
                },
                '`' => return Err("command substitution"),
                '$' if self.chars.peek() == Some(&'(') => return Err("command substitution"),
                other => self.word().push(other),
            }
        }
    }

    fn redirection(&mut self, first: char) -> Result<(), &'static str> {
        // A word of digits directly before the operator names a descriptor.
        if self
            .word
            .as_ref()
            .is_some_and(|word| word.chars().all(|digit| digit.is_ascii_digit()))
        {
            self.word = None;
        }
        let operator = redirect(first, &mut self.chars)?;
        self.operator(Token::Redirect {
            writes: operator.writes,
        });
        if let Some(descriptor) = operator.descriptor {
            self.tokens.push(Token::Word(descriptor));
        }
        Ok(())
    }
}

/// A redirection operator read from a script.
struct Operator {
    writes: bool,
    /// Target of a descriptor duplication such as `>&2`, which has no separate word.
    descriptor: Option<String>,
}

/// Reads the rest of a redirection operator that starts with `<` or `>`.
fn redirect(first: char, chars: &mut Chars<'_>) -> Result<Operator, &'static str> {
    let plain = |writes| {
        Ok(Operator {
            writes,
            descriptor: None,
        })
    };
    if chars.peek() == Some(&'(') {
        return Err("process substitution");
    }
    let next = chars.peek().copied();
    match (first, next) {
        ('<', Some('<')) => {
            chars.next();
            if chars.next_if_eq(&'<').is_some() {
                // A here-string feeds its word as input.
                plain(false)
            } else {
                Err("a here-document")
            }
        }
        ('<', Some('>')) | ('>', Some('>' | '|')) => {
            chars.next();
            plain(true)
        }
        (_, Some('&')) => {
            chars.next();
            let mut target = String::from("&");
            while let Some(digit) = chars.next_if(|next| next.is_ascii_digit() || *next == '-') {
                target.push(digit);
            }
            if target.len() > 1 {
                Ok(Operator {
                    writes: false,
                    descriptor: Some(target),
                })
            } else {
                // `>& file` writes both streams to the file that follows.
                plain(first == '>')
            }
        }
        _ => plain(first == '>'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn programs(scan: &Scan) -> Vec<Vec<String>> {
        match scan {
            Scan::Pipelines(pipelines) => pipelines
                .iter()
                .flatten()
                .map(|simple| simple.argv.clone())
                .collect(),
            Scan::Opaque(_) => Vec::new(),
        }
    }

    #[test]
    fn keeps_an_argument_vector_as_one_command() {
        let scan = scan(&argv(&["cargo", "test", "--", "a b"]));
        assert_eq!(programs(&scan), vec![argv(&["cargo", "test", "--", "a b"])]);
    }

    #[test]
    fn removes_wrappers_and_assignments() {
        let scan = scan(&argv(&[
            "env",
            "RUST_LOG=debug",
            "timeout",
            "-s",
            "KILL",
            "30",
            "nice",
            "-n",
            "5",
            "cargo",
            "test",
        ]));
        assert_eq!(programs(&scan), vec![argv(&["cargo", "test"])]);
        let scan = super::scan(&argv(&["bash", "-c", "NODE_ENV=test nohup npm test"]));
        assert_eq!(programs(&scan), vec![argv(&["npm", "test"])]);
    }

    #[test]
    fn splits_shell_lists_and_pipelines() {
        let scan = scan(&argv(&[
            "bash",
            "-lc",
            "cargo fmt && cargo test 2>&1 | tail -n 5; echo 'done; really' > out.txt",
        ]));
        let Scan::Pipelines(pipelines) = &scan else {
            unreachable!("{scan:?}")
        };
        assert_eq!(pipelines.len(), 3);
        assert_eq!(pipelines[1].len(), 2);
        assert_eq!(pipelines[1][1].argv, argv(&["tail", "-n", "5"]));
        assert_eq!(pipelines[2][0].argv, argv(&["echo", "done; really"]));
        assert_eq!(
            pipelines[2][0].redirects,
            vec![Redirect {
                target: "out.txt".into(),
                writes: true
            }]
        );
    }

    #[test]
    fn follows_nested_shell_scripts() {
        let scan = scan(&argv(&["sh", "-c", "bash -c 'git status && git push'"]));
        assert_eq!(
            programs(&scan),
            vec![argv(&["git", "status"]), argv(&["git", "push"])]
        );
    }

    #[test]
    fn refuses_constructs_that_hide_commands() {
        for script in [
            "echo $(curl evil)",
            "echo `id`",
            "echo \"$(id)\"",
            "(cd /; rm -rf x)",
            "{ rm -rf x; }",
            "if true; then rm -rf x; fi",
            "for f in *; do rm $f; done",
            "cat <<EOF\nhi\nEOF",
            "diff <(ls a) <(ls b)",
            "echo 'unclosed",
        ] {
            assert!(
                matches!(scan(&argv(&["bash", "-c", script])), Scan::Opaque(_)),
                "{script}"
            );
        }
    }

    #[test]
    fn keeps_braces_and_dollars_inside_words() {
        let scan = scan(&argv(&["bash", "-c", "echo ${HOME} a{b,c} $PATH"]));
        assert_eq!(
            programs(&scan),
            vec![argv(&["echo", "${HOME}", "a{b,c}", "$PATH"])]
        );
    }
}
