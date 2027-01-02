# Rexy Desktop user stories

I have an idea for a running interface. I want to show Rexy what I mean, discuss it and decide whether to change the source. I can start in a chat or a project and stop after an answer.

Each row describes an outcome to evaluate. Read only the task to the participant. Ask what they expect before acting and how they know it worked afterwards. Let them find their own way. Keep the [evaluator checks](walkthrough-checks.md) out of sight until the attempt is over. IDs remain stable across evaluations.

## Install and upgrade

| ID | I want to… | Task |
| --- | --- | --- |
| 265 | Start on a Mac without developer tools. | Check the download, install Rexy in Applications and start a chat. Find the installed version and build number. |
| 266 | Upgrade without starting over. | Leave a conversation, a project and a Library note in place. Quit, replace Rexy and reopen it. Find the same work and continue without sending anything twice. |
| 267 | Recover from a broken installation. | Try an incomplete copy. Identify how to restore the app without removing personal data or changing the project. |
| 268 | Know which connection survived the update. | Return to a saved conversation on each provider. If access needs attention, read the history before reconnecting. Send a follow-up only when ready. |
| 269 | Install Desktop alongside the terminal client. | Use Homebrew to install, upgrade and remove Desktop. Keep my terminal commands, chats and Library intact. |
| 270 | Save my work before upgrading. | Back up chats, moved conversations, drafts, tabs and local Library content together. Find the copy and check it before relying on it. |
| 271 | Undo an upgrade safely. | Restore a compatible snapshot without losing newer work. Refuse an incomplete copy or a backup from a newer build. Keep unrelated files and credentials in place. |
| 272 | Resume interrupted recovery. | Stop Rexy partway through a restore. Reopen it and finish recovery before any conversation or helper can start. |
| 273 | Keep control of my account. | Return after a rebuild or a sign-in change. Read saved messages without authorizing a different connection. Test, cancel and reconnect without changing the draft or sending anything. |
| 274 | Renew ChatGPT without losing my place. | Renew the current account without signing out. If the grant no longer works, open a fresh browser sign-in. Keep the saved provider, draft and chat unchanged until I choose to reconnect. |
| 275 | Control access to a saved key after an update. | Open history without a surprise Keychain prompt. Choose one-time or automatic access before testing. Return to a previously approved build without authorizing it again. Turn off automatic access for this build without deleting the key. A replacement key starts with its own approvals. |

## Start and choose the scope

| ID | I want to… | Task |
| --- | --- | --- |
| 13 | Get an idea down before setup. | Write two short drafts before connecting an account. Cancel setup, reconnect and send just the first one. |
| 14 | Know who will answer. | Use the same account in two projects. Identify the provider and model before each send. Set a default for new chats without changing existing conversations. |
| 191 | Change provider without losing my place. | Start a conversation, open a page and attach a note to a follow-up. Switch providers, check the context and ask about the first reply. Switch back. |
| 192 | Read my work when an account is unavailable. | Reopen a conversation after removing its key. Read the exchange, write a draft, cancel setup and recover with a different provider. |
| 193 | Recognize the same controls throughout Rexy. | Use the sidebar, search, Library, settings and chat at narrow and wide sizes. Try an empty search. Use the keyboard to open and close details. |
| 213 | Switch tools without losing my bearings. | Switch between Browser, Project files, Terminal, Changes, Chat files and Reading view. Keep the primary toolbar and its divider at the same height. A short label should keep its menu arrow close. |
| 214 | Understand a blank or unavailable pane. | Distinguish an empty collection from a filtered result, a missing source and an error. Read the next step and reach every action in the pane, even beside chat. |
| 215 | Use the same controls by pointer or keyboard. | Click blank space on a disclosure row. Use arrows, Space and Return on its header. Clear a filter and continue typing. Escape dismisses the active transient surface and restores my previous selection. |
| 216 | Browse at my preferred window size. | Alternate between chat, Search and Library. Keep titles, content margins, filter controls and selection legible with long labels. Changing conversation size leaves controls unchanged. |
| 217 | Learn shortcuts and settings in context. | Scan grouped actions and key equivalents. Distinguish settings from explanatory text, reach all options and return to chat with my draft intact. |
| 15 | Work in the right folder. | Start with the existing website. Set up a second, empty project for an experiment. |
| 16 | Move a discussion as its scope changes. | Bring a general chat into the website project, move it to the experiment, then take it out of both. Keep your draft and provider. |
| 35 | Keep decisions across moves. | Continue the original discussion in a different project. Check the account and find out which earlier decisions Rexy can use and which files it can change. |
| 18 | Predict the next send. | Get a plan for one message. Identify the chat’s file access before sending it and after the reply. Ask for two ordinary edits without repeating the permission choice. |
| 85 | Set a project default deliberately. | Let this chat edit files. Start another chat and check its access. Set a default for future chats, return to both earlier chats and check their individual choices. |
| 86 | Hand off a problem. | Give a harness enough information to identify a conversation and a specific reply without sharing the transcript or account. Find the conversation again from another chat using the copied reference. |
| 46 | Find the next step without a tour. | Start with a blank window. Ask a question, find the relevant project and work out how to check a change before allowing it. |

## Find and repeat actions

| ID | I want to… | Task |
| --- | --- | --- |
| 47 | Find an action by intent. | You remember closing a preview but cannot remember the name of the action that brings it back. Find it and recover the tab. |
| 91 | Discover what I can open beside chat. | Start with a draft and no tabs. Explore the workspace, cancel it and continue typing. Compare the choices in a project. |
| 201 | Keep a workspace open as I try tools. | Show the empty workspace, open Chat files and close it. Choose a different tool from the restored New tab. Close the empty tab to hide the panel. Open a reading tab directly from chat and close it to return to chat. |
| 202 | Understand an empty file list. | Resize the empty Chat files tab. Check that its instructions stay centered, the entire Add files control responds and dropping a file on the instructions works. |
| 112 | Open a destination without losing my place. | Filter tools with the keyboard, enter a local address and try another tab. Cancel and return to the same page. Switch back to an already open tab by name. |
| 92 | Make room without closing my work. | Open a browser, start entering an address and open another tool. Hide both and bring them back. Focus one tool, restore the previous layout, then close the last tab and recover it. |
| 48 | Stay on the keyboard. | With the sidebar hidden and a reply half written, look up a conversation, then look for an action instead. Cancel, check the draft and open a browser tab without using the mouse. |
| 49 | See what I can do here. | Compare the actions in a standalone chat, a project with an edit awaiting review and a loaded page. Find the pending edit without approving it. |
| 50 | Repeat an action. | Open a tool, leave it and find it again without typing its name. Reopen Rexy and try again in a different context. |
| 51 | Find a project file by name. | Find the home page’s Hero component without browsing the tree. There is a second Hero in the admin area. Go to line 42 in the right one. |
| 52 | Switch files without losing my place. | With a message half written, look for a file and cancel. Finish the sentence, open a second file, then return to the first one without typing its name again. |
| 53 | Trust the project boundary. | Look up a file that has moved. Recover without opening a different file by mistake. Switch projects and then return to a standalone chat. Check which files you can find. |

