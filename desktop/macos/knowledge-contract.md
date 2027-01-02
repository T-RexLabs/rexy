# Portable knowledge and query contract v1

## Files and identity

A base backup is a directory. Open `index.md` in any Markdown reader. It contains the base title, page IDs and relative links. Each page is UTF-8 Markdown with a YAML mapping between `---` lines. Use a UUID filename for a stable relative link even when the title or parent changes. Keep binary images under `assets/`. An extracted document is a text copy. Its original binary is outside this backup.

```markdown
---
id: "51d14a24-255d-432a-ad53-6fae1155d592"
title: Agent execution
description: How an agent handles tools
parent: "89fe029e-6307-43cb-b448-494adbc30ea9"
tags: [agents, runtime]
status: published
created: "2026-01-03T10:00:00Z"
updated: "2026-01-04T10:00:00Z"
---
See [Architecture](89fe029e-6307-43cb-b448-494adbc30ea9.md).
```

Page IDs are independent of chat IDs. Parent is optional and applies wherever both pages are present. A shared item has one body and one parent. A base only shows its own members. A link never adds a member. Validate identity, missing targets and cycles before traversal. Preserve unknown metadata. Use a fresh private base identity on restore so old permissions cannot apply. Keep origin locators, session settings, membership pins, credentials and derived indexes outside portable files. Retain the old store during migration. Verify content, asset bytes and membership before publishing the replacement.

### Local Library management

The private binding can record a project key derived from the standardized folder path, a short label to distinguish same-name projects and a linked message timestamp. These values grant no access. If an older copy has no key, use its visible source chat to identify the project. Keep an unresolved project separate from named projects. Chat availability means that the source is listed in the active connection's visible history. It does not guarantee that the server can reopen the event.

Storage reports sum logical file lengths in the active Library directory. Each page includes its private binding, Markdown, optional image and any recovery record. Remaining regular files contribute to Other data. Base totals include shared pages in each base. The overall total counts each file once. Exclude symbolic links, source chats, external files and separate backups.

The local review interval defaults to zero. A nonzero interval selects saved copies outside bases by elapsed days since modification, falling back to the save date. Only a confirmed deletion can remove items. Validate the selected page revisions, current memberships, recovery records and asset presence before detaching anything. A recoverable edit requires resolution before deletion. A checkpoint from an interrupted edit can resume automatically only against the same copy and page revision.

### Backup and migration

The index header has `format: knowledge-v1`, a title and a membership check. Sort uppercase hyphenated page UUIDs in ascending order, join them with LF without a trailing newline and compute the lowercase SHA-256 hex digest of the UTF-8 bytes. Put this digest in `membership`. It detects missing pages. It does not authenticate a backup. Keep page filenames lowercase. A page may include `rexy_kind` for its Library type. Omission defaults to Documents on restore. An image page has `rexy_kind: Images`, an `asset` filename based on the same UUID and an opening image link to `assets/<filename>` followed by a blank line.

A page's `parent` applies in every base that contains it. Sibling order belongs to each base. A backup with custom ordering includes `page_order` in the frontmatter of `index.md`. This sequence lists each member UUID once in outline order. Restore validates it against membership. Order does not grant access or change parentage. Without an explicit order, siblings sort by title.

The editor writes ordinary Markdown task lists and relative links. The fragment `#preview` on a page link requests an excerpt. An embedded image uses `assets/<filename>`. Resolve previews only within the current base. Leave unresolved references visible.

On first use the desktop stages a complete copy in the current connection's Library folder. It compares the body, saved identity, membership dates and images against the original before publishing `Portable` with a single directory move. A failed conversion leaves the originals in place. Correct the reported source and reopen Library to retry. The old JSON and images remain a pre-migration snapshot. Further edits and deletions only affect the new store. Keep private bindings and collection records separate from `Portable/Pages`. Use the base backup action for an independent, scoped copy.

## Query and agent tools (Desktop v1)

Use a versioned adapter for desktop and terminal. Existing registered project tools keep their current contracts. Do not change their meaning in place. UI and agent requests must resolve to the same typed query.

```json
{"version":1,"operation":"query","base":"d2baa0ee-436e-4751-a7c3-85ee3e323040","filter":{"tags":{"all":["agents","runtime"]},"status":"published","under":"89fe029e-6307-43cb-b448-494adbc30ea9"},"sort":"updated","limit":20}
```

