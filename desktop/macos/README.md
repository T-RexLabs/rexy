# Rexy Desktop for macOS

This development build puts a real Rexy conversation beside a resizable workspace. It uses SwiftUI, AppKit, WebKit and the terminal’s Flight Deck palette.

Use the [desktop user stories](user-stories.md) to evaluate a build from first launch through review and recovery.

See [installation, upgrades and release packaging](release.md) for the Homebrew formula and optional archive checks.

## Run locally

Use macOS 14 or newer, Xcode 16.2 or newer, Rustup and Python 3. For terminal tabs and native Mermaid rendering use Swift 6.2 or newer (Xcode 26 or newer). Earlier compilers retain basic flowchart previews and omit Terminal. Run from the repository root on the desktop branch.

~~~sh
desktop/macos/build.sh
open build/Rexy.app
~~~

The script builds the Swift app, Rexy server, task checker, sandboxed Lua runner and local Tree-sitter helper, generates a Dock icon from the chat avatar and signs the bundle locally. To run the Swift package in Xcode, open `desktop/macos/Package.swift`. Set `REXY_DESKTOP_SERVER` and `REXY_DESKTOP_HIGHLIGHT` to the absolute paths of the matching helpers in `build/Rexy.app/Contents/Helpers`. Only the unbundled executable uses these overrides. An installed app always uses its bundled helpers.

The default ad hoc signature changes when you rebuild the executable. If the new build cannot access a saved key, Rexy opens the saved messages locally. Choose **Reconnect** and **Test connection** to request access to the key. Cancel to continue reading or drafting. If macOS lists Rexy as enabled but Rexy Settings still reports no Accessibility access, remove the old entry in the system permission pane and add the current `build/Rexy.app`. To use an installed signing identity across builds, run `REXY_DESKTOP_SIGN_IDENTITY="Apple Development: Your Name (TEAMID)" desktop/macos/build.sh`.

For local performance investigations, see [OpenTelemetry diagnostics](performance.md). Development builds require both a collector destination and explicit enablement.

## Try the workspace

1. Choose **New chat** (⌘ N) to start without a project or tabs. Type a message and press Return. Shift-Return adds a line. If you have no connection, choose **Connect to send**. You can cancel setup and keep typing. After setup, press Return to send. To start in a folder, choose **Open project** (⌘ O) or **New project**. The plus beside a project starts a chat there. Choose **Show workspace** (⌥⌘B) for **New tab**. Search for a tool or open tab, or enter a web address. Use the arrows or Control-P and Control-N to select a result. Return opens it. Escape or the × returns to your last tab or draft. The plus in the tab strip opens the same view. Hide and show the workspace to keep your tabs. Closing the last tab returns you to chat.
2. Start a local development server in a Terminal tab or another app. Open Browser, enter its address and press Return. Use the address menu to remember the origin for this project. **Project Preview** in the workspace picker reopens it without storing the path, query or fragment. Press ⌘ T to open another page. Each browser has its own WebKit view, navigation history, address, viewport, zoom and annotation history. Links that request a new tab open beside the current one. Tabs in the same conversation share a temporary website data store.
3. Choose **Annotate**. Pause over an element to see its role, dimensions and text or layout styles. Click to select it. Hover and selection stay local. Select **Comment** or press Return for a note beside the target. Drag an element or a corner to preview a move or resize and add it to the draft. Arrow keys move the selection by one unit. Hold Shift for ten. Select another element to keep working with both changes visible. **Original** hides the selected change. **Preview** restores it. Undo and redo act on one gesture at a time. Undoing the last change on a target keeps an attached comment. Hold Option over another element to measure spacing. Use **Inspect** for layout guides and navigation to a parent or child. Use the floating palette for comments, rectangular regions and undo or redo.
4. Choose **Phone** or **Tablet** below the page to constrain the viewport to 375 or 620 points, limited by available width. The zoom menu changes WebKit page zoom. Attachments use CSS pixels. Changing the pane width or device preset remeasures each visible element. An element that disappeared or changed becomes a saved snapshot. Zooming, navigating or exiting annotation mode leaves snapshots in your draft.
5. Collect several notes across tabs. The composer shows up to four attachments. A clock marks a saved selection. For larger sets, choose **+N more** to go to the first hidden item. Choose **Context** in chat, the note count below the preview or **Review Message Context** (⇧ ⌘ I). The numbers match the page pins. Locate, edit or remove a note. Include original labels only when needed. Expand **Message text** to check the text and coordinates. You can keep typing in the composer during review. **Done** returns to the conversation. Draft notes stay in **Context**. The **Changes** badge counts proposals awaiting a decision. To inspect a local diff without applying it, use **Changes → More change actions → Open Patch File**. Choose **Set up review** or **Propose changes** to start a review. Offline, the action is available only for one dragged web element. For file notes, regions, resizes or multiple annotations, connect a provider before you collect the notes.
6. Choose **Workspace → Project Files** to browse the current project. In a standalone chat, choose **Attach Files to Message** to keep the chat in place, or move the chat to a project to browse its files. Files open in separate read-only tabs. Use the filename filter and breadcrumbs to browse folders. The file footer contains Find, the line field, available symbols, reload, wrap and copy. The lock identifies the file preview. Chat permissions control whether Rexy can edit the project. Symbol navigation recognizes common declaration patterns. Use the paperclip to attach a project file reference. To include code, click a line number and Shift-click another, then choose **Attach lines…**. Switch between **Selected lines** and **File reference** without losing your comment. **Edit excerpt…** reopens the attached snapshot. To use newer code from disk, remove the old excerpt, refresh the file and select the lines again. Narrow panes hide the folder list until you toggle it. Use **Refresh folder and file** to read changes from disk. The file list skips hidden entries and symlinks. If an attached or closed file is unavailable or its path has changed, Rexy keeps the current tab and draft. The viewer reads regular UTF-8 files up to 1 MiB. Viewing a file or patch never attaches its contents to chat.
7. Choose **App Window** to bring a running Mac app into the workspace. See below for sharing permissions and controls.
8. Switch conversations and return. The app keeps tabs and drafts in memory for the open project. Drag the column dividers to resize or double-click to reset. Use the two-arrow control to expand the workspace or the sidebar control in chat to hide it. Closing a tab preserves its attached notes. Switching between saved providers keeps the chat, draft, attachments and open tabs together. Offline test sessions and Rexy configuration use separate histories. When you quit, Rexy saves attached notes and drafts on this Mac. Finish any open note before quitting. When you reopen Rexy, it restores the last available conversation without sending the draft.

### Analyze data with Code Mode

