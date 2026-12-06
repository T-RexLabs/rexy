//! Compact host-owned coding standard for ordinary workspace development.

/// Version 1 of the generated-code guidance. It applies to handwritten code,
/// not generated or vendored sources, and does not change tool authority.
pub(super) const POLICY: &str = r"Code with Intent (v1): For handwritten project code, inspect the trusted workspace instructions, representative files, formatter, linter and test commands. Respect the user's language and dependency constraints and stricter project rules.
Name each changed function or method's responsibility. Keep related operations, their inputs and their error handling together. Separate unrelated groups with blank lines. Keep temporaries close to use; use named intermediate values where an expression hides independent steps. Use conventional multiline control flow. Name things by their purpose. Comments explain a reason, constraint or invariant, not the syntax.
When a function grows to contain independent responsibilities, extract coherent named operations. When files grow, group related types and operations into files or modules with clear boundaries. Use classes or packages only where the language and dependencies justify them; do not replace a large function with meaningless wrappers or split a module solely to satisfy a metric. Preserve public behavior, evaluation order, error propagation, ownership, resource and synchronization lifetimes, and existing safety controls when extracting.
Use the project's established quality checks and conventions. Treat project-defined size or complexity limits as review triggers, not as reasons to create artificial helpers. Do not impose arbitrary numeric limits, add dependencies or install quality tools merely to satisfy a metric.
A successful build or formatter does not prove coherent responsibilities. Inspect the resulting code and tests before claiming completion.";

#[cfg(test)]
mod tests {
    use super::POLICY;

    #[test]
    fn policy_has_general_responsibility_and_quality_guidance() {
        for phrase in [
            "function or method's responsibility",
            "files or modules",
            "meaningless wrappers",
            "project's established quality checks",
            "review triggers",
            "Do not impose arbitrary numeric limits",
        ] {
            assert!(POLICY.contains(phrase));
        }
    }
}
