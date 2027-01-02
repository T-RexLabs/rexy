import RexyClient
import SwiftUI

extension DesktopModel {
    static var historyKey: String { "desktop.projectIndex.v1" }
    static var orderKey: String { "desktop.projectOrder.v1" }

    static func restoreOrder(_ paths: [String], projects: [String: ProjectHistory]) -> [URL] {
        var remaining = Set(projects.filter { $0.value.removedFromSidebar != true }.keys)
        let ordered = paths.filter { remaining.remove($0) != nil }
        // Earlier versions stored only the index, in alphabetical path order on display.
        return (ordered + remaining.sorted()).map { URL(fileURLWithPath: $0, isDirectory: true) }
    }

    var sortedProjects: [URL] {
        let chats = chatsURL?.path
        return recent.sorted { left, right in
            if left.path == chats || right.path == chats { return right.path == chats && left.path != chats }
            return projects[left.path]?.favorite == true && projects[right.path]?.favorite != true
        }
    }

    func canRemoveProject(_ url: URL) -> Bool {
        guard !isChats(url), recent.contains(url), !busy, !libraryEditing,
              !hasWorkRunning(in: url), historyRecovery == nil else { return false }
        return url != root || (!paused && !stopping && editor == nil && !hasUnresolvedFiles)
    }

    func removeProject(_ url: URL) {
        guard canRemoveProject(url) else { return }
        if url == root {
            guard let chatsURL else { return }
            // Only detach after the replacement chat has opened successfully.
            openUsingConnection(chatsURL, requested: UUID().uuidString, appDefault: true, removing: url)
        } else {
            unregisterProject(url)
        }
    }

    func unregisterProject(_ url: URL) {
        guard url != root, !isChats(url), !hasWorkRunning(in: url), recent.contains(url) else { return }
        DesktopTelemetry.interaction(.projectRemove)
        for group in projectTerminals(url) {
            for tab in group.items {
                if case .terminal = tab.content { group.close(tab) }
            }
        }
        projects[url.path]?.removedFromSidebar = true
        recent.removeAll { $0.path == url.path }
    }

    func recordHistory() {
        guard historyRecovery == nil, let root, let sessionID else { return }
        let span = DesktopTelemetry.begin(.sidebarUpdate)
        defer { span?.finish(rows: sessions.count) }
        let key = root.path
        var item = projects[key] ?? ProjectHistory()
        if item.connectionKey != connectionKey {
            item.rows = []
        }
        item.removedFromSidebar = nil
        item.connection = historyConnection
        if let slot = activeProfile?.connection { item.route(sessionID, to: slot) }
        item.localOnly = localDraft
        let visibleSessions = sessions.filter { session in
            session.id == sessionID || session.title != nil || session.preview != nil ||
                session.fallbackTitle != nil || item.pinned.contains(session.id) ||
                item.archived.contains(session.id) || hasWork(session.id) ||
                historyDefaults.string(forKey: tabKey(session.id, project: key, connection: connectionKey) + ".goal") != nil ||
                item.pendingTitle(session.id, connection: connectionKey) != nil || item.movedTitles?[session.id] != nil
        }
        for session in sessions where session.title != nil && item.pendingTitle(session.id, connection: connectionKey) == session.title {
            item.clearTitle(session.id)
        }
        if let title = previous.first?.title {
            if item.movedTitles == nil { item.movedTitles = [:] }
            item.movedTitles?[sessionID] = title
        }
        item.record(visibleSessions, active: sessionID, provider: offline ? "offline" : historyConnection?.components(separatedBy: "-").first ?? "configured",
                    firstMessage: transcript.messages.first(where: { $0.kind == "user" })?.text)
        if projects[key] != item { projects[key] = item }
    }

    // Include old sidebar preferences when choosing a chat, without migrating a failed open.
    func projectHistory(_ folder: URL, project: URL) -> ProjectHistory {
        let current = projects[project.path]
        guard folder.path != project.path, let previous = projects[folder.path] else {
            return current ?? ProjectHistory()
        }
        var merged = current ?? previous
        merged.pinned.formUnion(previous.pinned)
        merged.archived.formUnion(previous.archived)
        merged.hidden.formUnion(previous.hidden)
        merged.favorite = merged.favorite || previous.favorite
        merged.projectName = merged.projectName ?? previous.projectName
        return merged
    }

