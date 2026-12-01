# Rexy Platform UX

## Investigation journey

| Surface | What belongs here |
| --- | --- |
| Home | One composer, nearby connected suggestions, and stable workspace navigation. A suggestion can help the user start work. A discussion appears after the harness starts. |
| Conversation | The user's request, progress, short replies, and links to outputs. Follow-ups stay with the conversation. |
| Investigation | The selected output with its title, status, findings, and timeline. Keep the report available as the conversation continues. Put the full Sources action in the output header and service-specific sources beside their signals. |
| Sources | A dialog that preserves the current report behind it. Search and filters refine the list. A citation opens the matching record. Escape and the close button return focus to the originating control. |

The journey is desktop-first. Size the Home illustration to the window. Keep the heading and composer in place while the user types and when a suggestion or receipt appears or clears below the input. Keep the composer and selected output reachable at narrower widths. On an investigation in progress, show the current step and keep earlier output available. When evidence is unavailable, state that plainly and show a next action only if one is available. Use the same names for an action and its outcome wherever the user returns to it.

Document search shows three matches at most below the composer. Let users filter by type, who shared the file, and activity date. Open the full list and selected document preview in the explorer. Meeting brief asks the user to select a calendar event before starting a discussion. Keep the agenda, attendees, decisions, and related files in the saved output beside the conversation. Use Sources to show where those details came from.

## Workspace management

Home opens in Personal. The switcher at the top of the sidebar names the active context and is available when the sidebar is collapsed. Selecting a context resumes its last page in the current browser tab. Browse workspaces opens the directory, where each shared workspace link opens its overview. If the user drafts a workflow from Personal, let them choose which shared workspace receives the unsent draft.

The shared workspace overview shows activity that needs attention or is in progress, recent discussions, saved workflows, and connection access. Each row opens the relevant page or receipt. Ask Rexy appears directly below the workspace switcher. It opens and focuses the composer in that workspace from any page. The workspace name remains visible above the composer when the sidebar is collapsed. Workflow run history stays with the workflow.

Activity and Settings are pages within the current context. Activity keeps the status filters, list, selected receipt, and available actions in view. The profile opens Settings. Appearance shows theme previews and describes its browser-wide scope. Keep the sidebar available and preserve a return to the conversation when the user opened a page from it. Use dialogs for focused tasks such as exploring sources.

The workflow builder shows the draft graph and the controls for the selected step. Draw lines from the definition and label each branch so the route also makes sense with a keyboard or screen reader. Show draft and published revisions together. Run history shows the selected run, the branches it took, its result, and the graph version it used.

Connections shows the connector identity, repository grants, and current access state. Put Test read next to the repository grant and show its result below the list.

## Visual foundations

Use [the stylesheet](../web/style.css) for the Day and Night palettes. Day uses parchment and petrol ink. Night uses deep blue-green and ivory. Teal marks selection and active work, and brass marks primary actions and section rules. Appearance defaults to System and the browser remembers the user's choice across workspaces. Use DM Sans for controls and running text, and Instrument Serif for display headings.

Place the illustrated chart desk on Home and sign-in. Use smaller marks at workspace and suggestion headings. Give activity receipts, workflow results, and source records clear reading surfaces. Keep progress labels bound to the current stage. The compass moves during work and stays still when the screen shows a completed run or the system requests reduced motion. Check both color schemes when changing shared colors or components.

The [UI module](../web/ui.js) owns common button and status markup and modal focus. The source explorer owns search, filtering, and record selection. The app owns page composition and workspace navigation. The server owns access, action authority, and verified results.

The [local component showcase](ux-review.md#open-the-component-showcase) renders the shared primitives with synthetic content. Use the running app to review the full journey. The showcase is a reference for components and their states.

## Changes to the standard

When proposing a different pattern, record the user task, what the existing pattern makes difficult, and the smallest useful change. Review the result with before-and-after evidence. Add an accepted example here only after the review settles a reusable decision. Keep unsettled choices in the review, where the maintainer can decide them.
