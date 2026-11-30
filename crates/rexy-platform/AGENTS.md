# Rexy Platform contributor instructions

For browser UI changes, read [the platform UX guide](docs/ux.md) and use the [Rexy Platform UX skill](../../.agents/skills/rexy-platform-ux/SKILL.md). Follow the repository development checks.

- Keep Home, the conversation, the selected output, and its sources distinct. Start with an existing pattern and explain changes to what belongs where.
- Treat Workflows and Connections as workspace pages. Keep route and focus transitions in the app, workflow editing and run presentation in the builder, and grant decisions on the server.
- Use the [shared styles](web/style.css) and [UI primitives](web/ui.js). Keep workspace membership, grants, action authority, and evidence decisions on the server.
- Review user-visible changes in the built-in Browser with isolated fixture data. Record the states you checked and any missing evidence using [the browser review procedure](docs/ux-review.md).