    // Older builds keyed the sidebar and tab snapshots by the path chosen in the picker.
    // Only migrate a link after its destination has opened successfully.
    func adoptLinkedHistory(_ folder: URL, project: URL) {
        guard folder.path != project.path, let previous = projects[folder.path] else { return }
        let connection = previous.connectionKey
        let defaults = UserDefaults.standard
        for row in previous.rows {
            let old = tabKey(row.id, project: folder.path, connection: connection)
            let current = tabKey(row.id, project: project.path, connection: connection)
            if defaults.object(forKey: current) == nil, let data = defaults.data(forKey: old) {
                defaults.set(data, forKey: current)
            }
        }

        projects[project.path] = projectHistory(folder, project: project)
        projects[folder.path] = nil
        recent.removeAll { $0.path == folder.path }
    }

    func rename(_ source: SidebarChat, to title: String) {
        guard !busy, let item = projects[source.url.path], item.connectionKey == source.connection else { return }
        guard !title.isEmpty, title.utf8.count <= 160, title.rangeOfCharacter(from: .controlCharacters) == nil else {
            error = "Use a single line of up to 160 UTF-8 bytes for the title."
            return
        }
        if source.url == root && !disconnected && !item.isIncoming(source.id) {
            rename(source.id, to: title)
        } else {
            projects[source.url.path]?.setTitle(title, for: source.id)
        }
    }

    func rename(_ id: String, to title: String) {
        guard !disconnected, let workspace, !busy, !title.isEmpty else { return }
        Task {
            do {
                try await workspace.rename(id, title: title)
                let updated = try await workspace.sessions()
                if self.workspace === workspace, let root {
                    projects[root.path]?.clearTitle(id)
                    sessions = updated
                }
            } catch { self.error = error.localizedDescription }
        }
    }

    func openHistory(_ url: URL, id: String?) {
        guard !busy, !libraryEditing else { return }
        if showingSearch {
            if let id, id == sessionID && url == root { revealConversation() }
            else { leaveSearch() }
        }
        showingLibrary = false
        if let root, Workspace.projectRoot(url) == root,
           projects[url.path] == nil || url == root {
            if let id { select(id) }
            else { startInCurrentProject() }
            return
        }
        openUsingConnection(url, requested: id ?? UUID().uuidString)
    }
}

enum SidebarRows {
    static let limit = 5

    // A shortened group still has to contain the destination and every marked row.
    // Use this same order for range selection, so unseen chats cannot be deleted.
    static func visible(_ rows: [ProjectHistory.Row], active: String?, all: Bool,
                        selected: Set<String>) -> [ProjectHistory.Row] {
        guard !all, rows.count > limit else { return rows }
        if selected.isEmpty && active == nil { return Array(rows.prefix(limit)) }
        var keep = Set(rows.lazy.map(\.id).filter { selected.contains($0) || $0 == active })
        for row in rows {
            if keep.count >= limit { break }
            keep.insert(row.id)
        }
        return rows.filter { keep.contains($0.id) }
    }
}