Ask Rexy to follow references or filter records across files. It can use [Code Mode](../../docs/rexy.md#code-mode) automatically or on request. Expand the activity above the reply to check the individual reads. The host keeps the original read results locally. The model receives the program’s selected result and read references. The program can still select sensitive text, so share only sources you want Rexy to use.

Ask for totals from CSV, TSV or JSON Lines, including records that span several file reads. If you resolve a tie in a follow-up, Rexy can reuse the selected calculation after checking each input file. Expand **Reused verified result** to see those checks. A version check reads the file locally to compare its contents. It does not send the rows back through Lua.

Each program can read from one source family. Project files require a project. Public web requests use the existing web tools. Library queries require **Search pages** or **Edit pages** for this message and stay within the selected pages. **Excerpts only** grants no query access. Lua cannot edit pages or files, run shell commands or control windows. Ordinary tools still work when the runner is missing, its sandbox check fails or Code Mode is disabled.

### Reuse work in another conversation

Use **Search** (⌘ K) and select **Artefacts** to find saved or linked items on the current connection. Filter by project, type, origin and date. Paste a `rexy-item#` reference to jump to Artefacts. Return opens the item in Library. Back restores Search. Right-click a result and choose **Open source** to visit an available original conversation.

Open **Library** from the sidebar or command palette. Search across the current connection. Combine project, type and knowledge base with **Filters** for ownership, origin, chat availability, dates, tags and status. Created and modified dates refer to the local copy. Links use the message date when available. Open an item to read it in the main window. Back restores the previous search and scroll position. Select a conversation to return to chat. Saved items appear first while Rexy checks visible conversations for linked items.

Choose **Manage storage** to inspect the largest items, saved copies, shared pages or copies with unavailable chats. **By base** includes each shared item in every base that uses it. The total counts the files once. Original files and chat history are outside this total.

**Retention** defaults to **Keep everything**. Preview copies last edited more than 30, 90 or 365 days ago. Choose **Save preference** to remember the interval on this Mac. Review excludes authored pages, items in bases and copies that need recovery or repair. Nothing expires automatically. Select copies and confirm **Delete from Library** to remove them permanently. The original conversation or imported file stays intact. A visible chat can still supply a link. Use **Remove from base** to keep the Library copy.

Choose **Add → Import files** to keep local copies of images or text extracted from text files, PDFs and modern Office documents. Select several files at once. Rexy identifies files it could not import. Extract ZIP entries separately before importing. In Project notes, **Save a copy** keeps the selected passage in Library. Subsequent changes to a copy leave the source file unchanged.

Choose **Add → New note**. Enter a title and select Library only, an existing base or a new base. Cancel leaves no empty note. Edits to local notes and saved text copies save automatically. Use Command-Z to undo typing. Editing a saved copy leaves the original message intact.

Use **+ → Context** or type `@` at the start of the composer or after a space to open the attachment picker. Use ↑ and ↓ or Control-P and Control-N to preview matches. Return selects an item for a batch. Escape cancels.

- In a project, search Library, project files and registered notes together or choose one source. In a standalone chat, the picker searches Library only. Use **Files** in the composer menu for files from elsewhere on your Mac.
- For a project text file, **Path only** adds its relative path. **Copy text** includes a reviewed excerpt. Edits here change only the attachment. For notes, use exact text to find a passage or browse the collection with an empty query.
- **Selected** shows the batch in attachment order, even after you change the search. Check the message size, including your draft, before choosing **Add to draft**. If a registered note changes, choose **Remove and refresh**, check the latest text and select it again. The other selections remain.
- Bookmark a reviewed terminal excerpt or browser annotation to save its message text without adding it to the draft. Remove any private lines first. A browser copy includes the site origin and the details shown in the preview. It omits the page path, query and screenshot. Include the original label only if you want to share it.
- **Linked** items come from visible conversations on the current connection. These include sent images, document excerpts and diagrams. Rexy uses the submitted content. It does not reopen paths, fetch remote images or give the destination chat access to another project.
- **Save to Library** keeps a separate local copy. Use the bookmark under a reply to save it or choose one heading. Right-click a heading, code block or diagram to save it directly. Choose the bookmark in a linked preview to keep a copy. Delete saved copies from the item menu. Deleting the source chat removes its links. Saved copies and copies already attached to other messages remain.
- Choose **Library only** or a knowledge base. **New page** can go at the top level or under a parent. **Open saved copy** takes you back to a previously saved page. **Use saved copy** adds the edited copy to another base. **Append to page** adds the original answer or selected content at the end of a text page. All bases that share that page see the edit. Use the link below the reply to open it.
- Choose **Add to draft** for one item or **Select** for several. If a reply is too long, choose the part to attach. Review the draft before sending. You can export the complete item or copy a reference from the item menu. Paste the reference into Library search on the same Mac and connection to locate it. Click the conversation name to open the original message.

### Read registered Markdown notes

In a project conversation, open **Library → Project notes** or use **Project Notes** in the command palette. Choose a registered collection and browse its documents or search their text. The search matches exact text, including case. A match opens the closest enclosing section. Use the menu above the preview to select a section, a block or the whole note. Long selections have a second menu for choosing the part to attach.

**Add to draft** checks the source revision again and copies only the displayed text with the collection name, relative path and selection label. If the note changes, reload it and review the new selection. An attachment stays as a snapshot after that point. Review the draft before sending. Browsing does not give the model access to the collection.

Desktop reads [user-configured collections scoped to this project](../../docs/rexy.md#named-markdown-knowledge-directories) when loaded by the server, plus the project registration created with the terminal’s `/knowledge init` in the default Rexy state directory. Refresh after registering a project. Reopen the project after changing user configuration. Desktop does not load a project's Lua settings, scan unregistered directories or look up registrations in custom terminal state directories. This feature is unavailable in standalone chats.

### Manage remembered facts

Choose **Manage Memory** from the conversation menu or command palette. Check the header first. Personal memory applies to chats without a project. Project memory applies to chats in the named project. Each connection has its own local state. Moving a chat does not move its facts. The desktop and terminal use separate state directories by default.

- In **Saved**, add a short fact (up to 4,096 UTF-8 bytes), search, edit or forget it. Shared facts are read-only. Confirming **Forget** stops future retrieval and removes sharing grants. Previous messages and saved requests keep their copies.
- In **Draft matches**, check which facts match your unsent message. The preview runs locally. Rexy may include matching facts automatically when you send. The configured memory policy controls retrieval and optional capture of messages beginning with `Remember:`. By default, capture is off and up to four facts can match.
- In **Last request**, inspect the fact versions included in the latest saved model input for this chat. The count beside token usage opens the same view. The input budget can reduce the number of matches. A request already in progress can still contain an older version.

### Create or update project notes

Choose a registered writable directory in the project. You can edit notes by hand even when Rexy has read-only access. A read-only directory stays read-only.

- To keep a decision from chat, right-click the reply and choose **Save to Project Notes**. The bookmark menu also lets you choose a single section of a reply. Choose **New from reply** or select an existing note and choose **Append reply**.
- To write directly, open **Library → Project notes**. Choose **New note** and enter a relative path such as `decisions/dispatch.md`. To revise a note, choose **Edit note** or select a heading or block and choose **Edit selection**.
- Use Command-S to save directly. **Compare** is optional. Saving leaves the agent’s file permissions unchanged and does not enable matching for the new revision.

Each new note or replacement can contain up to 16 KiB of Markdown. For longer notes, select a smaller section in a file of up to 256 KiB. Editing covers the selected range even if it spans multiple attachment previews. If the file changed during review, **Compare latest** shows the current file beside your draft. Merge external changes before applying. For a changed section, use **Copy draft and reload**, select the section again and review the new edit.

### Match project notes in a chat

Open **Project notes** and choose a document. Turn on **Match whole note** to include relevant passages from this revision in this chat. The switch covers the full note even when the preview shows one section. Each project chat and connection needs its own selection. The index stays in memory. Only the relative reference, revision and citation position are saved locally for matching and source checks.

Open the source name above the composer to see which passages will go with the next message. Uncheck a passage to leave it out. A manual attachment from the same note takes priority. Use **Enabled notes** to review or stop matching one document. Use **×** to turn off all retrieval in this chat.

The server checks each matching note again before sending. If the note changes, open **Check project notes**, review its new contents and enable the new revision. Rexy skips unavailable versions. Select the relative path on a sent message to see its exact passage and check the current revision. The original passage stays in history even when the source changes or access ends.

### Use knowledge bases

1. Open **Knowledge bases** in Library. Choose **New base** and give it a name. Existing collections appear here.
2. Choose **Add → From Library**. Check the items and choose **Add**. For linked items, **Save and add** creates local copies. Cancel keeps the base unchanged. Images require manual attachment.
3. Choose **Ask this base** for a conversation beside your Library or check individual sources and choose **Ask selected**. A filter can hide selected sources. **Ask selected** includes only visible selections. Clear the search to see them again. The previous conversation keeps its draft and settings.
4. To keep working in the current conversation, use **Use in this chat** in the base menu. Choose **Chat matching** for this conversation. **Keywords + meaning** also checks related English words. Ordinary new chats start with retrieval off.
5. Type a question. Open **Excerpts only** above the message field to inspect matches or leave out a source. In full chat, open the collection name. Send shares the selected excerpts in the message. Open **Full request** afterwards to check the text. In full chat, use **×** on the collection to turn off retrieval.

For new messages with Library excerpts, select **Source** under the answer to see the sent passage in the page’s Markdown. The link identifies input sent to the model. It does not certify the answer. After edits Rexy flags the revision and highlights only an unambiguous match. Expand the excerpt in the question to see the original text even after removal. Older messages without a local link still show their excerpts.

Open the source name above a Library discussion to see which items Rexy can use. Select an item to read it. Browsing does not grant access. When you ask about a single source and no words match, choose **Include first excerpt** to preview the opening passage if it fits. Editing the question resets this choice. A branch or base with no matches sends no excerpts.

To share one passage, choose **Edit**, highlight the text and choose **Ask about selection**. For a document outside a base, choose **Ask Rexy**. For long documents, select a part and choose **Ask about this part**. These actions put a removable copy in a new draft without enabling a base. Nothing goes to the provider until you send.

Choose **Hide discussion** to make room for the document, then **Show chat** to return. Asking about the same sources reopens the discussion. Asking about different sources starts a separate chat. **Open in full chat** continues the discussion outside Library. **Close discussion** keeps Library open and restores your earlier chat and draft. Sent discussions remain in the sidebar.

Use the item menu for **Rename**, **Edit** or **Duplicate as note**. A duplicate has independent text and no subpages. Edits to a shared page appear in all its bases.

Check several items and choose **Organize** to change the visible selection. **Add to base** shares the same items. **Move to base** also removes them from the current base. **Remove from base** keeps each saved item in Library. **Delete from Library** permanently deletes the saved items from all bases. Children outside the selection remain in place. If their parent is missing, add it back to the base or choose another parent in **Properties**.

Select a base from **All bases** or open it from **Knowledge bases**. Both routes support filters such as `tag:field tag:routes status:published under:"East station"`. Use `parent:` for direct children. Use a page ID when two pages have the same title.

To ask Rexy to search beyond the excerpts, open the source chip and choose **Next message → Search pages**. Choose **Edit pages** for direct changes to the enabled Library pages. A selection restricts both options. Start from the full base to create a page. Project file access remains separate. Choose **Revoke page access** during a request to stop further calls. Completed edits stay in place. The next message returns to **Excerpts only**. See the [query contract](knowledge-contract.md) for limits and examples.

For example, “Where can I park my bike?” can find a note about bicycle storage. The preview shows the related words. Related terms can have different meanings. Check the excerpt or switch to **Keywords only** if the match is wrong.

Rexy uses the English word embeddings on this Mac to compare words and the average vectors for passages and questions. It keeps the index in memory for the active chat. It does not send drafts or saved text to an embedding service. The index covers up to 8,192 passages and 8,192 known words. A lookup compares up to 24 distinct draft terms by meaning. Keyword matching still uses the complete draft. If a vector is unavailable or the index reaches its limit, keyword search still works. Exact matches take priority, including terms with numbers.

Rexy matches words in the draft against saved text locally. It skips common English words and words shorter than three characters. It searches up to 4 MiB across enabled notes and saved copies, with project notes first, and selects up to three passages within 1,600 UTF-8 bytes and the remaining message space. Images require manual attachment. Explicit change proposals use their own review context. Collections do not grant file access or search other chats automatically.

Removing a member or deleting a collection keeps the saved items. Deleting a saved copy removes it from its collections. Turning off retrieval stops new excerpts. Previously sent text stays in conversation history and may still inform replies.

### Organize and back up knowledge

Choose **Pages** to show or hide the outline of a knowledge base. In narrow windows it opens over the workspace. Use the up and down arrows to move focus, left and right to close or open a branch, and Return to read a page. Right-click a page to add a subpage or change its properties. A warning marks a missing parent or a cycle. Use **Properties** to choose a new parent.

The outline includes the whole base, even during a search. **Back** and **Forward** retrace page visits in the current Library window. They remember the section of a Markdown page. Following another link after Back starts a new path. **Back to results** returns directly to your filters, position and checked sources. If Pages is hidden, use **Results** after following a link. If you started in Search, use **Search results** to return there. Browsing pages does not change which sources you ask about.

Open a page from Library or a base. If a page belongs to several bases, use the base picker in the page header when browsing all bases. It determines which links and children you can follow. **Add subpage** creates a child. **Properties** changes the parent, tags, status or description. Choose **No parent** to move a page to the top level. A shared page has one parent across bases. **Filter** combines all selected tags, status and descendants of a parent. **Under** excludes the parent itself.

Choose **Sections** on a knowledge page to find a heading. Type part of its name, use the arrows and press Return. Numbers follow the order in the document, even when you filter. Choose **Top of page** to return to the start. In **Preview**, choosing a section moves the insertion point there. Otherwise, returning to Edit keeps your selection.

Use **Edit** to write Markdown. Choose **Style** to change the current paragraph or selected lines to **Body** or **Heading 1** through **Heading 6**. Use Command-Z to undo the change. The other toolbar buttons apply bold, italic, code, a list or a quote. Command-B and Command-I work in the body. **Properties** expands below the title and keeps your current reading or writing view. Rexy saves the text and properties together. Choose **Done** to return to the rendered page. After an interruption, open **Edit** to resume from the last local checkpoint. If a save fails, choose **Keep changes on this Mac**. Open **Edit** again or choose **Source health → Review changes**. Recovery data stays out of search, model input and base backups. Resolve unsaved changes before deleting the page.

When a file changes outside Rexy, use **Compare latest**. Review the current file or your changes beside the editable result. Rexy combines independent changes and asks which version to use for conflicting text or properties. Review **Result properties** and choose **Save result**. If the file changes again, compare again. **Back to editing** returns to your changes. **Save a copy** creates an independent note.

Choose **Source health** below the results to check all saved pages or the selected knowledge base, including pages hidden by search. **Edit link** selects the missing page reference. Use **Link page** to replace its destination. **Edit properties** lets you change a missing parent or break a cycle. Use **Show in Finder** to correct unreadable files, then **Check again**. To restore a missing file, select the matching page or image from a base backup. Restoring a shared file affects every base that uses it. Rexy never overwrites an existing file during restore.

Type `[[` in a page or select text and choose **Link page**. Search this base and use the arrow keys and Return to insert a relative Markdown link. Escape closes the picker. You can also use **Copy Markdown link** in the item menu. Follow the link or use **Backlinks** to return. **Ask → This page** and **Ask → Page and subpages** start a chat with a fixed set of eligible text sources. New children do not join an existing selection automatically. The excerpt limits above still apply.

- Use **Show in Finder** to edit the managed Markdown file. Keep its filename and ID. Use **Refresh Library** to read outside edits. Import a plain Markdown file to create a managed copy. The original stays in place.
- Choose **Back up base…** in the base menu. Choose a destination and open the new folder's `index.md`. Copy the whole folder to keep links and images together. Backups contain the page text and authored metadata, including custom fields. Check them before sharing. PDF and Office imports include the extracted text only.
- Open **Knowledge bases → Restore base…** and select the folder containing `index.md`. Rexy gives the restored base a new identity and no chat access. Identical pages already in Library remain shared. A conflicting page ID stops the restore and leaves the existing copy intact.

See the [file format and query contract](knowledge-contract.md) for identity and migration rules.

### Use a terminal beside chat

Choose **Terminal** in the workspace picker or **New Terminal Tab** in the command palette. Each tab starts a local login shell in the project folder or, for a standalone chat, your home folder. Your commands run with your Mac account permissions, even when Rexy has read-only project access.

- Click the pencil beside the shell name to rename a tab. **Reset** restores the original name. With the terminal open, press ⌘ F to search earlier output. Use Return or Shift-Return to move between matches. **Annotate** reviews the selected match. Escape in the search field clears the search and returns to the shell.
- Select text and choose **Annotate**, or right-click the selection. With no selection, **Annotate** freezes the visible lines while the shell continues. Click a line, Shift-click to extend a range or Command-click to add or remove individual lines. Choose **Review**. **Back to live** discards the frozen view.
- **Attach screen** previews all visible text. If it is too large, pick fewer lines. In review, edit the copy to remove sensitive values and add an optional comment. Check the combined message size and choose **Add to draft**. Click the attachment to revise it even after closing the terminal. Only sending the message shares that copy with the provider. The model cannot type into the shell or monitor subsequent output.
- Switch tabs or conversations to keep the shell running. A clean exit closes that tab. A failed shell or a frozen annotation keeps the output available. Choose **Restart** to start a new shell. Closing a tab, moving its conversation to another project or quitting ends the shell. Tab history never restores a terminal.

### Edit text in a web preview

In **Annotate**, right-click an element or Control-click it. Choose **Edit Text** for a plain text element or **Add Comment** for a note. You can also double-click plain text or select the element and use **Edit text** in the footer. The menu can attach the selection, find its label in the project, select its parent, reset changes or remove a saved annotation.

**Preview** puts the replacement in the page and your draft. Scripts on that page can read the preview. Use **Cancel** to leave the page and draft unchanged. Editing works on supported elements with one text node of up to 1,024 UTF-16 units. Form inputs, editable regions and elements with nested markup are excluded. Use a comment for those elements.

You can preview several changes together. Undo, redo or remove a change before sending. When you exit Annotate, the page returns to its original text unless it has updated the element itself. Attachments remain in the draft. Sending the draft shares the replacement, note and selection details. It leaves project files untouched until you approve a diff.

### Move elements and use the page

**Make room** starts on. Drag down in a stack or sideways in a single flex row.
Nearby items shift only as needed. A second drag starts where the item appears.
Turn off **Make room** to overlap items intentionally. You can change this
setting for the selected move, undo it and check each move in **Context**.
Grids, wrapped rows and independently positioned items use free placement.
Rexy leaves other explicit moves in place. The preview does not edit project files.

Choose **Interact** to use a menu, type or scroll with the preview in place.
Choose **Resume** to annotate again. Click an attachment to return to an
offscreen element. If the page replaced the element, choose **Reselect on page**
and confirm the new target. Regions have no element identity and return as
saved notes. The close button exits annotation and keeps the draft.

### Resume an annotated draft

Click a live attachment to locate it on the page. A clock and **Saved** mark a snapshot from an earlier view. The draft keeps the comment, movement, size and proposed text. You can send a snapshot without reopening the page.

Open **Context** from chat or select the note count on the page to compare saved notes with live previews. Select the pencil to edit a note or include its original label. Expand **Message text** to check what will be sent. Select **Original label included** to stop sharing that label.

Click a saved attachment or choose **Reselect** in review. If the restored page has not loaded, choose **Open & Reselect**. If the page is unavailable, you can retry or cancel. If you closed the tab, open the site again first. Select the element or redraw the region. **Use selection** updates that attachment in place. An element already in use cannot take a second note. A changed label stays private unless you choose to include it.

When you start in review, confirming or cancelling returns to the same note. When you start in chat, confirming keeps the preview open. **Cancel** or Escape restores the previous layout and keeps your saved note.

### Move a conversation

Opening a project from the File menu or sidebar leaves the current conversation in place. Use the folder menu under the composer to move the chat. Select a listed project, **Move to Folder** or **Move to New Project**. Choose **Remove from Project** to return the chat to **Chats**. Moving a chat leaves other conversations in the destination intact. The conversation keeps its provider, earlier messages, unsent notes and browser tabs. File tabs close. A file excerpt becomes a reference to the previous project. Sharing stops.

You can also right-click an inactive chat and choose **Move to Project** without leaving your current chat. Rexy creates the destination session when you open the moved chat. If the destination uses a different connection, open the source chat before moving it. Rexy saves a local text copy of earlier messages in `~/Library/Application Support/RexyDesktop/ConversationMoves`. Before the first follow-up, **Preview context** shows the excerpt that Rexy will include with the message. It uses up to eight recent messages and 1,800 UTF-8 bytes within the message limit. Clear the context checkbox to omit it. When only an excerpt fits, **Quote earlier message** lets you search older messages and add a quote to your draft. You can also right-click an earlier message and choose **Quote in reply**. Prior tool results, image attachments and edit authority remain in the original session. **Open original review** returns to the source project for a pending decision.

### Conversations and controls

- Press Return to send or Shift Return for a new line. With no provider connected, Return opens setup and preserves the message for you to send afterwards.
- **+ → Goal** saves a goal locally and includes it with ordinary messages in that conversation until you clear it. A goal does not start a background task. **+ → Plan** asks for a plan with the next message. Remove it by clicking the **Plan once** chip.

- **Hide sidebar** is at the right edge of the project sidebar. **Show sidebar** appears at the left of chat when the sidebar is hidden. Use the right edge of chat to hide or show the workspace. **Expand workspace** at the right edge of the tab bar hides chat and the sidebar for a larger preview. **Restore panels** returns to the previous sidebar preference. Double-clicking a tab also toggles this view.

- In a project, press ⌘ P or choose **File → Quick Open…**. Type part of a name, an abbreviation or a path. For example, `home/Hero.tsx:42` opens line 42. Use the arrows to select a result and press Return. With the search field empty, Return switches to the previous file when available. Escape returns to your draft.
- Quick Open searches names locally. Opening a file does not attach it to chat. **Refresh files** picks up new files. The list shows the first 100 matches. The scan skips hidden items, symbolic links, package contents and common build and dependency folders. **Partial results** means the scan reached 50,000 entries or could not read some paths. Use ⇧ ⌘ O for the system file picker.
- To locate words from a page, press ⇧ ⌘ F or choose **Workspace → Find in Project…**. Type the words exactly as they appear on one line. Use **Aa** to match case. Choose a result with the arrows and press Return to inspect the line. Reopen search to compare another result. Escape returns to the draft. Choose **Attach lines…** to review the selection before adding it.
- Find in Project uses the same folders as Quick Open. It searches local UTF-8 text files up to 1 MiB each, reads up to 32 MiB and shows up to 100 matching lines. If the results are partial, try a more specific phrase or open a known file directly. The last opened search stays in memory with the conversation. Rexy does not send the search or results to a provider.
- Press ⇧ ⌘ P or choose **Workspace → Command Palette**. Type an action or part of its name, use the arrows and press Return. Escape cancels. Type `>` at the start of conversation search to switch to commands.
- **Suggested** follows the current chat, page or file. **Recent** keeps up to five command identifiers on this Mac. It omits unavailable actions and actions already suggested. **Review Changes** opens the pending edit for inspection. Approval stays in the review pane.
- Choose **Search** or press ⌘ K to browse conversations in the main window. The sidebar stays available. Compare titles, short local previews, projects and activity dates. Sort by newest, oldest or title. Choose a project or **No project**, search **Titles**, **Messages** or **Drafts**, and combine last activity with **Pinned** and **Unread**. **Drafts** includes unsent comments. **Archived** appears when archived conversations exist. Hidden conversations stay excluded.
- Use Tab and Space to open filters. **Reset** clears the filters and keeps the query. Use the arrow keys and Return to open a conversation at the latest matching message or return to a draft. Escape returns to the previous view. Reopen Search to continue with the same phrase, filters and selection. Closing the app clears this search state. Browsing loads a short sample from the first available message page for visible results. A phrase search checks matching conversations across message pages. Search reads local history without asking a model. Excerpts stay in memory.
- **Draft** marks unsent work. The sidebar uses the first line or attachment label to distinguish untitled drafts. Rename a draft to keep a specific title as you move it. The number beside **pending** counts proposals awaiting a decision. A draft belongs to its conversation and connection. Rexy stores unsent text, attached notes, images and the Plan option in a private local file under `~/Library/Application Support/RexyDesktop/Sessions/Drafts`. Restored attachments are snapshots. Live page selections and window sharing do not resume.
- Web annotations share geometry, proposed movement, size or replacement text, and your notes. They do not automatically share an image. With an image-capable model, use **Review page screenshot…** in draft review to review a still of the visible web content, including the current preview changes. The image excludes the Rexy controls and annotation pins. Check the image for private content before attaching it. Changes after capture do not update the image. Remove it and take another if needed. The provider receives it only when you send the message.

- In **Settings → Appearance**, adjust **Conversation text** from 12 to 22 points. **Use Default** restores 14 points without changing your browser address. Rexy keeps an existing size preference across upgrades. The preview uses the same heading, body and inline code styles as a reply. The composer, annotation notes, revision feedback and code blocks scale with the conversation. Controls, source files, diffs and web pages keep their own sizes.
- Right-click projects and conversations to pin or organize them. The sidebar keeps pinned projects first and remembers the recent order within each group. It saves project paths, conversation titles and activity times locally. Choose **Delete…** and confirm to permanently delete a conversation from this Mac. This removes its messages, drafts, saved tabs, and change history, including earlier visits after a move. Applied changes stay in your project files. There is no restore action. Renaming a chat in another project updates the sidebar immediately. Rexy saves its title to the server when you open the chat.
- **Projects** lists pinned and recent folders above **Chats**. Use **Search** to filter conversations by project or **Find Project** in the command palette to find a folder by name or path. The chevron reveals its conversations and **+** starts a chat there. Choose **Show all** for a longer range, or right-click a heading to search that group.
- New chats appear below pins. The orange dot marks an unread reply. Shift-click to select a range within one group. Command-click to add or remove a chat. Use the selection menu above the list or right-click a selected chat for shared actions. Escape clears the selection.
- Online chats can use public web search and fetch when enabled. Expand **Sources** below a reply for page titles and domains. Rexy uses saved web results when available. It falls back to link text or the page address without a new request. A link alone does not confirm that Rexy read the page.
- Open project file links such as `[Readme](README.md#L7)` in the workspace. Select a table heading to sort ascending, descending and then restore the original order. Rexy draws complete Mermaid blocks locally in chat and Reading view. Choose **Copy code** to copy just the original Mermaid text, **Source** to inspect it or **Expand diagram** to zoom. **Fit** restores the whole drawing. Escape returns to the reply. A block that fails validation or exceeds 16 KiB stays available as code. The native renderer ignores custom styling and interactive links. Choose **Load image** to request a public HTTPS image from its source. Opening a chat does not download previews. Click a loaded image to enlarge it.
- The footer beside Copy shows the available measurements. Elapsed time covers the turn. Generation speed uses the provider’s output tokens and generation time.
- When you open a project, Rexy returns to the last selected chat for the connection if it is still available and visible. Otherwise it opens the most recently active visible chat or starts a new one. You can still select a chat in **Archived conversations** or choose **Restore Hidden Chats** from the project menu.
- Open or close details by clicking anywhere on the disclosure header. With the header focused, Space toggles it, Right opens it and Left closes it. Tab moves to the next control. Actions inside the section work independently.
- Use the **…** menu in the project row to rename the project in Rexy, pin it, reveal its folder or remove it. Removal closes its terminals. If the project is active, Rexy opens a standalone chat first. Files and saved conversations stay on this Mac. Open the folder again to restore the project.
- Show an empty workspace and choose a tool. Closing the last tool brings back **New tab**. Close **New tab** to hide the workspace. A tool opened directly from chat returns to chat when you close its last tab.
- When you return to a conversation, Rexy restores its workspace layout. Close a temporary tab to return to the last tab you used. If you quit the app, only restorable tabs return. Shells and their search history stay out of saved workspaces.
- When tabs overflow, the tab count opens a list of all tabs in order. A checkmark identifies the current tab. **Workspace → Go to Tab** lists the same destinations. Drag visible tabs to reorder them. Middle-click closes a tab.
- With page notes attached, use the speech bubble beside zoom to jump to a note on this page. You can do this while interacting with the page. Choose **Review all attachments** to see notes from other tabs and other files in the message.
- The file preview remembers the first visible line and the selected range separately. Click the range to return to the selection. An explicit line jump takes priority. Reopen a closed file to return to its place in the tab order. Saved positions use line numbers and can refer to different text after a file changes.
- Desktop can restore up to 32 tabs per conversation. If the active tab is beyond the first 32 restorable tabs, Rexy saves the first 31 and the active tab. Rexy skips missing, unreadable and out-of-project files. If the selected project file is missing at restore time, Rexy selects the next available tab or the previous one at the end of the list.
- In **Find in file**, use **Previous match** and **Next match** to cycle between matching lines. The arrows are disabled when fewer than two lines match. Escape in the search field or **Close find** clears the search and hides the bar.
- **Reopen Closed Tab** restores an unsubmitted browser address as editable text. It only reloads a page if the address still matches the loaded page. Rexy removes queries and fragments when saving browser addresses to disk. Restored tabs keep the viewport width and zoom and wait for **Open Address**. Rexy restores the vertical position only on the same address without a query or fragment. **Clear Recent Sites** in the browser menu or **Settings** clears suggestions across all tabs and conversations. It leaves open pages and saved tabs intact. Window capture always requires a fresh selection.
- Choose **+ → Files** or drop files on the composer or **Chat files**. Ready files go into the draft. Selecting a file never sends it. In a project, ordinary project files attach as relative paths. Rexy can read them with project tools. The **Project files** tool browses that folder. **Chat files** works with or without a project.
- Select a document card to inspect the text beside the conversation. **Edit excerpt** changes the draft copy only. Check **Context → Message text** for the exact current message, including file names and notes. Images appear separately. The preview excludes history and other context added by the server.
- **Needs attention** lists unreadable files and items that need a choice. Retry a failed file or discard it. Ready files stay in the draft. Select a page, slide, sheet or part, or all the text when available. Choose **Add to draft**. Only attached items are saved across restarts. Finish or discard pending choices before sending.
- Word (.docx), PowerPoint (.pptx), Excel (.xlsx) and PDFs share extracted text. Excel shows stored cell values. Formulas do not run. Formatting, embedded images and scanned pages need a separate image. Export older Office files to a current format first. ZIP starts with a file list. Select one readable text entry to share its contents instead. Nested packages stay closed.
- Select **View attachments** on a sent message or open **Chat files** from New tab. Filter by name, inspect a sent excerpt and choose **Show message** or **Add to draft**. Shared text comes from the original message even if the file changed. After a restart, Rexy loads the image sent with the original message from local history when you open its preview.
- Choose up to 16 files at once. The limit per file is 20 MiB for supported documents, images and archives, or 1 MiB for plain text (UTF-8 or UTF-16 with a byte order mark). Extracted text is limited to 1 MiB per file. The current message must fit 4,096 UTF-8 bytes. For a large document, choose a section or shorten the excerpt.
- Use an image-capable ChatGPT or OpenAI model for images. Paste with ⌘ V or choose a PNG, JPEG, HEIC, WebP, GIF, TIFF or BMP. Rexy sends a resized PNG of the first frame, up to 2,048 pixels on the longest side. The maximum is eight images totaling 3.75 MiB after encoding. Images you send become part of the conversation.
- While Rexy responds, the conversation shows the current step. Expand the activity under **Rexy** to inspect file names, line ranges and reported failures. In a project, select a linked source reference to open the corresponding file and line.
- Scroll up to read an earlier message while a reply arrives. Choose **Jump to latest** or scroll to the bottom to follow new text again.
- To correct work in progress, type the correction and choose **Steer**. Rexy interrupts a streaming reply and waits for confirmation before sending the correction. If the turn has changed, check the draft before sending it again. An action already in progress can finish. Completed edits stay in place. Activity shows which steps Rexy skipped after your correction.
- For a separate task, press Return or choose **Queue** while Rexy works. The follow-up waits in the conversation until the current request succeeds. Under **After this reply**, use the pencil to edit the text or the × to cancel. To change a message with an image, cancel it and send a new one. Switching chats or reconnecting keeps the queue separate from your unsent draft.
- **Pause** stops work at the next safe point. Inspect any applied changes. **Resume** continues without sending the draft. To change direction and resume, type a correction and choose **Steer** or press Return. The return arrow identifies the default action. **Stop** in App Window ends that control request.
- While reading a long reply with at least two headings, open **Sections** in the chat header. A checkmark shows the current section. Repeated headings have numbers. Select a heading to jump there, or choose **Top**.
- Choose **Reading view** in the header to keep the current section beside chat. The book beside **Copy response** opens any completed answer and resumes its existing reader. Use **Sections** in the reader or expand the workspace for a persistent outline. **Show in chat** returns to the corresponding section. Copy the full Markdown from the toolbar or use **Copy code** on one example. See [Reading a long reply](conversation-design.md).
- While the app is open, switch chats or start work in another project. Separate projects can run at the same time. Chats in one project share its server. The sidebar shows **Working**, **Paused**, **Review**, **Done**, **Needs attention** or **Disconnected** even when you collapse a project. Open the chat to inspect the result. Pause before quitting if you want to resume later.
- If the provider rejects your credentials, choose **Connect Provider** to sign in again or replace the key for the same connection. If you use Rexy configuration, correct the credentials and choose **Reload Configuration**. Choose **Retry** to run the interrupted request again. Reconnecting does not retry the request automatically. Retry leaves new draft text and attachments in the composer.
- If you include a web address in your opening paragraph, use **Open … in Browser** under your request. Rexy returns to a matching live page without reloading it. Otherwise it uses an empty tab or opens a new one. It preserves other pages and unfinished addresses. With a provider connected, **Conversation actions → Suggest Workspace Actions** adds instructions to your message. A supported reply can offer buttons to open a URL or project file, search source, select a unique element, preview a move, reload the page or open review. Each button requires a click. No action can approve a diff. Source search returns up to 30 matching files and can miss dynamic or generated text.
- The footer shows recent input usage when reported by the provider. The Git menu opens existing worktrees offline or switches local branches after confirmation. Refresh status first. A changed file, an untracked file or a pending proposal in any desktop conversation in the worktree blocks switching. Choose **Git → Review Pending Changes** to see the connection, project and chat for each pending review. Select a chat to open its proposals. For a different provider, complete the connection setup for the displayed account. You can cancel to stay in the current chat. If you switch branches or change the current commit outside Rexy, request a new diff before you apply an edit. Reload the relevant page after a switch.
- Choose **Copy Context** from the conversation menu or command palette for a local reference and a diagnostic summary. Right-click the copy button below a reply and choose **Copy Context** to include its event number. Paste the first line or the entire summary into **Search** (⌘ K) with **All fields** selected. Choose the result to return to the conversation or reply. The reference identifies the current project, connection and session on this Mac. Copy a new one after moving a chat. It does not grant access to another harness.
- For debugging, the summary includes the project folder name, session ID, provider, model, file access, status and last event. It omits account labels, full paths, conversation text, error details and draft content. Use **Copy Conversation** separately if you intend to share messages.
- Choose file access below the composer. Projects start in **Read only**. Select **Edit files** to let Rexy apply ordinary project edits as you chat. Select **Ask before editing** to review each proposal first. The first group changes this chat only. Use **New chats in this project** to choose a default for future chats. Previous versions automatically saved the last selection as a default. Those implicit choices no longer grant access to new chats. Existing chats keep their own access. Moving a chat starts it in **Read only** at the destination. Standalone chats have no project access.
- Change access between requests. Finish or resume interrupted work first. A switch leaves all pending proposals untouched. In **Read only** you can inspect or reject them. The **Plan once** chip asks the model for a plan on the next message and clears when the request is accepted. It leaves file permissions unchanged. Select **Read only** to prevent edits. Before a proposal switches this chat to **Ask before editing**, check the request and choose **Switch and propose** or cancel.

Use **File → Open Test Project Offline** to test the local server. Its reply to “hello” is “Received: hello”. An unconnected draft stays local until you choose a provider.

## Connect a provider

Choose **Connect to send** or **Settings → Providers → Manage Connections**. The first connection keeps your other local drafts in the same folder available. Saving a connection sends no drafts. Select **Use for new chats and projects** to change the app default. You can also choose the default under **Settings → Providers → New chats**. Existing chats keep their provider.

The composer shows the provider and model. Choose a saved provider there or use **Connect Provider** for another account. Finish pending work in the project first. Switching does not send a message or retry a failed request. The next send or retry can share prior messages, attachments, enabled knowledge and project context with the selected provider.

If Rexy cannot restore the account, saved message text remains available locally. You can write a draft. Choose **Reconnect** to repair the connection or switch providers before sending. Rexy does not send the conversation to the default account as a fallback.

- **ChatGPT** uses the system browser and Rexy’s default account. Choose **Use existing sign-in** if you already signed in through the terminal. Signing in updates Rexy’s shared credential vault. The account must have access to the models you want to use. Signing out here also affects the shared terminal account.
- **OpenAI** and **Anthropic** accept API keys. Paste a key or choose **Connection options → Load from .env**. Rexy reads only the selected provider’s literal `OPENAI_API_KEY` or `ANTHROPIC_API_KEY` from the chosen file. It ignores custom endpoints and does not run shell commands. Optionally name a connection to keep separate keys. Choose **Test connection** to check the key against the provider’s official model endpoint. API usage is billed separately. Choose a returned model and save. Desktop stores the key in this Mac’s Keychain and passes it to the private server in its environment. Uncheck **Use saved key** to replace it. **Forget key** removes the saved key. Close the active workspace to end an existing connection.
- **Use Rexy Configuration** opens a project with your existing harness settings, including custom gateways. This is a separate entry point. If Finder cannot see credentials exported by your shell, launch `build/Rexy.app/Contents/MacOS/RexyDesktop` from that shell. **Refresh Available Models** requests catalogs from configured connections.

Desktop stores its own setup choices under `~/Library/Application Support/RexyDesktop/Providers`. Each desktop provider has separate conversation history. Changing the setup model starts a new chat if the latest conversation used another model. The composer menu changes the current conversation and lists reasoning efforts when the model advertises them. An online provider may receive submitted messages and project context. Loading the model list makes a network request without submitting a conversation. A listed model can still have account, quota or inference restrictions.

## Explore replies and linked pages

Use the arrow above the composer to return to the latest message. Open the menu beside a heading to copy, save or add that section to the composer. The section includes the original Markdown up to the next heading. Use **Filter rows** to narrow a table by visible text. Click a heading to sort, reverse the order or restore it. **Table actions** lets you copy the matching rows as Markdown, save them to Library or add them to the composer. The original reply stays intact.

For up to 96 rows with distinct labels in the first column, choose **Compare columns** to plot one numeric column. Each bar keeps its original value. A shared zero line separates losses and gains. Missing values, mixed units and ambiguous separators stay in the table. Use **Return to table** to keep the current filter and order or **Reset table** to start over.

In chat or Reading view, check off tasks and choose **Copy checklist** to keep your progress. Open **Checklist actions** to add the full list or just unfinished tasks to a draft, or reset your checks. Selections stay local while the conversation is open. An optional question can offer 2 to 8 distinct answers. Choose one, or several if the question permits it, and select **Add to message**. Review the text alongside your draft before you send it.

```choice
{"question":"Which view should we use next?","options":["Weekly","Monthly"],"multiple":false}
```

Expand supporting notes to see the evidence. A `details` fence uses the first line as the title and the remaining lines as plain text. A `diff` fence illustrates a change. It cannot modify files.

Use Mermaid for general diagrams. Rexy also renders simple DOT edge lists, D2 flows such as `Build -> Test: check` and PlantUML sequence messages between `@startuml` and `@enduml`. Inspect the source, enlarge the diagram or export a PDF. Use `$$E = mc^2$$` or a `math` or `latex` fence for simple equations with subscripts, powers and common symbols. Unsupported syntax stays available as source.

A `chart` fence accepts a single bar, line, area or point series with up to 96 unique labels. Click a point or choose **Inspect a value**. **Add value to message** includes the chart title, label and value. Switch to **Data** to sort the numbers or inspect **Source**. Chat and Reading view share the selection and view mode. Export saves the chart as a PNG. If an answer uses a `json` fence for the same data, the source stays visible until you choose **Chart**.

```chart
{"type":"area","title":"Builds","data":[{"label":"Monday","value":2},{"label":"Tuesday","value":5}]}
```

Put each project link such as `[Overview](docs/overview.pdf)` on its own line. Adjacent images form a gallery. Choose **Preview** to open a local file. Click a photo, PDF page or diagram to enlarge it. Pinch to zoom or use the zoom controls, then **Fit** or ⌘0 to reset. For a PDF, enter the page number and press Return. Chat and Reading view share the page number, gallery position and diagram source choice for that answer while the conversation is open. Each pane opens files only on request.

Local movies and audio show their duration and start paused. Supported Office and iWork files use Quick Look. For DOCX, XLSX and PPTX, **Text** shows selectable text, stored cell values or slide text from the local attachment reader. This view does not send the file or change the draft. Website links open in the browser when you choose them.

### Reuse part of a reply

- Enlarge a loaded image or PDF page. Choose **Select area**, then drag to mark the part you want. Add a note if needed. **Clear selection** returns to the whole preview. A crop is a snapshot of the displayed pixels. It does not change the file.
- Choose **Text** in an enlarged PDF or a supported Office preview. For a presentation or spreadsheet, choose a visible slide or sheet and use the arrows to move between sections. Long sections are split into parts. Select a passage or choose **Select all** for the current part. A scanned page can be used as an image. Rexy does not perform OCR.
- In **Diagram actions**, choose **Add source to message** to attach the original notation, or **Save diagram to Library** to keep a reusable copy.
- **Add to message** adds an attachment to the current draft. Check it before sending. The bookmark saves a separate copy in Library or a knowledge base, with a link back to the original message. Use **@** in a different chat to find the copy. A saved image includes its note. No source file access is needed to reuse it.

In a knowledge base, use **Graph** on a page to see its parent, subpages, links and backlinks. Select a neighbour to explore its connections, use Back to retrace your steps or choose **Open page**. Use **Preview** during an edit to check the formatting. Return to **Edit** to continue at your selection.

## Read code

The bundled Tree-sitter helper highlights Swift, Rust, Go, JavaScript/JSX, TypeScript, TSX, Python, HTML, CSS, JSON and shell files, fenced replies and reviewed changes. It reads a document through a local pipe and returns UTF-8 byte ranges. Unsupported languages, unavailable helpers and oversized inputs fall back to plain text. Review parses old and new diff fragments separately. Lines containing escaped controls stay uncolored so their warning markers remain legible.

## Annotate a running Mac app

1. Open **App Window** (⇧ ⌘ A) and click **Choose Window**. On macOS 15.2 and later, use the system picker to share one window. On macOS 14 through 15.1, the system picker lacks the app identity Rexy needs for Accessibility. Grant Screen Recording when prompted and select one visible window from the local list. Signing a new build can require renewing access in System Settings.
2. **Show original app** brings the other app forward for interaction. The tab is a read-only ScreenCaptureKit preview. Rexy never forwards input, changes Accessibility attributes or captures audio.
3. **Annotate** freezes the current frame. Use **R** to draw a region or **C** to click a note anywhere. **Enable controls** requests optional Accessibility access. After granting access, resume and annotate again. If the app exposes a matching Accessibility window, **V** selects a control for a move preview. Drag or use arrows, then press Return. Use regions for custom drawing, ambiguous targets or controls missing from the bounded inspection. The inspector reads roles and frames, skipping secure fields. It skips values. Settings can opt into reading the titles of buttons, checkboxes and radio buttons for local use.
4. **Done** keeps the still and its pins. **Resume** clears the overlays and returns to live video. Attached notes remain editable in **Context**. Sharing continues while frozen and across workspace tabs. Use **Stop Sharing** or the window header stop button to end it. Closing the tab, switching conversations or projects, and closing the workspace stop capture and release the preview.
5. Frames stay in memory on this Mac. A submitted note includes the app bundle identifier when available, role or region, window-relative geometry and offset in points, and your note. Captured frames and window titles stay local. Each label requires explicit inclusion in its note. For native code changes, use a configured provider and give a source hint if needed. The offline CSS example only accepts web moves.

**Inspect** freezes a live preview for 30 seconds. Select up to five highlighted controls. Rexy numbers them in selection order. Select a control again to deselect it. Supported controls include checkboxes, writable non-secure text fields and vertical scrollbars. **Done** returns to the preview.

Type an instruction in **App Window**, for example “Replace field 1 with Cedar, then scroll target 2 to 50%.” **Ask Rexy** sends your instruction, control types and observed checkbox or scroll states to the current chat. Existing field text, window titles, labels and screen images stay on your Mac. Your chat draft stays intact. Keep secrets out of instructions.

Review the exact changes before approval. A step can replace the whole field with one line of up to 256 UTF-8 bytes, clear it, set a checkbox or scroll to an absolute percentage from 0 to 100. Rexy reads each result back before continuing. Check other effects in the original app.

**Pause** stops before the next step. **Resume** checks the next target again. **Stop**, switching tabs or conversations, and expiry after one minute end the request. **Stop Sharing** also ends the preview. Completed changes remain in the app. If a target changed or a step could not be verified, check the window and inspect again for the remaining changes.

To inspect without screen sharing, expand **Inspect without sharing a window**. Use **Choose App** to read the controls of one app’s main window through Accessibility. Select a row to review its role and window-relative geometry before attaching a note. Choose the app again to refresh the list. You can also start a timed sample and point at a control in another app. This captures one role and a frame in screen coordinates.

## Iterate in chat

With **Edit files**, ask for a change and follow up in the same conversation. For example, ask Rexy to increase a heading margin, then send “Try 32px instead.” Select **Applied** beside a reply to inspect the recorded diff. Ask for a preview if you want to compare options before applying. File deletions always require approval, including a deletion in a larger patch.

## Review and undo chat edits

Choose **Changes** in the workspace picker and then **Summary** to compare each file’s first recorded contents with the result of the applied edits in this chat. A file disappears from the summary when its edits cancel out. If you move the chat away and back, the summary starts when you return. Select **Earlier in** with the project name to inspect an earlier visit in read-only mode. **Edits** keeps individual diffs, decisions and reversals for the current visit. Select a numbered change in the conversation to open its diff.

Open **Changes → History** to find project edits by request. Search loaded entries by file path, request text or number. Filter by decision and use **Load older edits** for earlier entries. History keeps the current chat and project together. A revision appears with its original request when Rexy can verify the link to the saved parent.

Choose **Compare** beside an edit to see saved diffs for the same file. When there are more than two loaded versions, choose the second version. Expand the workspace for a side-by-side comparison. Each diff uses the project contents at the time of its proposal. Choose **Open** on a version to check it against the current project before deciding. Comparing never applies, rejects or supersedes an edit.

- Choose **Undo** in chat for the last applied edit. If a request produced multiple edits, **Undo 2 edits** (or the matching count) reverses them together. Open an individual diff to target just that edit before a group reversal. Group undo requires a complete request in the latest 32 entries, up to eight files, and matching file contents. A conflict blocks the request. Choose **Redo** on the undone edit to restore it. Each action creates a new entry in Edits.
- In Summary, use **Revert change** to restore one of several separate blocks in a file. **Revert file** restores the whole file to its state before the first edit in this conversation.
- **Ask before editing** stages the reversal for review. A reversal that removes a file always needs approval. **Read only** allows inspection.
- If the file or Git checkout has changed, Rexy can refuse the action. Refresh the comparison and inspect the current file. When another edit interrupts a file’s recorded history, review the individual diffs.

A loaded local project preview refreshes after an applied edit, undo or redo.
Set it from the browser address menu or send a page annotation. Only linked
loopback GET pages refresh automatically. Rexy keeps the active tab and tries
to restore the scroll position. A saved local address without a query or
fragment can resume this link after you open it. Leaving the page or changing
projects clears the association.

While **Checking preview…** is visible, Rexy waits for a changed viewport
or page title and two matching samples. It lets recognized live clients such
as Vite update the page. For static output, Rexy can repeat the initial
reload twice if the same view is still open, unchanged and safe to reload.
Use the stop button to stop checking. It leaves the edit on disk.

If the view stays the same, keeps changing or shows a recognized build
error, Rexy keeps the earlier comparison. Check the build output and the
affected part of the page. Use **Check again** to retry without resending
the request. The check observes the page, so it cannot certify that a build
succeeded. Offscreen changes, animations and custom error pages can affect it.

Choose **Compare** below the page to see the last change side by side. After
another edit, switch between **Last change** and **Original**. When the size,
zoom and scroll position match, choose **Divider** and drag it or use the
arrow keys. The images show the captured viewport, even if you have since
scrolled. To compare a specific state, use the camera menu and **Capture
viewport for comparison**, then compare **Captured** with the current page.
These images stay in tab memory and are never attached to chat. Use **Clear
comparison**, navigate away or close the tab to discard them.

If the page has unsaved input, an embedded frame, annotations or a draft
address, check **Out of date**. Finish your work before confirming **Reload**.
For a submitted form, open the address again. If the preview server failed,
restart it and choose **Retry preview**. This only reads the page again.
Check both the files and the rendered result. A successful load can still
show a development server error page.

## Review an annotation

To discuss a selection first, send a question with **Read only** access. **Prepare changes** under the latest answer reuses the submitted request, including the note and its original coordinates. Check that the target still matches. Add any extra instructions and review the outgoing text. The current draft stays separate. This action does not resend image data. Cancel keeps the chat in its current mode. Submitting enables **Ask before editing** and requests a diff.

If you started in Chats, move the conversation into a project first. **Prepare changes** can reuse the last complete question and answer when both fit in **Preview context** and **Include recent messages** is on. Otherwise, continue the discussion in the project. Open **Preview request** to check exactly which text will go to the provider.

**Changes → Edits** also offers a next step based on the current chat. You can connect a provider, return to chat, use the last answer or propose changes from attached notes.

In **Ask before editing**, select **Request revision** on a pending, applied, rejected or outdated proposal. A revision of a pending proposal leaves the original open. Each decision applies only to the numbered proposal shown.

When you open a pending diff, Rexy checks its original files and Git checkout. Applying one proposal can make another **Out of date**, even in another chat. **Check required** means Rexy could not complete the comparison. In either case, you can still inspect the diff, reject it or request a revision. Choose **Recheck** after restoring the original files or checkout. Approval stays unavailable until the check passes. The server checks again when you apply.

Line comments identify their proposal, file and line. Click the chip to return to the source line or use the pencil to edit the note. For comments on a single proposal, **Revise #…** in the composer opens that proposal even if another diff is visible. A revision cannot include feedback from another proposal.

1. Attach one or more notes, add any extra instructions in chat and choose **Set up review** in a read-only chat or **Propose changes** when review is already enabled. Inspect the exact outgoing request before submitting. Proposing switches that conversation to **Ask before editing**. You can change access again after the reply.
2. With a configured provider, optionally choose a project file as a source hint. Rexy can read and search the project, ask about ambiguous targets and stage edits. Chat shows the annotation note. Expand **Full request** to inspect the prompt and coordinates. A model reply alone cannot create an approval button. The diff must come from the server’s edit ledger.
3. To exercise the flow offline, open a project with an existing CSS file, drag a web element, attach that single move and choose **Propose changes**. Select the stylesheet and enter a selector such as `.headline`. The offline test provider reads its revision and proposes an appended CSS translate rule. This example does not infer a selector or compile arbitrary notes. Check that the selector only affects the intended elements and that the stylesheet is loaded.
4. When review is closed, choose **Review** beside the proposal number and filename in chat. For several pending proposals, choose **Review changes** or open one from its reply. **Changes → Edits** shows the selected diff and line numbers. When there are several edits, open the number above the diff to compare paths, status and sample text. Choose a number to switch edits. Open **Edit details** beside the status to see or copy the full digest. Switch between Unified and Split. Unified wraps long lines by default. Choose **Wrap lines** to toggle wrapping. Select the filename above the diff to open an available project file on disk. Hover over a line or use keyboard focus to reveal its comment button. Use the button to attach a comment with the digest, line and excerpt. Comments enter the composer and leave the approval decision open. One proposal may cover several files. **Reject** leaves the files alone. With a live provider, choose **Request revision** to ask for a separate diff. For applied changes, Rexy asks the provider to read the current file and preserve any later changes. The revision includes comments on this proposal. Select **Include chat draft** to also send the draft and other attachments. Otherwise, they stay in chat. Check **Preview request** before sending. Cancel keeps revision feedback with that proposal while the conversation stays open. Rexy keeps the original decision and lists each new diff separately for approval. The card after the reply shows the current decision, even if the original reply refers to a pending proposal. The **Apply** button names the proposal number and authorizes the whole proposal. The ordinary local diff viewer remains read-only.
5. The ledger reports **Applied**, **Rejected**, **Out of date** or **Check workspace**. For a changed base, inspect the current files and request a new proposal. For interrupted writes, inspect all affected files. If the decision response was lost, refresh the status before deciding again. Reopen the conversation to recover recent proposals. After reconnecting, use the diff on the current connection to make your decision.
6. On an applied diff, **Applied** identifies the result of that edit. **Next pending** cycles through the other pending diffs. When you request a revision, the parent stays selected until the new diff arrives. The preview action stays available while another proposal waits for approval. **Show preview** returns to the page that supplied the annotation without reloading it. Rexy uses the link between the proposal and its message to identify the page. Tab and page identifiers stay local. If the source page is unknown, Rexy offers the single open tab or **Choose preview** for several tabs. A restored address waits for **Open Address**. If no browser tab is open, choose **New Browser Tab**. **Show preview** keeps any unsubmitted address text. Verify the result independently.

## Shortcuts

| Keys | Action |
| --- | --- |
| ⇧ ⌘ P | Command palette |
| ⌘ P | Quick Open in the current project |
| ⇧ ⌘ F | Find text in project files |
| ⌘ N / ⌘ K | New conversation / search conversations |
| ⌘ T / ⌘ L | New browser tab / focus address |
| ⇧ ⌘ T / ⌘ F | Reopen a closed tab / find in the active file |
| ⌘ 1 through ⌘ 9 | Select a tab by position |
| ⌘ 0 | Reset page zoom in the browser |
| ⌘ Shift A | Open App Window |
| Control Tab / Control Shift Tab | Next / previous workspace tab |
| ⌘ Shift W / ⌘ Shift O | Close workspace tab / open file |
| Control ⌘ S | Toggle sidebar |
| ⌘ Option B / ⌘ Shift I | Toggle workspace / review notes |
| V / C / R | Select and move / comment / draw a region on the focused canvas |
| Arrow keys / Shift and arrows | Nudge a selection by 1 or 10 source units |
| ⌘ Z / ⌘ Shift Z | Undo / redo while the annotation canvas has focus |
| Return / Esc | Add note / cancel drag or exit annotation mode |
| Return / Shift Return | Send in chat / insert a new line |
| ⌘ Return | Attach in the note editor or send in chat |

## Boundaries

- The desktop launches a private protocol 7 server over standard I/O. It uses `~/Library/Application Support/RexyDesktop/Sessions` with separate offline and configured histories. It leaves the terminal supervisor and its database alone. Session history belongs to Rust.
- The server modes for **Read only**, **Edit files** and **Ask before editing** are `plan`, `edit_files` and `review`. Desktop restricts editing tools to workspace list, read, search, edit, replace and apply_patch. Shell commands and extension tools are unavailable.
- If the private server disconnects, you can still copy your draft. Choose **Reconnect** or select the conversation in the sidebar. Rexy keeps the tabs, draft and attachments in memory while it reconnects to the same project and provider. It does not send the draft automatically.
- The web inspector reads main-frame geometry, computed styles and short labels and eligible plain text on explicit selection. Use a region for canvas content and frames. Attached web notes include the origin (scheme, host and port), tag or region, geometry and user note. They omit the route, credentials, query, fragment, page title, form values and page text by default. Expand **Message text** in **Context** to inspect the geometry. Select **Include original label** in the note editor to share the original label. Only sending submits attachments. The combined message must fit 4,096 UTF-8 bytes.
- Remote shell sharing and automatic source matching are future work. Chat updates include up to 32 entries with pending edits first. History loads older edits in pages of 32 on demand.

## Verify

~~~sh
python3 desktop/macos/check-theme.py
cargo build --locked -p rexy-server
cargo test --locked --manifest-path desktop/macos/Highlight/Cargo.toml
cargo build --locked --manifest-path desktop/macos/Highlight/Cargo.toml
REXY_TEST_HIGHLIGHT="$PWD/desktop/macos/Highlight/target/debug/rexy-highlight" \
  REXY_TEST_SERVER="$PWD/target/debug/rexy-server" swift test --package-path desktop/macos
~~~

The client tests also run on Linux. Without the matching helper variables, integration tests skip. Provider tests use synthetic credentials, local stubs and model selection without inference. The screenshot tour captures ChatGPT and API-key setup in an isolated preferences domain without looking up an account or signing in. Live browser sign-in, Keychain access and real inference require separate checks on a Mac. The macOS workflow builds the app and runs the same test against the bundled server. The test replays a message ID, reopens saved history and verifies that a direct edit request cannot write in Plan mode. Mac-only tests exercise tab lifetimes, hit testing in a real WebKit document, and simulated window frames and Accessibility snapshots without requesting OS permissions.

For manual checks, annotate a link and verify the page stays put. Exit annotation mode and follow the link. Switch tabs during selection, close a tab with an attached note and verify the note remains editable. Share a window on a second display. Check hover alignment before and after resizing the workspace, try a custom control with no accessible children and deny Accessibility access. Verify region notes still work. Resume, close the source and verify the preview disappears. Cancel the picker and check that macOS no longer indicates sharing. The rest of the workspace should remain available.

## Native screenshots

After building the development app, run `bash desktop/macos/Screenshots/capture.sh` from the repository root on a Mac with a window server. The script starts a temporary local site on port 38471 and runs a separate screenshot build with an offline workspace. It saves PNGs of the Rexy window in `build/screenshots`. The App Window sample uses an AppKit dialog and fixture geometry. It does not exercise live sharing or Accessibility permissions. The desktop workflow keeps the screenshots as a private repository artifact for seven days.
