---
name: rexy-platform-ux
description: Design, implement, or review browser UX in Rexy Platform, including navigation, the composer, conversations, outputs, and evidence. Applies to the HTML, CSS, and JavaScript in crates/rexy-platform/web.
---

# Rexy Platform UX

1. Inspect the affected screen and its local instructions in [Rexy Platform](../../../crates/rexy-platform/AGENTS.md). Follow the user’s requested scope. For an audit, produce findings and evidence without editing.
2. Use the [UX guide](../../../crates/rexy-platform/docs/ux.md) to decide where content and actions belong. Use the running app and the linked component showcase as examples. Reuse the shared primitives where they fit.
3. For an implementation or visual review, use the [browser review procedure](../../../crates/rexy-platform/docs/ux-review.md). Compare the same fixture state across revisions. Show the affected user task, the relevant alternate state, and the keyboard observation. Report any Browser check you could not complete.

When a review exposes a reusable decision, propose it with its rationale and an example. Put objective, repeatable failures into tests. Keep the human decision about product hierarchy and visual quality visible in the review.
