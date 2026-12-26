//! Second pass for shell syntax that the ordinary command scanner rejects.
//! Inspect each branch and substitution. Only the original argv reaches the OS.

use super::scan::{self, Simple};
use tree_sitter::{Node, Parser};

pub(super) fn inspect(argv: &[String], construct: &str) -> Option<Vec<Simple>> {
    let [shell, flag, script] = argv else {
        return None;
    };
    if !matches!(construct, "command substitution" | "shell control flow")
        || !matches!(shell.as_str(), "bash" | "sh" | "/bin/bash" | "/bin/sh")
        || !matches!(flag.as_str(), "-c" | "-lc")
        || script.contains(['`', '\n'])
    {
        return None;
    }
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_bash::LANGUAGE.into())
        .ok()?;
    let tree = parser.parse(script, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }

    let mut inspection = Inspection {
        text: script.clone(),
        lookup: inventory_lookup(script),
        commands: Vec::new(),
    };
    inspection.visit(root, 0)?;
    (!inspection.commands.is_empty()).then_some(inspection.commands)
}

/// Resolve a quoted program variable only for an uninterrupted sequence of
/// inventory queries following a successful lookup. No reassignment or eval.
fn inventory_lookup(script: &str) -> Option<(String, String)> {
    let mut parts = script.split(" && ");
    let (variable, name) = parts.next()?.split_once("=$(command -v ")?;
    let name = name.strip_suffix(')')?;
    if !super::direct_program(name) || !super::direct_program(variable) {
        return None;
    }
    let reference = format!("\"${variable}\"");
    let queries = [
        format!("ls -l {reference}"),
        format!("{reference} --help"),
        format!("{reference} --version"),
    ];
    parts
        .all(|part| queries.iter().any(|q| q == part))
        .then(|| (format!("${variable}"), name.to_owned()))
}

struct Inspection {
    text: String,
    lookup: Option<(String, String)>,
    commands: Vec<Simple>,
}

impl Inspection {
    fn visit(&mut self, node: Node<'_>, depth: usize) -> Option<()> {
        if depth > 48 {
            return None;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.visit(child, depth + 1)?;
        }
        let range = node.byte_range();
        match node.kind() {
            "program"
            | "list"
            | "pipeline"
            | "if_statement"
            | "elif_clause"
            | "else_clause"
            | "while_statement"
            | "for_statement"
            | "do_group"
            | "redirected_statement"
            | "command_name"
            | "word"
            | "number"
            | "string"
            | "string_content"
            | "raw_string"
            | "concatenation"
            | "simple_expansion"
            | "variable_name"
            | "special_variable_name"
            | "file_descriptor"
            | "unary_expression"
            | "binary_expression"
            | "test_operator" => {}
            "command_substitution" => {
                // Inner commands have already been checked. Mask their output as
                // variable data, retaining byte offsets for every enclosing node.
                let mask = "$".repeat(range.len());
                self.text.replace_range(range, &mask);
            }
            "command" | "test_command" | "declaration_command" | "unset_command" => {
                self.commands.push(self.command(&self.text[range])?);
            }
            "file_redirect" => self
                .commands
                .push(self.command(&format!(": {}", &self.text[range]))?),
            "variable_assignment" => self
                .commands
                .push(self.command(&format!("export {}", &self.text[range]))?),
            _ => return None,
        }
        Some(())
    }

    fn command(&self, source: &str) -> Option<Simple> {
        let mut pipelines = scan::script_pipelines(source).ok()?;
        let [pipeline] = pipelines.as_mut_slice() else {
            return None;
        };
        let [command] = pipeline.as_mut_slice() else {
            return None;
        };
        let program = command.argv.first_mut()?;
        if let Some((variable, name)) = &self.lookup {
            if program == variable {
                program.clone_from(name);
            }
        }
        pipeline.pop()
    }
}

/// A runtime value can be data for a test or a formatter, but must never
/// select the subcommand or flags of an arbitrary program.
pub(super) fn additional_risk(simple: &Simple) -> Option<&'static str> {
    let (program, arguments) = simple.argv.split_first()?;
    if super::git::write(&simple.argv).is_some() {
        return Some("A Git write must be a direct command");
    }
    if matches!(scan::file_name(program), "curl" | "wget") {
        return Some("The script runs a downloader");
    }
    if program.contains(['{', '}', '[', ']']) && program != "[" {
        return Some("The shell may expand the program name");
    }
    let dynamic = arguments
        .iter()
        .any(|arg| arg.strip_suffix('$').unwrap_or(arg).contains('$'));
    if dynamic
        && !matches!(
            program.as_str(),
            "[" | "test" | "echo" | "printf" | "ls" | "gofmt" | "exit" | "export"
        )
    {
        return Some("The shell computes arguments at run time");
    }
    None
}

/// xargs appends input as arguments. Only accept a literal formatter with
/// fixed options that cannot select another command or interpolate a script.
pub(super) fn format_target(invocation: &[String]) -> Option<&[String]> {
    let (program, args) = invocation.split_first()?;
    if program != "xargs" {
        return None;
    }
    let target = match args {
        [zero, rest @ ..] if zero == "-0" => rest,
        _ => args,
    };
    let (name, flags) = target.split_first()?;
    (name == "gofmt"
        && flags
            .iter()
            .all(|arg| matches!(arg.as_str(), "-l" | "-w" | "-s" | "-d")))
    .then_some(target)
}