## Find and reuse work across conversations

| ID | I want to… | Task |
| --- | --- | --- |
| 119 | Find an item without remembering the chat. | Look up a diagram by a label in it. Find a document by a phrase in the shared excerpt. Filter by type, project and saved status. |
| 120 | Reuse an image after relaunch. | Send two images, quit, reopen and attach the second image to another conversation without locating the original file. |
| 121 | Save just the useful part. | Save a whole reply, a single section and a code example. Verify the section excludes the next heading and the code still copies exactly. |
| 122 | Reference earlier work while writing. | Start a draft, find a Library item with @ or the attachment menu and cancel. Then add two items. Inspect and remove one before sending. Keep the existing draft intact when a selection exceeds the message limit. |
| 123 | Check the origin. | From a result, open the exact source message and return to your original draft. Copy a reference and find it again after restarting. |
| 128 | Control what is shared. | Browse in a chat without a project. No provider should receive any material until you send. Reuse an excerpt from another project without granting that project’s file access. |
| 130 | Keep only the work I choose. | Save an independent copy. Delete the original conversation, reopen and verify that linked items are gone. Delete the saved copy separately. |

## Use knowledge across chats

| ID | I want to… | Task |
| --- | --- | --- |
| 124 | Curate reusable sources. | Group two saved items from different conversations. Find the collection again after relaunch. Rename it and remove one member while keeping both originals. |
| 125 | Choose where knowledge is used. | Ask about a detail in the collection from a fresh chat. Enable the collection for that chat and ask again. Try the same question in a separate chat. |
| 126 | Check what will leave this Mac. | Type a question with two matching sources. Read the excerpts, leave one out and inspect the sent request. Ask an unrelated question. |
| 127 | Stop using knowledge. | Turn retrieval off before sending. Return after restart. Remove a saved source or delete the collection. Check earlier messages and the next draft. |
| 129 | Understand retrieval limits. | Ask about a long passage near the message limit. Try an image and a document containing instructions. Identify what was included and why. |
| 131 | Find an answer when I use different words. | Save a bicycle storage note. Ask where to park a bike. Compare keyword search with related meanings and inspect why a source matched. |
| 132 | Keep precise questions precise. | Look up a code shared by two similar notes. Check which source comes first. Ask about an unrelated topic and check the draft. |
| 133 | Control how Rexy finds context. | Switch matching modes with a draft open. Exclude a related source, switch chats and return. Reopen Rexy and check what is enabled. |
| 134 | Keep working without an embedding model. | Check which matching mode is available. Find an exact term, then disable the collection and verify no saved text goes into the next message. |

## Connected Markdown knowledge

These restore the original knowledge scenarios alongside the saved-copy stories above. Project notes are live sources. A draft attachment is a copy of the selected text.

| ID | I want to… | Task |
| --- | --- | --- |
| 135 | Connect existing knowledge. | In a project chat, open a registered Markdown collection from Library. Browse nested documents and headings. Find a phrase without importing the directory. |
| 136 | Ask about a specific passage. | Review a heading or block, attach it, then ask for the detail and its source. Verify the note, section and text in the request. No adjacent section or absolute directory should be shared. |
| 137 | Respect project boundaries. | Try the same lookup in an unrelated project and in a standalone chat. Verify that a directory named knowledge alone gives no access. Verify a read-only collection only offers a copy. Editing a writable note by hand must leave agent permissions unchanged. |
| 138 | Recognize stale material. | Change a note between preview and attachment. Refresh and reselect the passage. Remove access and try again. A draft copy must never change silently. |
| 139 | Maintain project knowledge. | Save a reply or a decision as a new Markdown note in a writable collection. Check the destination in the editor and save with Command-S in a read-only chat. Expect one save with no approval step. Update a whole note or one section. Reject a draft, recover from concurrent edits and find the decision in another project conversation without granting automatic retrieval. |
| 140 | Consult authoritative sources across chats. | Enable matching for a registered personal or project note in one project chat. Preview or exclude an excerpt. Follow the sent citation to the exact passage, check for changes and revoke matching. Verify a second chat needs its own opt-in. |
| 141 | Manage remembered facts. | Save a short fact from a chat without a project or from a project chat. Check its scope, search saved facts, correct a mistake and confirm before forgetting it. Preview matches for a draft. In another chat, check which version the last request included. Verify that changing projects isolates facts and forgetting one leaves earlier requests intact. |

## Work in the Library