struct ProjectSidebar: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var counts: [String: Int] = [:]
    @State private var countedServer: ObjectIdentifier?
    @Binding var archive: Bool
    @State private var renameProject: URL?
    @State private var removingProject: URL?
    @State private var selection = SidebarSelection()
    @State private var deletion: (chats: [SidebarChat], title: String)?
    @State private var name = ""

    let browsing: Bool
    let reveal: UUID
    let compact: Bool
    @State private var opened = Set<URL>()
    @State private var showingAll = Set<URL>()

    private struct Destination: Equatable {
        let chat: SidebarChat?
        let request: UUID
    }

    var body: some View {
        let urls = model.sortedProjects
        let chats = model.chatsURL
        let folders = urls.filter { $0.path != chats?.path }
        let destination = Destination(chat: model.activeChat, request: reveal)
        VStack(spacing: FlightDeck.Spacing.tight) {
            if let anchor = selection.anchor, let item = model.projects[anchor.url.path],
               selection.applies(to: anchor.url, connection: item.connectionKey) {
                let chosen = selectedChats(in: anchor.url, item: item)
                if !chosen.isEmpty { selectionBar(chosen, item: item, url: anchor.url) }
            }
            if archive {
                Button("Back to conversations", systemImage: "chevron.left") { archive = false }
            }
            ScrollViewReader { reader in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        projectsHeading
                        if folders.isEmpty && !archive {
                            Button { model.pickProject() } label: {
                                Label("Open project…", systemImage: "folder")
                                    .padding(.horizontal, FlightDeck.Spacing.small)
                            }
                        }
                        ForEach(folders, id: \.path) { url in
                            group(url, model.projects[url.path] ?? ProjectHistory(), general: false)
                        }
                        if let url = urls.first(where: { $0.path == chats?.path }) {
                            group(url, model.projects[url.path] ?? ProjectHistory(), general: true)
                        }
                        if !archive && urls.contains(where: { model.projects[$0.path]?.archived.isEmpty == false }) {
                            Button("Archived conversations") { archive = true }
                                .font(FlightDeck.TypeScale.secondary)
                                .padding(FlightDeck.Spacing.small)
                        }
                    }
                    .padding(.trailing, FlightDeck.Spacing.compact)
                }
                .measureScrolling(.sidebarScroll)
                .padding(.bottom, FlightDeck.Spacing.small)
                .onChange(of: showingAll) { previous, current in
                    // Removing a long list otherwise leaves the scroll offset in an unrelated group.
                    if let shortened = previous.subtracting(current).first {
                        reader.scrollTo(shortened, anchor: .top)
                    }
                }
                .task(id: destination) {
                    // Escape from Search does not navigate. Only a chosen
                    // result changes the reveal request, even for the same chat.
                    guard !model.showingLibrary, !model.showingSearch, let chat = destination.chat else { return }
                    selection = SidebarSelection()
                    guard let item = model.projects[chat.url.path], item.connectionKey == chat.connection else { return }
                    archive = item.archived.contains(chat.id)
                    if item.collapsed { model.projects[chat.url.path]?.collapsed = false }
                    // Only explicit navigation should move the list. Status and age changes must not.
                    await Task.yield()
                    guard !Task.isCancelled, model.activeChat == chat else { return }
                    reader.scrollTo(chat)
                }
            }
        }
        .onChange(of: browsing) {
            if selection.anchor != nil { selection = SidebarSelection() }
        }
        .task(id: pendingScope) { await refreshCounts(pendingScope) }
        .onChange(of: model.activeChat) { selection = SidebarSelection() }
        .onChange(of: archive) { selection = SidebarSelection() }
        .alert((deletion?.chats.count ?? 0) > 1 ? "Delete selected conversations?" : "Delete conversation?", isPresented: Binding(get: { deletion != nil },
            set: { if !$0 { deletion = nil } }), presenting: deletion) { target in
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive) {
                selection = SidebarSelection()
                model.deleteConversations(target.chats)
            }
        } message: { target in
            if target.chats.count == 1 {
                Text("“\(target.title)” and its drafts and change history will be permanently deleted from this Mac. Project files and saved Library copies will stay.")
            } else {
                Text("Permanently delete \(target.chats.count) conversations, their drafts and change history from this Mac? Project files and saved Library copies will stay.")
            }
        }
        .alert("Remove project from Rexy?", isPresented: Binding(get: { removingProject != nil },
            set: { if !$0 { removingProject = nil } }), presenting: removingProject) { url in
            Button("Cancel", role: .cancel) {}
            Button("Remove Project", role: .destructive) {
                selection = SidebarSelection()
                model.removeProject(url)
            }
        } message: { url in
            let warning = model.projectTerminals(url).isEmpty ? "" : " This stops all terminals and running commands in this project."
            Text("Remove “\(model.projectLabel(url))” from your projects?\(warning) Files and conversations stay on this Mac. Open the folder again to restore the project.")
        }
        .alert("Rename project in sidebar", isPresented: Binding(get: { renameProject != nil },
            set: { if !$0 { renameProject = nil } }), presenting: renameProject) { url in
            TextField("Project name", text: $name)
            Button("Rename") {
                let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
                model.projects[url.path]?.projectName = title.isEmpty ? nil : String(title.prefix(80))
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("Leave this blank to use the folder name. The folder stays in place.") }
    }

    private struct PendingScope: Equatable {
        let server: ObjectIdentifier?
        let ids: [String]
    }

    private var pendingScope: PendingScope {
        let pending = model.pendingReviews?.filter {
            $0.project == model.root?.path && $0.offline == model.offline && $0.connection == model.historyConnection
        }
        let ids = Set(pending?.map(\.session) ?? [])
        let catalog = Set(model.sessions.map(\.id))
        let rows = model.root.flatMap { model.projects[$0.path] }?.visible(search: "", archive: archive) ?? []
        let requested = rows.map(\.id).filter { $0 != model.sessionID && ids.contains($0) && catalog.contains($0) }
        return PendingScope(server: currentServer, ids: requested)
    }

    private var currentServer: ObjectIdentifier? {
        model.disconnected ? nil : model.workspace.map(ObjectIdentifier.init)
    }

    private func refreshCounts(_ key: PendingScope) async {
        guard !Task.isCancelled else { return }
        counts = [:]
        countedServer = key.server
        guard let server = model.workspace, key.server == ObjectIdentifier(server) else { return }
        for id in key.ids {
            let page = try? await server.events(id, after: 0)
            guard !Task.isCancelled, model.workspace === server else { return }
            counts[id] = page?.edits?.filter { $0.state == .pending }.count
        }
    }

    private var projectsHeading: some View {
        HStack(spacing: FlightDeck.Spacing.tight) {
            Text("Projects").font(FlightDeck.TypeScale.secondary.weight(.semibold))
            Spacer(minLength: 0)
            if !archive {
                Menu {
                    CommandButton(model: model, command: .openProject)
                    CommandButton(model: model, command: .newProject)
                } label: {
                    Image(systemName: "folder.badge.plus")
                        .frame(width: FlightDeck.Control.regular, height: FlightDeck.Control.regular)
                }
                .menuStyle(.borderlessButton).tint(FlightDeck.muted).menuIndicator(.hidden).fixedSize()
                .disabled(model.connecting || model.sending)
                .accessibilityLabel("Add project")
                .help("Open or create a project")
            }
        }
        .foregroundStyle(FlightDeck.muted)
        .padding(.leading, FlightDeck.Spacing.small)
        .padding(.top, FlightDeck.Spacing.small)
        .frame(minHeight: FlightDeck.Control.row)
    }

    private func selectedChats(in url: URL, item: ProjectHistory) -> [SidebarChat] {
        guard selection.applies(to: url, connection: item.connectionKey) else { return [] }
        return item.visible(search: "", archive: archive).filter { selection.ids.contains($0.id) }.map {
            SidebarChat(url: url, id: $0.id, connection: item.connectionKey)
        }
    }

    private func selectionBar(_ chosen: [SidebarChat], item: ProjectHistory, url: URL) -> some View {
        HStack(spacing: FlightDeck.Spacing.tight) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: model.projectLabel(url)).lineLimit(1).truncationMode(.middle)
                    .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                Text("\(chosen.count) selected").font(FlightDeck.TypeScale.label)
            }
            Spacer(minLength: 0)
            Menu { bulkActions(chosen, item: item, url: url) } label: {
                Image(systemName: "ellipsis").frame(width: 28, height: 28)
            }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("Actions for \(chosen.count) selected conversations")
            Button { selection = SidebarSelection() } label: { Image(systemName: "xmark") }
                .iconControl("Clear selection")
                .keyboardShortcut(.cancelAction)
        }
        .padding(.leading, FlightDeck.Spacing.small).padding(.vertical, FlightDeck.Spacing.compact)
        .background(FlightDeck.active, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }

    @ViewBuilder
    private func group(_ url: URL, _ item: ProjectHistory, general: Bool) -> some View {
        let current = url == model.root
        let expanded = !item.collapsed && (general || current || opened.contains(url) || archive)
        let rows = expanded || archive ? item.visible(search: "", archive: archive) : []
        let selecting = selection.applies(to: url, connection: item.connectionKey)
        let all = showingAll.contains(url)
        let active = current ? model.sessionID : nil
        let shown = SidebarRows.visible(rows, active: active, all: all, selected: selecting ? selection.ids : [])
        let hiddenUnread = item.unreadCount(archive: archive) -
            (expanded ? shown.filter { item.isUnread($0.id, connection: item.connectionKey) }.count : 0)
        if !archive || !rows.isEmpty {
            groupHeader(url, item: item, general: general, expanded: expanded, hiddenUnread: hiddenUnread)
                .id(url)
            if expanded {
                if rows.isEmpty && !general && !archive {
                    Button("Open project") { model.openUsingConnection(url) }
                        .padding(.leading, 24).disabled(model.busy)
                }
                ForEach(shown) { row in
                    let selected = !browsing && current && model.sessionID == row.id
                    let unnamed = row.name == "New conversation"
                    let draft = model.sidebarDraft(row.id, in: url, connection: item.connectionKey, needsTitle: unnamed)
                    let title = unnamed ? draft.title ?? "New chat" : row.name
                    let source = SidebarChat(url: url, id: row.id, connection: item.connectionKey)
                    let state = model.status(source)
                    let marked = selecting && selection.ids.contains(row.id)
                    let highlighted = selection.ids.isEmpty ? selected : marked
                    let unread = item.isUnread(row.id, connection: source.connection)
                    Button {
                        let keys = NSApp.currentEvent?.modifierFlags ?? NSEvent.modifierFlags
                        if keys.contains(.shift) || keys.contains(.command) {
                            selection.extend(to: source, active: model.activeChat, order: shown.map(\.id),
                                             toggle: !keys.contains(.shift))
                            return
                        }
                        selection = SidebarSelection()
                        model.messageLocation = nil
                        model.openHistory(url, id: row.id)
                    } label: {
                        conversation(row, name: title, unsent: draft.unsent, attachmentCount: draft.attachments, state: state, selected: highlighted, current: current,
                                     pinned: item.pinned.contains(row.id), unread: unread)
                    }
                    .id(source)
                    .buttonStyle(ControlStyle())
                    .accessibilityAddTraits(highlighted ? .isSelected : [])
                    .accessibilityValue(unread ? "Unread" : "")
                    .contextMenu {
                        if marked {
                            bulkActions(selectedChats(in: url, item: item), item: item, url: url)
                        } else {
                            Menu("Move to Project") { ProjectChoices(source: selected ? nil : source) }
                                .disabled(model.busy || state == .running || state == .paused)
                            Button("Rename…") { model.renameTitle = title; model.renameChat = source }.disabled(model.busy)
                            Button(item.pinned.contains(row.id) ? "Unpin" : "Pin") {
                                toggle(row.id, in: \.pinned, url: url)
                            }
                            if archive {
                                Button("Unarchive") { toggle(row.id, in: \.archived, url: url) }
                            }
                            Divider()
                            Button("Delete…", role: .destructive) {
                                deletion = ([source], title)
                            }.disabled(model.busy || state == .running)
                        }
                    }
                }
                if rows.count > SidebarRows.limit {
                    Button {
                        if all {
                            showingAll.remove(url)
                            if selecting { selection = SidebarSelection() }
                        } else {
                            showingAll.insert(url)
                        }
                    } label: {
                        Text(all ? "Show less" : "Show all \(rows.count)")
                            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                            .padding(.horizontal, FlightDeck.Spacing.small)
                            .frame(maxWidth: .infinity, minHeight: FlightDeck.Control.row, alignment: .leading)
                            .padding(.leading, chatIndent + FlightDeck.Spacing.panel)
                    }
                    .buttonStyle(ControlStyle())
                }
            }
        }
    }

    private func groupHeader(_ url: URL, item: ProjectHistory, general: Bool,
                             expanded: Bool, hiddenUnread: Int) -> some View {
        let selecting = selection.applies(to: url, connection: item.connectionKey)
        return HStack(spacing: 0) {
            Button {
                if selecting { selection = SidebarSelection() }
                if expanded { opened.remove(url) } else { opened.insert(url) }
                if item.collapsed != expanded {
                    model.projects[url.path, default: ProjectHistory()].collapsed = expanded
                }
            } label: {
                HStack(spacing: compact ? 3 : FlightDeck.Spacing.compact) {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(FlightDeck.TypeScale.caption).frame(width: 12).foregroundStyle(FlightDeck.muted)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: model.projectLabel(url)).lineLimit(1).truncationMode(.middle)
                            .font(compact ? FlightDeck.TypeScale.secondary.weight(.semibold) : FlightDeck.TypeScale.label)
                        if !expanded, let state = model.projectStatus(url, connection: item.connectionKey) {
                            Text(state.rawValue).font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.accent)
                        }
                    }
                    .padding(.vertical, FlightDeck.Spacing.tight)
                    Spacer(minLength: 0)
                    if item.favorite {
                        Image(systemName: "pin.fill").font(FlightDeck.TypeScale.caption)
                            .foregroundStyle(FlightDeck.muted)
                    }
                    if hiddenUnread > 0 {
                        Text("\(hiddenUnread)").foregroundStyle(FlightDeck.accent)
                            .font(FlightDeck.TypeScale.caption).accessibilityLabel("\(hiddenUnread) unread")
                    }
                }
                .padding(.leading, FlightDeck.Spacing.small)
                .padding(.trailing, compact ? 2 : FlightDeck.Spacing.small)
                .frame(minHeight: FlightDeck.Control.row)
            }
            .buttonStyle(ControlStyle())
            .accessibilityLabel(Text(verbatim: model.projectLabel(url)))
            .accessibilityValue(Text(verbatim: [
                expanded ? "Expanded" : "Collapsed",
                item.favorite ? "Pinned" : nil,
                hiddenUnread > 0 ? "\(hiddenUnread) unread" : nil,
                expanded ? nil : model.projectStatus(url, connection: item.connectionKey)?.rawValue
            ].compactMap { $0 }.joined(separator: ", ")))
            .help(general ? "Chats without a project" : url.path)
            if !general && !archive {
                Button { model.openHistory(url, id: nil) } label: { Image(systemName: "plus") }
                    .iconControl("New chat in " + model.projectLabel(url)).disabled(model.busy)
                Menu {
                    projectActions(url, item: item, general: false)
                } label: {
                    Image(systemName: "ellipsis").frame(width: 24, height: 28)
                }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("Manage " + model.projectLabel(url))
                .help("Manage project")
            }
        }
        .contextMenu { projectActions(url, item: item, general: general) }
    }

    @ViewBuilder
    private func projectActions(_ url: URL, item: ProjectHistory, general: Bool) -> some View {
        Button("Search conversations…") { model.showSearch(project: url) }
        if !general {
            Button("Rename in Sidebar…") {
                name = item.projectName ?? url.lastPathComponent
                renameProject = url
            }
            Button(item.favorite ? "Unpin Project" : "Pin Project") { model.projects[url.path]?.favorite.toggle() }
            Button("Open Project") { model.openUsingConnection(url) }
            Button("Open Offline") { model.openProject(url, offline: true) }
            Button("Open with Provider…") { model.setupProvider(for: url) }
            Button("Use Rexy Configuration") { model.openProject(url, offline: false) }
            Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
        }
        if !item.hidden.isEmpty {
            Button("Restore Hidden Chats") { model.projects[url.path]?.hidden = [] }
        }
        if !general {
            Divider()
            Button("Remove Project…", role: .destructive) { removingProject = url }
                .disabled(!model.canRemoveProject(url))
        }
    }

    @ViewBuilder
    private func bulkActions(_ chats: [SidebarChat], item: ProjectHistory, url: URL) -> some View {
        let ids = Set(chats.map(\.id))
        let allPinned = ids.isSubset(of: item.pinned)
        Button(allPinned ? "Unpin" : "Pin") {
            if allPinned { model.projects[url.path]?.pinned.subtract(ids) }
            else { model.projects[url.path]?.pinned.formUnion(ids) }
            selection = SidebarSelection()
        }
        if chats.contains(where: { item.isUnread($0.id, connection: $0.connection) }) {
            Button("Mark as Read") {
                var history = item
                for chat in chats { history.setUnread(false, for: chat.id, connection: chat.connection) }
                model.projects[url.path] = history
                selection = SidebarSelection()
            }
        }
        if archive {
            Button("Unarchive") {
                model.projects[url.path]?.archived.subtract(ids)
                selection = SidebarSelection()
            }
        }
        Divider()
        Button("Delete…", role: .destructive) { deletion = (chats, "") }
            .disabled(model.busy || chats.contains { model.status($0) == .running })
    }

    private var chatIndent: CGFloat { compact ? FlightDeck.Spacing.compact : FlightDeck.Spacing.row }

    private func conversation(_ row: ProjectHistory.Row, name: String, unsent: Bool, attachmentCount: Int,
                              state: ChatWork?, selected: Bool, current: Bool, pinned: Bool, unread: Bool) -> some View {
        let count = countedServer == currentServer && !selected ? counts[row.id] : nil
        let pending = current ? count ?? model.lastPendingCount(row.id) ?? 0 : 0
        return HStack(alignment: .firstTextBaseline, spacing: FlightDeck.Spacing.compact) {
            Circle().fill(unread ? FlightDeck.accent : .clear)
                .frame(width: 6, height: 6).frame(width: 10).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                HStack(spacing: FlightDeck.Spacing.compact) {
                    Text(verbatim: name).lineLimit(1).truncationMode(.middle)
                        .foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
                    Spacer(minLength: 0)
                    if pinned { Image(systemName: "pin.fill").font(FlightDeck.TypeScale.caption) }
                    if let state, !compact, state != .review || pending == 0 {
                        Text(state.rawValue).font(FlightDeck.TypeScale.caption).fixedSize()
                            .foregroundStyle(state.tint)
                    } else if !compact {
                        TimelineView(.periodic(from: .now, by: 60)) { context in
                            Text(row.age(at: context.date)).font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                        }.fixedSize()
                    }
                }
                let compactState = compact && (state != .review || pending == 0) ? state : nil
                if compactState != nil || unsent || pending > 0 {
                    HStack(spacing: FlightDeck.Spacing.small) {
                        if let compactState {
                            Text(compactState == .failed ? "Failed" : compactState.rawValue)
                                .foregroundStyle(compactState.tint)
                            if unsent || pending > 0 { Text("·").foregroundStyle(FlightDeck.muted) }
                        }
                        if unsent {
                            Text(attachmentCount == 0 || compact ? "Draft" : "Draft · \(attachmentCount) attached")
                                .foregroundStyle(FlightDeck.muted)
                        }
                        if pending > 0 { Text("\(pending) pending").layoutPriority(1) }
                    }
                    .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.accent)
                    .lineLimit(1)
                }
            }
        }
        .help(name + (row.activity.map { " · " + $0.formatted() } ?? ""))
        .padding(.leading, chatIndent)
        .padding(.horizontal, FlightDeck.Spacing.small)
        .padding(.vertical, FlightDeck.Spacing.compact)
        .frame(minHeight: FlightDeck.Control.row)
        .background(selected ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .contentShape(Rectangle())
    }

    private func toggle(_ id: String, in key: WritableKeyPath<ProjectHistory, Set<String>>, url: URL) {
        model.projects[url.path]?[keyPath: key].formSymmetricDifference([id])
    }
}

private extension ChatWork {
    var tint: Color {
        switch self {
        case .failed, .disconnected: FlightDeck.warning
        case .running: FlightDeck.working
        case .finished, .paused: FlightDeck.muted
        case .review: FlightDeck.accent
        }
    }
}
