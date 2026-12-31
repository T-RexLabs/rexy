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
            if left.path == chats || right.path == chats { return left.path == chats && right.path != chats }
            return projects[left.path]?.favorite == true && projects[right.path]?.favorite != true
        }
    }

    func recordHistory() {
        guard historyRecovery == nil, let root, let sessionID else { return }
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

struct ProjectSidebar: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var counts: [String: Int] = [:]
    @State private var countedServer: ObjectIdentifier?
    @Binding var archive: Bool
    @State private var renameProject: URL?
    @State private var selection = SidebarSelection()
    @State private var deletion: (chats: [SidebarChat], title: String)?
    @State private var name = ""

    var body: some View {
        let urls = model.sortedProjects
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if !archive && !urls.contains(where: { !model.isChats($0) }) {
                    Button("Open project…", systemImage: "folder") { model.pickProject() }
                        .foregroundStyle(FlightDeck.muted).padding(9)
                }
                ForEach(urls, id: \.path) { url in
                    // A chat group can span many screens. Estimate individual rows, not whole projects.
                    group(url, model.projects[url.path] ?? ProjectHistory())
                    Color.clear.frame(height: FlightDeck.Spacing.row)
                }
                if archive || urls.contains(where: { model.projects[$0.path]?.archived.isEmpty == false }) {
                    Button(archive ? "Back to conversations" : "Archived conversations") { archive.toggle() }
                        .font(FlightDeck.TypeScale.secondary).padding(FlightDeck.Spacing.row).foregroundStyle(FlightDeck.muted)
                }
            }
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

    @ViewBuilder
    private func group(_ url: URL, _ item: ProjectHistory) -> some View {
        let expanded = !item.collapsed
        let current = url == model.root
        let rows = item.visible(search: "", archive: archive)
        let selecting = selection.applies(to: url, connection: item.connectionKey)
        let chosen = selecting ? rows.filter { selection.ids.contains($0.id) }.map {
            SidebarChat(url: url, id: $0.id, connection: item.connectionKey)
        } : []
        HStack {
            Button {
                selection = SidebarSelection()
                model.projects[url.path, default: ProjectHistory()].collapsed.toggle()
            } label: {
                Label(model.projectLabel(url), systemImage: model.isChats(url) ? "bubble.left" : item.favorite ? "pin" : expanded ? "folder" : "folder.fill")
                    .lineLimit(1).font(FlightDeck.TypeScale.label)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(ControlStyle())
            .accessibilityValue(expanded ? "Expanded" : "Collapsed")
            .help(model.isChats(url) ? "Chats without a project" : url.path)
            if !expanded, let state = model.projectStatus(url, connection: item.connectionKey) {
                Text(state.rawValue).font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.accent)
            }
            if !chosen.isEmpty {
                Menu("\(chosen.count) selected") { bulkActions(chosen, item: item, url: url) }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                Button { selection = SidebarSelection() } label: { Image(systemName: "xmark") }
                    .iconControl("Clear selection")
                    .keyboardShortcut(.cancelAction)
            } else if !model.isChats(url) {
                Button { model.openHistory(url, id: nil) } label: { Image(systemName: "plus") }
                    .iconControl("New chat in " + model.projectLabel(url)).disabled(model.busy)
            }
        }
        .padding(.horizontal, FlightDeck.Spacing.small).frame(height: FlightDeck.Control.row)
        .contextMenu {
            if !model.isChats(url) {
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
            if !model.isChats(url) {
                Button("Remove Project from Sidebar") {
                    model.recent.removeAll { $0.path == url.path }
                    model.projects[url.path]?.removedFromSidebar = true
                }.disabled(current || model.hasWorkRunning(in: url))
            }
        }
        if expanded {
            ForEach(rows) { row in
                let selected = !model.showingLibrary && current && model.sessionID == row.id
                let draft = model.composerDraft(row.id, in: url, connection: item.connectionKey)
                let title = row.name == "New conversation" ? draft?.sidebarTitle ?? "New chat" : row.name
                let source = SidebarChat(url: url, id: row.id, connection: item.connectionKey)
                let state = model.status(source)
                let marked = selecting && selection.ids.contains(row.id)
                let highlighted = selection.ids.isEmpty ? selected : marked
                let unread = item.isUnread(row.id, connection: source.connection)
                Button {
                    let keys = NSApp.currentEvent?.modifierFlags ?? NSEvent.modifierFlags
                    if keys.contains(.shift) || keys.contains(.command) {
                        selection.extend(to: source, active: model.activeChat, order: rows.map(\.id),
                                         toggle: !keys.contains(.shift))
                        return
                    }
                    selection = SidebarSelection()
                    model.messageLocation = nil
                    model.openHistory(url, id: row.id)
                } label: {
                    conversation(row, name: title, draft: draft, state: state, selected: highlighted, current: current,
                                 pinned: item.pinned.contains(row.id), unread: unread)
                }
                .buttonStyle(ControlStyle())
                .accessibilityAddTraits(highlighted ? .isSelected : [])
                .accessibilityValue(unread ? "Unread" : "")
                .contextMenu {
                    if marked {
                        bulkActions(chosen, item: item, url: url)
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

    private func conversation(_ row: ProjectHistory.Row, name: String, draft: ComposerDraft?,
                              state: ChatWork?, selected: Bool, current: Bool, pinned: Bool, unread: Bool) -> some View {
        let attachmentCount = draft?.annotations.count ?? 0
        let unsent = draft?.unsent == true
        let count = countedServer == currentServer && !selected ? counts[row.id] : nil
        let pending = current ? count ?? model.lastPendingCount(row.id) ?? 0 : 0
        return HStack(alignment: .firstTextBaseline, spacing: FlightDeck.Spacing.compact) {
            Circle().fill(unread ? FlightDeck.accent : .clear).frame(width: 6, height: 6).padding(.horizontal, FlightDeck.Spacing.small)
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                HStack(spacing: FlightDeck.Spacing.compact) {
                    Text(verbatim: name).lineLimit(1).foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
                    Spacer(minLength: 0)
                    if pinned { Image(systemName: "pin.fill").font(FlightDeck.TypeScale.caption) }
                    if let state, state != .review || pending == 0 {
                        Text(state.rawValue).font(FlightDeck.TypeScale.caption).fixedSize()
                            .foregroundStyle(state == .finished ? FlightDeck.muted : FlightDeck.accent)
                    } else {
                        TimelineView(.periodic(from: .now, by: 60)) { context in
                            Text(row.age(at: context.date)).font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                        }.fixedSize()
                    }
                }
                if unsent || pending > 0 {
                    HStack(spacing: FlightDeck.Spacing.small) {
                        if unsent {
                            Text(attachmentCount == 0 ? "Draft" : "Draft · \(attachmentCount) attached")
                        }
                        if pending > 0 { Text("\(pending) pending") }
                    }
                    .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.accent)
                }
            }
        }
        .help(name)
        .padding(.horizontal, FlightDeck.Spacing.small).padding(.vertical, FlightDeck.Spacing.compact).frame(minHeight: FlightDeck.Control.row)
        .background(selected ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .contentShape(Rectangle())
    }

    private func toggle(_ id: String, in key: WritableKeyPath<ProjectHistory, Set<String>>, url: URL) {
        model.projects[url.path]?[keyPath: key].formSymmetricDifference([id])
    }
}