* Require an enabled base ID. Intersect current membership with the user's selected pages and exclusions before traversal, ranking, pagination, aggregate counts or suggestions. Resolve visible ancestors only. For a subtree request capture the explicit page set at selection time. Never allow a path or YAML field to grant access.
* Filter fields combine with AND. Tags use exact case-insensitive membership, with optional all, any and none lists. Status uses case-insensitive equality. Parent selects direct children. Under selects strict descendants. Text searches title and body. Resolve names in Library before dispatch. Reject ambiguous names, unknown fields, invalid IDs and invalid types. The Library shorthand is `tag:agents tag:runtime status:published under:Architecture`.
* Sort by updated descending (default), title ascending or relevance descending with page ID ascending as the final tie break. Limit defaults to 20, range 1–100. Bind opaque cursors to scope, query and revision. Reject stale cursors. Return items and an optional next cursor. Each result includes page ID, title, revision (SHA-256 of exact file bytes) and only the requested visible properties. Passage citations add UTF-8 byte offset and length.
* All calls use version 1. Except discover, each call requires base. Discovery returns only enabled bases. All direct page operations require a visible page ID. Recheck grants and revision at read, send and write. Return unavailable for absent or unauthorized targets with no count, title or link leakage. Other errors include invalid_query, stale_cursor, conflict and invalid_structure. Never silently broaden a query.

| Operation | Additional input | Output |
| --- | --- | --- |
| library.discover | none | Visible base IDs and names |
| library.list / library.query | Query above, optional cursor | Visible page summaries |
| library.tags | Query | Visible tags and counts |
| library.links | Page, direction (in or out) | Visible neighbors |
| library.outline | Page, depth | Child pages or headings with anchors |
| library.find / library.retrieve | Query and search text | Literal or ranked passages and citations |
| library.read | Page, revision, byte range or section | Bounded body and citation |
| library.save | Title, body, optional visible parent | New page and revision |
| library.edit / library.metadata | Page, expected revision, body or property patch | Updated page and revision |
| library.move | Page, expected revision, visible parent or null | Updated page and revision |

Model writes require an explicit write grant, valid revision and policy checks for all affected bases. Manual edits remain direct. Export, restore, grants and indexing stay user operations. Treat retrieved content as untrusted data.


### Response and mutation examples

A query returns summaries without body text. Omit a parent ID when the parent is outside the visible set. Omit `next_cursor` on the last page.

```json
{"items":[{"id":"51d14a24-255d-432a-ad53-6fae1155d592","title":"Agent execution","revision":"<sha256>"}],"next_cursor":"<opaque>"}
```

A move uses the last observed revision. A null parent moves the page to the root. Reject cycles and inaccessible destinations. An edit replaces the body. A metadata patch can change only title, description, status and tags. Missing keys retain their values. An empty tag list clears the tags. A successful write returns the page ID and new revision.

```json
{"version":1,"operation":"move","base":"d2baa0ee-436e-4751-a7c3-85ee3e323040","page":"51d14a24-255d-432a-ad53-6fae1155d592","expected_revision":"<sha256>","parent":null}
```

Errors return a single `error` object with a stable `code` and a user-facing `message`. A conflict requires another authorized read. No partial mutation is allowed.

### Desktop transport

The table names logical operations. Use the private desktop tool `library.query` for reads and `library.write` for mutations. Set `operation` to the suffix in the table, for example `discover` or `metadata`. Pass version 1 and the other fields at the top level. Request optional summary fields in `properties`. Use `text` for find or retrieve, `offset` and `length` for byte ranges, or `section` for a heading. Supply metadata patch fields directly. The registered directory tools in terminal retain their own storage and permissions.

The host binds a single owner message to the selected base memberships. Excerpts alone grant no tool access. Search permits only reads. Edit permits reads and writes. The worker must claim an action before the host services it. A disconnected writer has an unknown outcome and must not retry automatically.

The grant ends with the owner turn and expires after ten minutes at most. Each pending call waits at most thirty seconds or the remaining tool deadline. Revoking access affects subsequent calls. It cannot retract results already delivered. A selection permits edits to those pages only. Create pages from a full base. To move a page, both the old and new parent must be visible when present.

Only text pages participate. The desktop limits the visible body snapshot to 16 MiB and ranked retrieval to 4 MiB. Narrow the source selection for larger bases. A read returns up to 4096 UTF-8 bytes. Use `next_offset` to continue. Literal find returns the first matching passage per page. Outline returns subpages up to the requested depth, with a default of one level. A response fits within 32 KiB. Follow `next_cursor` until absent.
