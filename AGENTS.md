# Contributor instructions

Read README.md, docs/vision.md, docs/implementation-spec.md, docs/acceptance.md, and docs/agent-brief.md before implementation. Read docs/architecture.md before changing the domain model, docs/contracts.md before changing verification, and docs/evaluation.md before changing evaluation or scheduling.

Every change must pass the commands in docs/development.md. Preserve the approved contract version and evidence identity in each goal. Show a counterexample for a behavior change and record the observed result. Do not weaken the completion rule to make a candidate pass. If a rule must change, propose a new contract version for owner review.

Apply [Code with intent](docs/intent-integration.md) when writing and reviewing handwritten code. Report responsibility decisions, Rust resource-lifetime checks, and scoped exceptions alongside the quality results.

## Commits

Always follow [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) when creating commits. The commit message may explain why the changes were made. A body is optional. Do not use headings to group the content; keep it easy to read in the terminal. Do not list changed files, validation results, or a summary. The diff and CI/CD pipelines provide this information.

## Pull requests

Follow the structure and naming conventions of existing pull requests in the repository, if available. Otherwise, use [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/).

The pull request description should focus on why the changes were made. Do not use a heading for the description, since its purpose is implied. Do not list changed files or validation results; the git diff and CI/CD pipelines provide this information.