| ID | I want to… | Task |
| --- | --- | --- |
| 144 | Browse without losing my place. | Start with a draft and workspace tabs. Open Library in the window body. Filter by project, type, origin and knowledge base. Switch list and grid, open a document and go back. Check the same results and position. Return to the draft with tabs intact. Use @ for quick attachment. |
| 161 | Browse a growing Library smoothly. | Start reading saved notes while chat items load. Scroll in both layouts, change filters and revisit a base. Keep my place without waiting for another scan. Tell when results are still loading or incomplete. |
| 162 | Reach the same page from any route. | Find a page in Library, filter by its base or open that base. Use the same metadata filters and page controls. Follow links, then go back through the same searches and positions. Choose the context of a shared page without changing chat access. |
| 163 | Know which sources I am asking about. | Select pages, then narrow the results. Only matching selections can go to chat. Make it clear when nothing is selected. Never silently send the entire base instead. |
| 164 | Collect content in one place. | Use Add in Library or in a base. Name a note or subpage before it is saved. Cancel without leaving a blank note. Import several files as local copies and identify any that failed. See the destination even with a project filter. |
| 165 | Bring existing content into a base. | Select saved items and linked chat items together. See when a local copy is required. Preview an item and return. Cancel without writes or add the visible selection once. Keep the original and the chat access settings intact. |
| 166 | Organize one or several items. | Use the same actions from a row, a card or a document. Rename a saved item. Edit a shared note or duplicate its text into an independent note. Add to another base or move from this one. See the impact on subpages. Keep unrelated memberships and page identities. |
| 167 | Remove content with confidence. | Distinguish removal from one base from permanent deletion across Library. See which bases and children are affected. Skip hidden selections. Cancel or act and verify the outcome after reopening. Protect changed revisions and original files and chats. |
| 168 | Understand a knowledge base at a glance. | Open a base and expand nested pages. See the page I am reading in its branch, go directly to a sibling and hide the outline when I need space. Keep project names in filters. Use the same outline in a narrow window. |
| 169 | Read across branches without losing my place. | Start with filtered results and checked items. Open a deep page, follow another branch, then use Back or return straight to the results. Keep the query, checks, layout and position. Browsing the outline never selects sources for chat. |
| 170 | Maintain a branch while I read. | Add a subpage or change a parent. See the current path update, with links and descendants intact. Keep unsaved work safe. Back skips deleted pages. Recognize missing parents and cycles, reach affected pages and repair them. Never show another base’s private pages. |
| 222 | Start a page and keep writing. | Create a named page or child from the outline. Edit its title and text in place. Save without leaving the editor. Preview the current section and return to the same selection, scroll position and undo history. Keep page actions available in a narrow window. |
| 223 | Insert content without learning Markdown. | Select text to format it. Start a line with / to insert a heading, checklist, quote, code or diagram. Include a document or image from this base. Cancel without losing text and keep literal slashes available in code and paths. |
| 224 | Organize pages from the outline. | Drag a branch onto a page or back to the root. Move and reorder siblings with the keyboard or menu. Keep the current page open and keep order in this base after restart and backup. Reject cycles and stale moves. |
| 225 | Connect ideas while writing. | Type [[ to find or create a missing page. Keep writing after insertion. Follow links after renaming, read the surrounding text of backlinks, and find unresolved references without disclosing other bases. |
| 226 | Explore beyond one page. | Start with direct connections, expand the depth or explore the whole base. Filter by relationship, title and tag. Include isolated pages in the full graph. Follow a result and return to the original page. |
| 242 | Find my place in a long page. | In reading, editing and preview, open Sections, filter by title and jump to a heading or the top. Keep repeated headings distinct and ignore examples in fenced code. |
| 243 | Change the structure while writing. | Choose body text or a heading level on the current line or selected paragraphs. Replace the previous heading level in one undoable edit. Keep the Markdown portable and leave fenced examples intact. |
| 244 | Follow a reference without losing my place. | Back and Forward restore the visited page and section in this base. Following a different branch clears Forward. Removed pages cannot be reopened from history. Return directly to Search or the filtered list without stepping back through every page. |
| 245 | Move between writing and reading. | Edit at the section I was reading. Preview near the caret. Preserve the selection and undo history on a round trip, and let a deliberate section jump move the caret. Keep the parent, tags, status and description identifiable as editable fields. |
| 171 | Write and read on the same page. | Keep the title, path and outline while editing. Format a selection with the keyboard or toolbar, undo, and read the rendered result. Preserve plain Markdown and leave code as code. |
| 172 | Link a page while writing. | Type `[[` or select text and use the link button. Search only this base, distinguish identical titles, choose with arrows and Return or cancel. Follow the relative Markdown link, inspect its backlink and return without changing chat access. |
| 173 | Maintain properties in context. | Expand properties under the title while keeping the rendered page or writing view. Edit tags, status, description and parent alongside the text. See shared scope before changing it. Keep links, page identity and other frontmatter. Preserve my draft on a save conflict. |
| 174 | Discuss a page while I read. | Ask about a page, its branch, checked results or the whole base. Keep the document or results beside a real chat. See the scope before sending. Ask follow-ups and inspect the excerpts Rexy received. Ask about selected text or a standalone document with a removable attachment and no base access. |
| 175 | Navigate without changing the question. | Keep the same sources while I browse. Inspect eligible sources and return to one. Ask about a different scope in a separate chat. A new child must not widen a selected branch. Distinguish no matching text from read or edit access. |
| 176 | Keep my place and my drafts. | Hide and reopen the conversation in a narrow window. Continue in full chat or close the discussion and return to my original conversation with its draft intact. Preserve search, checked items and unsaved work. |
| 177 | Keep the useful part of an answer where I work. | Save a reply, section, code sample or diagram to Library or directly into a base, optionally under a parent. Open the saved page and reuse it in a different chat. Filing an existing copy preserves my edits. |
| 178 | Extend a page from a discussion. | Choose the page explicitly, see which bases share it and append once. Preserve the existing text, properties and other drafts. Stop if the target changed. |
| 179 | Check the evidence behind an answer. | From the answer, inspect the excerpts sent and open the exact passage in its base. Keep the original excerpt across restarts. Flag edits and missing pages without guessing from a title or changing chat access. |
| 180 | Reconcile edits without losing my work. | Change a page outside Rexy while writing. Compare the latest file with my edits. Combine independent edits, choose how to resolve overlapping changes and review the result before saving. Keep the same page, links, memberships and custom metadata. Stop if the file changes again. |
| 181 | Come back to a failed save. | Keep unsaved changes locally, reopen the page after a restart and continue editing or save a separate copy. Discard only by choice. Keep recovery data out of search, model input and base backups. |
| 182 | Find the source behind a warning. | Check one base or all saved pages. Identify missing files, bad frontmatter, missing images, unresolved page links, invalid parents and recoverable edits. Do not expose pages from unrelated bases. |
| 183 | Repair a source and verify the result. | Jump to the affected link or properties, reveal the file or restore a missing page or image from backup. Reject a wrong identity or an occupied destination. Recheck without losing filters or widening chat access. |
| 184 | Analyze a project without filling the chat with raw files. | Ask for a small result from several files. Rexy can follow file references and calculate the result in one Code Mode run when the work fits the limits. Expand activity to inspect reads. The file access setting stays unchanged. |
| 185 | Analyze shared sources without giving access to other data. | Start without a project. Filter public web results or query the pages allowed for this message. Keep each program within one source. No commands, edits, desktop interaction or direct file access from Lua. |
| 186 | Know when local analysis was incomplete. | Try a restricted read or a failed program. See the failure in activity and use ordinary permitted tools if Code Mode is disabled or unavailable. |
| 187 | Get an accurate figure from a data file. | Count quoted CSV and TSV records across pages and line breaks. Distinguish JSON Lines nulls from absent fields, false and strings. Reject malformed rows without exposing their contents. |
| 188 | Trust a whole-file answer. | Scan a known log including long Unicode line endings. Use search to discover files and matches, and follow all pages for totals. Keep headers and examples out of a number-only answer. |
| 189 | Resolve an ambiguity without repeating the analysis. | Give a missing decision in the same chat. Check each original file before reusing the last selected result. Recompute on change. Show the checks in activity. Never carry results across chats or ignore a denied read. |
| 190 | Check what local analysis saves. | Repeat the same task with and without Code Mode. Compare answers, model requests, tool calls, local reads, token use and discarded data sent to the model on each provider. |
| 145 | Curate a knowledge base. | Create a base, add saved items from two projects, inspect source status, search the contents and remove a member. Check that the original stays available. Rename the base and reopen it. |
| 206 | Explore a page in context. | Follow a parent, subpage, link and backlink in the graph. Filter by title, go back, then open a neighbour. Confirm that shared pages never reveal other bases. |
| 207 | Review a change while writing. | Add a checklist and a link. Switch between editing and preview, return to the same selection and undo an edit. Change properties separately and reopen to check what was saved. |
| 146 | Ask about just these sources. | Start a new chat from a base and inspect matching passages. Repeat with selected sources only. A matching detail from another source must stay out of the request. Return to the original draft and verify its retrieval settings did not change. |
| 147 | Write in my Library. | Create a note inside a base, edit it and undo typing. Switch documents, reopen and restart. Check the saved content and membership. Change a saved copy without altering the original conversation. |
| 148 | Protect my work. | Change a project note externally while editing. Save, compare the latest text and recover the draft. Revoke access and try again. Never overwrite another revision silently or increase agent permissions. |

## Portable knowledge bases and planned extensions

See the [portable format and query contract](knowledge-contract.md). Search and edit access applies to one message.

| ID | I want to… | Task |
| --- | --- | --- |
| 142 | Manage retained content. | Filter by origin and date, inspect space used and remove an independent copy without losing the original. |
| 227 | Know what I own. | Distinguish a link to a conversation, a saved copy and a page I authored. Deleting a conversation removes its links. A saved copy stays usable even if I can no longer open the source. |
| 228 | Find content across projects. | Distinguish same-name projects. Combine project, base, type, origin, chat availability, created and modified dates, tags and status. See active filters, reset them and keep the current base when browsing inside it. |
| 229 | Understand Library storage. | See managed bytes, largest items, totals by type and base, shared items and copies with unavailable conversations. Count shared bytes only once in the total. Show missing data and keep links out of the total. |
| 230 | Review retention on my terms. | Keep everything by default. Preview older independent copies outside bases, choose a review interval, inspect individual items and select which to delete. Never delete on a timer. Protect authored work, recovery data, changes since review and hidden selections. |
| 231 | Edit without managing drafts. | Save ordinary edits automatically. Keep unsaved work private on failure. Show recovery actions when needed, handle conflicting changes and prevent deletion until those edits are resolved. Leave conversation drafts alone. |
| 143 | Reuse work from tools. | Save a terminal selection or browser annotation to Library. Find it alongside project files and connected documents with @. |
| 238 | Keep just what I reviewed. | Redact a terminal excerpt or edit a browser note and save it without attaching or sending it. Check the exact text first. Close the tool and find the independent copy by origin in another conversation. Keep unselected output, page routes, screenshots and unapproved labels out. |
| 239 | Find context in one place. | Use @ to search saved and linked material, current project files and registered notes. Tell identical names apart. Choose a project path or an editable copy. A standalone conversation offers no project access. |
| 240 | Prepare a mixed message. | Select across filters, review the entire selection, edit one excerpt and remove another. Check the total with the existing draft. Recover from an oversized batch without losing text or silently dropping items. |
| 241 | Trust the destination. | Cancel and return to an unchanged draft. Refuse a stale note, unavailable project path or changed destination before adding anything. Reusing an independent copy never grants access to the original project. |
| 149 | Navigate a wiki inside a knowledge base. | Create a page, a child and a grandchild. Navigate with breadcrumbs and child links. Rename and move the parent without breaking references. Reject cycles. Show missing parents and duplicate identifiers. Keep project navigation unchanged. |
| 150 | Find pages by metadata. | Filter Markdown pages by two tags and a parent. Check exact tag matches against plain prose. Preserve unknown YAML fields and keep ordinary Markdown readable. Handle malformed frontmatter without rewriting the file. |
| 151 | Control what a page contributes. | Ask about one page, then explicitly include its descendants. Check that unrelated siblings, private metadata and sources outside the base stay out of the request. Opening a page or following a link leaves retrieval permissions unchanged. |
| 152 | Use my knowledge outside Rexy. | Open the knowledge folder in another editor. Read a Markdown page, follow a relative link and open an image. Change a tag and a paragraph outside Rexy. Reopen the base and find both edits. Keep existing plain Markdown usable without converting it. |
| 153 | Back up and restore a base. | Copy a base to another location and restore it in a fresh profile with no Rexy database. Recover the page tree, tags, attachments and links. Rebuild search locally. Verify that chat permissions and credentials do not travel with the files. |
| 154 | Use the same filters in chat and Library. | Select a base and find published pages tagged both runtime and agents under Architecture. Ask Rexy for the same set. Compare page identities and citations. Remove a source from chat access and repeat with a direct request for its ID. |
| 155 | Explore a base before reading entire pages. | Ask which tags and child pages exist under a section. Inspect one matching paragraph with its source. Verify that the tag counts, titles, snippets and links reveal nothing about excluded pages. |
| 156 | Move existing work into portable storage safely. | Convert a base with a shared note, a duplicate title and an image. Interrupt the conversion and restart. Verify every original, reference and membership before switching storage. Restore the original version if verification fails. |
| 157 | Change the structure without changing access. | Move a branch and inspect its old and new parent. Open a backlink and return to the same page. Confirm that existing chats retain their selected sources. |
| 158 | Use the same search in Library and chat. | Combine exact tags, status, a parent or branch and text. Names with spaces work in quotes. Ambiguous names and invalid filters show an error. Results have stable order and stale cursors require a fresh search. |
| 159 | Decide how much Rexy can see. | Excerpts remain the default. Choose Search pages for one message. Inspect tags, links, children and passages within the enabled selection. Exclusions apply to counts and direct reads. Turning off access stops further reads. |
| 160 | Ask Rexy for a specific edit. | Choose Edit pages for one message. Create a page, revise its body, change properties or move it. Require a current revision and access to every affected base. Reject stale edits and cycles. Restore excerpt mode after sending. No delete, export or grant tool is available. |

## Show and discuss

| ID | I want to… | Task |
| --- | --- | --- |
| 2 | Open a page in conversation. | Ask Rexy to show the local site. Ask again while looking at a particular section. |
| 3 | Point at something precisely. | Mark the headline for discussion. Check what Rexy would receive, then change your mind. |
| 11 | Refer to a Mac control privately. | Show which button you mean without sharing the whole window. Find out what would remain if you closed the app. |
| 77 | Check what Rexy can see before allowing any control. | Inspect the filter checkbox in one app window. Find out its current state, verify nothing changes and return to the live preview. |
| 78 | Change one selected checkbox without handing over my Mac. | Ask Rexy to turn on a filter. See what goes to the current chat, review the target and approve once. Compare the verified state with the results in the app. |
| 79 | Take back control before an action. | Ask for the reverse change. Switch tabs or stop before approval. Return to the preview and verify that the filter stayed on. A new action needs a new inspection. |
| 80 | Change a field and scroll a list with one approval. | Select a text field and a scrollbar. Check the exact replacement and position. Verify the app changes in order and the password field is unavailable. |
| 81 | Pause a sequence and keep my own edits. | Pause after one step. Resume without repeating it. If I changed the next field, keep my edit and offer a fresh inspection for the remaining work. |
| 19 | Experiment before editing. | Move two elements, rename a link and explain one change. Keep all but the last adjustment. Leave the source untouched. |
| 249 | Come back to the same workspace. | Switch chats and projects with a tool expanded, hidden or split. Reopen the chat after a restart. Keep the active tab and layout. Closing a temporary tab returns to the last tool I used, even after reordering. |
| 250 | Resume a browser preview deliberately. | Reopen a phone preview at its zoom and reading position. A restored address must wait for me to open it. Never replay a form, restore private URL parameters or scroll an unrelated page. |
| 251 | Move between notes on one page. | Annotate two distant elements. Use the site, then jump back to either note from the page. Keep other tabs’ notes and terminal output out of the list. Preserve moves, undo and redo. |
| 107 | Use the page between annotations. | Open a menu, type or scroll without ending the preview. Switch back to annotating and keep the same targets, notes and undo history. |
| 108 | Move a heading without covering the paragraph. | Make room in a stack or row. Switch to a free move for an intentional overlap. See the difference and undo it before sending. |
| 109 | Trust a move after the page changes. | Return to a scrolled page. Keep notes on their original elements, recover replaced targets and tell Rexy which moves should affect nearby content. |
| 58 | Resume a visual draft. | Move the headline and subtitle, rename the link and add a comment. Quit and reopen Rexy. Continue the same draft on the page without retyping the changes. |
| 59 | Recover just one selection. | Someone replaced the link while you were away. Find the saved note, try a different target and cancel. Choose the correct link and keep the other two changes. |
| 60 | Trust the preview as it changes. | Check the draft at phone and desktop widths. One element disappears. Find out which changes are still on the page and what a message would include. |
| 66 | Review several changes together. | Check four notes on one page. Identify the saved targets, live previews and requested wording. Share one original label and check what the message contains. Edit a note without leaving review. |
| 67 | Back out without losing my place. | Start reconnecting a saved note from chat, message context or the expanded preview. Try a different target and cancel. Resume where you started, with the same notes, draft and previews. |
| 68 | Reconnect one note and continue. | Reopen a page, reconnect a saved link and check the result in review. Reconnect a second note without disturbing the first. Try an unavailable page and recover. |
| 4 | Understand a problem before fixing it. | Find out why the heading wraps and what Rexy checked. Leave the site unchanged. |
| 24 | Find unfamiliar source. | The homepage says “Explore trails”. Locate the line that supplies those words without knowing the filename. Check that you found the live link and leave the chat untouched. |
| 54 | Compare uses of the same words. | The same wording also appears in an older version. Inspect both places, return to the first and continue a half-written message. Share only the line you choose. |
| 55 | Trust a search after a change. | A teammate moved the matching line while you were looking. Find it again, check the current wording and switch projects. Check where the next search will look. |
| 6 | Check an exact reference. | Inspect the line Rexy mentioned. Include the two relevant lines in a question and point Rexy to another project file without copying its contents. |
| 71 | Check a current claim. | Ask for recent news without a project. Check the cited pages and ask about one URL. Continue in a read-only project. |
| 72 | Inspect a rich reply. | Read a flowchart, open the relevant line of code, preview an image and compare the linked sources without leaving the conversation. |
| 98 | Understand a diagram as I read. | Ask for a TCP handshake with client and server notes. Read the arrows, directions and states inside chat and Reading view. Enlarge it in a narrow split, then return to the same draft. |
| 99 | Reuse the diagram in a document. | Copy Mermaid code directly from the diagram. Inspect the original, copy it again and switch back. Reopen the conversation and check both diagrams in a reply. |
| 100 | Know when a diagram could not be drawn. | Receive an incomplete or unsupported diagram. Read and copy the source. Keep using the rest of the answer without opening links or running code. |
| 73 | Compare and inspect an answer. | Sort a comparison by cost and return to the original order. Check the titles of two pages from one site, inspect an illustration and switch a flowchart to its source. |
| 74 | Understand the work behind a reply. | Compare a direct answer, research and a plan. Check the time, output tokens and speed next to Copy. |
| 75 | Reread a long conversation without losing my place. | Sort a table, expand its sources, scroll back through earlier diagrams, reverse direction and copy an earlier section. Switch chats and reopen the same history at the latest reply. Type a follow-up. |
| 113 | Keep writing while files load. | Drop an image, a short document, a long file and a damaged file together. Identify what is ready, fix only the damaged item, choose a section and inspect exactly what will be sent. |
| 114 | Return to a shared excerpt. | After sending, change the original file. Find the sent text by name, inspect it beside chat and use it in another question. Check that another conversation receives it only when you attach and send it there. |
| 115 | Know which items are still local. | Compare a project reference, a document excerpt and an image. Remove one, cancel a pending selection and check that no unselected content reaches the provider. |
| 95 | Ask about a document or image without a project. | Compare a photo, a PDF, a Word document, slides and spreadsheet figures. Check exactly which pages, slides, cells or pixels will be sent. Ask about details unique to the files. |
| 96 | Share just the relevant part. | Choose a section of a long document or a text entry in a ZIP. Keep the rest private. Repeat in a project alongside a source reference and distinguish the reference from the snapshot. |
| 97 | Recover from an attachment problem. | Start with a draft, add several files including one that cannot be read, fix the selection and try again. Cancel a preview, change chats and check that nothing was sent or lost. |
| 17 | Control what leaves my Mac. | Prepare a question with code, an image and a file reference. Leave the image out and check what the message contains. Compare with attaching a text file outside a project. |
| 61 | Check my attachments at a glance. | Keep four notes beside the page while giving it more room. Identify each note, the current link text and its requested replacement. Edit one comment and remove another without leaving the draft. |
| 62 | Manage a larger set without losing my place. | Add several files to the notes. Find the last file and an earlier note, check the full set and remove one file. Keep the question, goal and plan intact. |
| 56 | Know which copy I shared. | Two folders contain Menu.tsx. Refer to one file and quote the other. Revisit the selection, add a comment and check the draft after someone edits the source. |
| 57 | Fit the context to my question. | Your selection makes the message too large. Keep your question and comment, send a file reference instead of the code, and check the message before sending. |
| 20 | Make room for the task. | Give the site more space, check your notes and return to the conversation. |
| 63 | Find my place in a busy workspace. | Open eight files including two with the same name. Return to this chat after using another one, narrow the workspace and reopen Rexy. Identify the current file and switch to the other copy. |
| 64 | Keep reading while switching tools. | Select a passage, read further down and check another tab. Return to your place, expand the file and restore chat. Close and reopen the file. Find your selection and continue your draft. |
| 65 | Navigate files from the keyboard. | Reach a tab outside the visible group, cycle in both directions, close it and bring it back. Check the tab order, which file is active and what Rexy can change. |

## Decide and iterate

| ID | I want to… | Task |
| --- | --- | --- |
| 82 | Know what I have only drafted. | Attach a page move and an app note while a proposal awaits my decision. Check what will be sent, then return to the same diff. |
| 83 | Decide on the right change. | Compare two alternatives for the same file at laptop width. Comment on a line, request a revision, reject the first and apply only the one I choose. |
| 246 | Find a project edit by its purpose. | Browse Changes by request and file. Filter pending or applied changes. Search file paths and request text. Reach older decisions beyond the latest 32 entries without making chat startup scan the ledger. |
| 247 | Compare revisions before deciding. | See which proposal a revision came from. Compare two saved diffs for the same file at narrow and wide widths. With three or more versions, choose any pair. Open the intended version to act on it. No comparison changes the project or selects an edit for approval. |
| 248 | Return to a decision safely. | Open an older proposal, recheck the project, and reject it or request a revision. Keep a draft separate. Applying a different alternative must prevent a stale write. Direct edits and Library pages keep their existing permissions. |
| 84 | Check the result of a discussion. | Ask for advice without editing. Propose a change from the answer. Check what is on disk before and after the decision and return to the loaded preview. |
| 5 | Act on an explanation. | Tell Rexy “Make that change” without repeating the discussion. Try once with review first and once with direct editing. |
| 26 | Refine ordinary edits freely. | Revise the heading three times in conversation. Stay on the page and avoid repeated approval. |
| 30 | Change my mind about permission. | Leave a decision open, allow direct edits for future requests, then go back to discussion only. |
| 8 | Refine an exact change. | Ask for a revision to one changed line. Keep your other feedback separate. |
| 7 | Keep a proposal while exploring another. | Ask for another solution to the same line before accepting either. Keep a private draft unrelated to both. |
| 31 | Distinguish refinement from alternatives. | Make the title shorter. Then ask for two different options and explain which version is active. |
| 44 | Choose between visual alternatives. | See two hero layouts, refine only the second and keep your favorite without mixing the designs. |

## Guide work in progress

| ID | I want to… | Task |
| --- | --- | --- |
| 40 | Understand ongoing work. | While Rexy is busy, find out what has happened and whether anything needs your attention. |
| 218 | Follow a reply without losing my place. | Read an older answer while Rexy works. Identify the current step, its target when known and elapsed time. Watch the reply start and finish without jumping to it. |
| 219 | Inspect the work behind an answer. | Ask Rexy to check several files and research a topic. Scan the result, expand the activity and check the targets and outcomes in order. Distinguish a failed or skipped check from a successful one. |
| 220 | Tell a proposal from an edit. | Inspect the actions that prepared a change. Check whether it needs approval, was applied or was rejected. Reopen the conversation and check again. |
| 221 | Return to work that needs me. | Pause with a draft and follow-up waiting. Switch conversations, return, then resume or correct the request. Compare a connection loss with a provider failure. See what needs attention and what will be sent before acting. |
| 25 | Read earlier messages undisturbed. | Reread an earlier answer while another arrives. Catch up when ready. |
| 87 | Find my place in a long answer. | Skim the steps in a guide. Jump from the end to the implementation, then find how to run it. Read and copy the full answer without opening every step. |
| 204 | Jump back to a live reply. | Scroll up or jump to a previous message with and without a workspace. Use the centered arrow above the composer. Check the latest message is visible and following resumes. |
| 205 | Work with a structured reply. | Explore a DOT graph, inspect chart values, mark a checklist item and copy the result. Check original source and invalid examples stay available. Preview a project PDF and a video. Try a missing file and a link outside the project. Verify that opening a website requires a click. |
| 232 | Decide what to do next. | Receive a focused question with single or multiple choices. Change selections in chat or Reading view, keep them when resizing text, add an answer to my existing message, edit it and send it myself. A card cannot execute an action or send on my behalf. |
| 233 | Inspect the evidence. | Read a short answer first, expand supporting detail or inspect a proposed diff without applying it. Copy only the part I need. Ordinary answers stay simple. |
| 234 | Explore data in chat and Reading view. | Inspect a value on a bar, line, area or point chart, review the exact data, expand and export. Sort a comparison and copy or save the displayed order without altering the answer. |
| 235 | Reuse a visual explanation. | See labelled DOT edges, simple D2 flows and PlantUML interactions beside Mermaid. Inspect source, enlarge, export or save the diagram. Read a simple equation and inspect unsupported notation as source. Unsupported syntax remains copyable without dropping instructions or loading external content. |
| 236 | Preview supporting files. | Browse grouped images, audio, video, PDF and Office links without leaving the answer. Preview only on demand. A project change, missing file or blocked link must not expose another file. |
| 237 | Keep control of response content. | Copy a section or use it for a follow-up. Invalid, oversized or unfinished interactive blocks remain readable as source. Reading, restoring and previewing an answer never submits a message or performs a proposed edit. |
| 254 | Narrow a comparison. | Filter a reply table by visible text, sort the matches and open Reading view. Keep the same rows and order. Copy, save or add only those rows with their headings to an existing draft. Clear the filter or reset the view without changing the answer. |
| 255 | Compare numbers without another request. | Pick a numeric column to see labelled bars for the filtered rows. Keep signs, scale and exact values clear. Do not mix units, invent missing values or hide ambiguous rows. Switch back to the table. |
| 256 | Continue a checklist. | Mark tasks in either pane. Bring just the remaining tasks into a follow-up, or copy the current list and reset local changes. Preserve existing text and never send automatically. |
| 257 | Ask about a point in a chart. | Select a point and bring its series title, label and value into a draft. Keep the selection and Chart, Data or Source view when reading the same answer beside chat. Other replies keep separate state. |
| 258 | Inspect media without losing my place. | Choose a gallery item in chat and find the same item in Reading view. Enlarge an image, zoom and return. See the duration of a local recording before playing it. A switch of view must never start playback or fetch an image. |
| 259 | Read a linked project document alongside the answer. | Jump to a PDF page, enlarge it and continue on the same page in chat or Reading view. Inspect Office layout or select the extracted text. A missing file must have a way to retry. Keep the document out of the draft. |
| 260 | Follow a detailed diagram. | Click the drawing, zoom and fit it again. Keep the choice of drawing or source across panes, including in a narrow chat. Copy the original notation and export the drawing independently. |
| 261 | Point to part of a picture or PDF. | Enlarge a loaded image or page, drag around a detail and add a comment. See what will be included. Save or attach only the marked area and note. Clear the selection to use the whole preview. |
| 262 | Quote just the evidence. | Read a PDF page, Word passage, slide or sheet. Navigate by slide number or sheet name. Select text and save or attach just that passage. Know when text is unavailable. Never run formulas or include speaker notes. |
| 263 | Reuse a diagram from a reply. | Save a drawing or add its original notation to a follow-up from the drawing or source. Find it as a diagram in Library. Keep different diagrams from the same message distinct. |
| 264 | Carry my selection between conversations. | Save two parts of one response. Find a copy, navigate to the source message and reuse it in a different chat without opening the original file. Keep the existing draft. Require an explicit send. |
| 89 | Read a guide while asking questions. | Open an answer beside chat. Find the run command, ask a follow-up and keep the original example in view. Copy the full answer or only one example. |
| 90 | Return to the same part of a reply. | Expand a guide, switch tabs and chats, then come back. Find the original message and continue the draft. |
| 101 | Navigate as I read. | Start halfway down a long answer. Find my current section and jump to another without scrolling to either end. Distinguish repeated headings and return to the start. |
| 102 | Keep one answer beside chat. | Open the section I am reading alongside the conversation. Follow up, open a short answer too and return to the guide without losing my place. |
| 103 | Keep my bearings in a split window. | Narrow the reader, expand it again and find the same section. Return to that passage in chat. Check that the chat controls follow the answer I scroll to. |
| 252 | Tell my shells apart. | Name two terminals for their tasks, switch chats and return to the same shell. Keep names and shell state out of restored tabs. |
| 253 | Find earlier terminal output. | Find a past error, move between matches and annotate the selected text. Keep the search local to its terminal. Clear it without sending keystrokes to the shell or changing the draft. |
| 104 | Run a command beside my chat. | Open Terminal from the workspace or command palette. Start in my project or home folder. Switch tabs and conversations without losing running commands or mixing up shells. |
| 203 | Finish a shell session naturally. | Type exit or press Control-D in the shell. Check that only its tab closes. Exit with an explicit failure code to inspect the output and restart. Keep frozen output available while annotating. |
| 105 | Ask about terminal output. | Select text to annotate it or attach the visible screen. Check the exact snapshot and add a comment before sending. Keep the rest of the session private. |
| 116 | Point out related lines in moving output. | While a command prints progress, pick two lines with a private line between them. Check the command kept running and only the chosen lines reach the draft. |
| 117 | Ask for help without exposing private data. | Remove a value from a terminal excerpt, ask for a diagnosis and inspect the whole request. Edit the same attachment after closing its terminal. |
| 118 | Recover from a long capture. | With a draft already started, try to share a full screen of logs. Reduce it to the relevant lines and keep my original question. |
| 106 | Know when a shell has ended. | Review the last output and restart explicitly. Closing the tab ends the shell. Reopening the app or moving a conversation must never replay commands or restore a shell. |
| 38 | Correct the current task. | Halfway through a redesign, tell Rexy to use the existing component instead. Know which action changes the current task and what Return will do before pressing it. |
| 39 | Set aside a follow-up. | Ask for a check after the redesign finishes. Edit it while the task is paused. Cancel a second follow-up. Keep my place in the conversation. |
| 33 | Pause after a partial change. | Stop work after the first change. See what already changed and steer the rest without losing the completed edit. |
| 88 | Continue on my own terms. | Pause with a draft and follow-up waiting. Reopen the chat. Resume without sending the draft, or use it to change direction once. |
| 45 | Work on independent tasks. | While one project is busy, start a separate task in another. Find out which one needs you. |

## See the result and recover

| ID | I want to… | Task |
| --- | --- | --- |
| 12 | Know what actually changed. | Accept one suggestion, decline another and check the result against the source. |
| 32 | Stay in place after an edit. | Change a heading halfway down the page. Return from review, undo and redo without losing the section, tab or draft. |
| 41 | See what changed. | Make two refinements without preparing a screenshot. Compare the latest result with the original and with the previous version. Return to the live page. |
| 42 | Check another screen size. | Check the heading and link on a phone and return to desktop. Tell which viewport a comparison represents and whether the two views line up. |
| 43 | Recover an outdated preview. | Type in a form before a change. See why the page stayed open. Decide when to reload. Recover from a broken server without applying the change twice. |
| 110 | Follow a development build. | Change a heading while the server still shows the previous version. See when the page catches up. Compare the result without losing my place. |
| 111 | Keep control during a rebuild. | Keep working while a preview updates. Stop waiting, correct a failed build or check again without repeating the edit. |
| 27 | Understand the combined result. | After several refinements, explain what this chat changed overall and find the intermediate wording. |
| 28 | Undo a refinement. | Go back one version, bring the newer one back and check it tomorrow. |
| 36 | Undo one whole request. | Take back the last request that changed both wording and styling. Keep your earlier changes. |
| 29 | Restore only one part. | Restore the link while keeping the heading and a teammate’s changes. |
| 37 | Recover through conversation. | Tell Rexy “Keep the heading but put everything else from that request back.” |

## Return and resume

| ID | I want to… | Task |
| --- | --- | --- |
| 194 | Reach projects past a long history. | Start with months of chats. Find a pinned project, a recent project and an empty folder without scrolling through unrelated conversations. Open an older general chat. |
| 199 | Manage projects without risking my work. | Find projects above general chats. Rename, pin and remove a project. Cancel removal, then remove the active project. Check for running jobs. Reopen its folder and verify the original files and conversations. |
| 200 | Find one conversation without losing my place. | Open Search from the sidebar or keyboard. Type on the first visit without waiting for history previews. Keep the sidebar available. Narrow to a project, open a result and come back to the same search. From Library and from a draft, check that Escape returns to where you started. |
| 210 | Find a saved or linked artefact without knowing the chat. | Switch from Conversations to Artefacts with the same phrase. Filter by type, origin, project and date. Find notes, saved code, shared files, images by name and linked diagrams. A saved copy wins over the same linked item. Open the Library item, follow its source if available, or go Back to the same selection. |
| 211 | Keep Search responsive and private. | Open Conversations without reading the Library. In Artefacts see saved results while linked items load. Switch connections or remove a source during discovery. Only eligible results remain. Switch scopes without losing focus, opening a stale match or starting a hidden scan. Open a saved and a linked result, then use Back to recover the query, selection and keyboard focus. Return opens the same result if it is still available. See edits made during the visit. Return to Artefacts without rescanning unchanged chats. A new reply in an unread chat must appear on the next visit. No search grants model access. |
| 212 | Diagnose a slow reply. | Enable local tracing and send a message. Follow admission, model attempts, tool execution and the final reply together. Check a failed or stopped turn and verify that no message text, tool arguments, results or identifiers leave the app. |
| 209 | Tell similar conversations apart. | Compare titles, excerpts, projects and activity dates. Show only unread, pinned chats, then clear the filters without losing the text. Sort by oldest first or title. Check a narrow window and a project with archived conversations. |
| 195 | Tell similar destinations apart. | Find a project by the end of its name. Distinguish two same-day conversations with the same title. Move the intended one to a similarly named folder. |
| 196 | See where I landed. | Open an older conversation from Search, return from Library and reopen the sidebar. Scroll away while another chat updates. |
| 197 | Manage a range across screens. | Select 30 chats, scroll beyond the first one, check the project and count, and cancel. Try a different group and verify the selection. |
| 198 | Recognize the same row at different widths. | Resize the sidebar with Library selected, then with an unread reply, a draft and a pinned chat. Distinguish selection from new activity. |
| 208 | Locate a slow interaction on this Mac. | Run a local collector. Confirm that setting only the endpoint or only the switch exports nothing. Enable both, search, scroll, switch tools and edit a page. Check timings without exposing prompts, filenames, URLs or terminal input. |
| 9 | Resume an interrupted draft. | Leave a message and notes unfinished, switch chats and quit. Continue after reopening. |
| 1 | Resume yesterday’s work. | Find yesterday’s project, discussion, provider, page and outstanding decisions. |
| 34 | Understand the state of a reopened chat. | Determine what Rexy can change now, what it changed already and what still needs your decision. |
| 10 | Find a discussion from memory. | Find a phrase that might be in an old answer or an unsent note. Go straight to the matching message or attachment and return to your draft. |
| 21 | Delete a conversation permanently. | Start to delete the wrong conversation and cancel. Delete the intended one. Check that the other chat, draft and project files are intact after reopening. |
| 69 | Find the next reply. | Start a new chat, leave while Rexy replies and return later. Tell which chat is open and which still needs reading. |
| 70 | Organize several chats together. | Select a range in either direction, exclude one conversation, pin the rest and cancel a bulk deletion. Keep your place and draft. |
| 22 | Recover when work stops. | After an interruption, work out what happened and finish once. Keep the next draft intact. Check that reconnecting alone does not retry. |
| 93 | Use a small control without aiming at its symbol. | Open two tabs. Close one near the edge of its close button. Clear a search without leaving it, then close search. Edit or remove one attachment without opening its neighbor. Tell which actions are available before clicking. |
| 94 | Explore details without losing my place. | Open and close a section using its title, the space next to it and the keyboard. Check which sections are open. Use an action inside an open section without collapsing it. Start a project chat without toggling its group. |
| 23 | Use the app with a keyboard and larger text. | Repeat the search, annotation and review tasks in a narrow window without a mouse. |
| 76 | Leave a dialog without taking its action. | Open search, an enlarged diagram and a deletion confirmation. Click the surrounding window in each case and return to your original draft. |
