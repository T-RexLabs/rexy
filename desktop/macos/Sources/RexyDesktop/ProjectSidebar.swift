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

    func openFirstMatch(_ query: String, archived: Bool, matches: [String: ConversationMatch] = [:]) -> Bool {
        guard !busy else { return false }
        for url in sortedProjects {
            guard let item = projects[url.path], !item.collapsed || !query.isEmpty,
                  let row = item.visible(search: query, archive: archived,
                                         matching: url == root ? Set(matches.keys) : []).first else { continue }
            openResult(url, id: row.id, match: url == root ? matches[row.id] : nil)
            return true
        }
        return false
    }

    func openResult(_ url: URL, id: String, match: ConversationMatch?) {
        guard !busy else { return }
        messageLocation = match?.sequence.map { MessageLocation(session: id, sequence: $0) }
        openHistory(url, id: id)
    }

    func trashConversation(_ id: String, in url: URL) {
        guard !busy, let item = projects[url.path], item.rows.contains(where: { $0.id == id }) else { return }
        if url == root && id == sessionID {
            guard !disconnected, !generating, !paused else {
                error = "Reconnect or finish the current request before moving this chat to Trash."
                return
            }
            let next = item.visible(search: "", archive: false).first { $0.id != id }
            select(next?.id ?? UUID().uuidString, trashing: id)
        } else {
            projects[url.path]?.moveToTrash(id)
        }
    }

    func recordHistory() {
        guard let root, let sessionID else { return }
        let key = root.path
        var item = projects[key] ?? ProjectHistory()
        if item.connection != activeConnection { item.rows = [] }
        item.removedFromSidebar = nil
        item.connection = activeConnection
        item.localOnly = localDraft
        let visibleSessions = sessions.filter { session in
            session.id == sessionID || session.title != nil || session.preview != nil ||
                session.fallbackTitle != nil || item.pinned.contains(session.id) ||
                item.archived.contains(session.id) || item.trashed.contains(session.id) || hasWork(session.id) ||
                historyDefaults.string(forKey: tabKey(session.id, project: key, connection: connectionKey) + ".goal") != nil ||
                item.movedTitles?[session.id] != nil
        }
        if let title = previous.first?.title {
            if item.movedTitles == nil { item.movedTitles = [:] }
            item.movedTitles?[sessionID] = title
        }
        item.record(visibleSessions, active: sessionID, provider: offline ? "offline" : provider?.rawValue ?? "configured",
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
        for (connection, ids) in previous.trash ?? [:] {
            if merged.trash == nil { merged.trash = [:] }
            merged.trash?[connection, default: []].formUnion(ids)
        }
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

    func rename(_ id: String, to title: String) {
        guard !disconnected, let workspace, !busy, !title.isEmpty else { return }
        Task {
            do {
                try await workspace.rename(id, title: title)
                let updated = try await workspace.sessions()
                if self.workspace === workspace { sessions = updated }
            } catch { self.error = error.localizedDescription }
        }
    }

    func openHistory(_ url: URL, id: String?) {
        guard !busy else { return }
        if let root, Workspace.projectRoot(url) == root,
           projects[url.path] == nil || url == root {
            if let id { select(id) }
            else { startInCurrentProject() }
            return
        }
        openUsingConnection(url, requested: id ?? UUID().uuidString)
    }
}

/// Bind transient hits to one live server, one visibility filter and one query.
struct SidebarScope: Equatable {
    let server: ObjectIdentifier?
    let projectPath: String?
    let connection: String
    let sessions: [String]
    let term: String
    let lastMessage: Int64?
    let active: String?

    @MainActor init(_ model: DesktopModel, query: String, archive: Bool) {
        server = model.disconnected ? nil : model.workspace.map(ObjectIdentifier.init)
        projectPath = model.root?.path
        connection = model.activeConnection ?? (model.offline ? "offline" : "configured")
        term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        active = model.sessionID
        lastMessage = term.isEmpty ? nil : model.transcript.messages.last?.sequence
        let project = model.root.flatMap { model.projects[$0.path] }
        let catalog = Set(model.sessions.map(\.id))
        sessions = project?.visible(search: "", archive: archive).map(\.id).filter(catalog.contains) ?? []
    }
}

struct SidebarResults {
    var scope: SidebarScope?
    var hits: [String: ConversationMatch] = [:]
    var searching = false
    var incomplete = false

    @MainActor
    func matches(for key: SidebarScope, in model: DesktopModel) -> [String: ConversationMatch] {
        guard !key.term.isEmpty else { return [:] }
        var result = scope == key ? hits : [:]
        for id in key.sessions {
            if let draft = model.draftMatch(id, term: key.term) { result[id] = draft }
        }
        return result
    }
}

struct ProjectSidebar: View {
    @EnvironmentObject private var model: DesktopModel
    let query: String
    let scope: SidebarScope
    @Binding var results: SidebarResults
    @State private var counts: [String: Int] = [:]
    @State private var countedServer: ObjectIdentifier?
    @Binding var archive: Bool
    @State private var renameProject: URL?
    @State private var renameID: String?
    @State private var name = ""

    var body: some View {
        let urls = model.sortedProjects
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if !urls.contains(where: { !model.isChats($0) }) {
                    Button("Open project…") { model.pickProject() }.padding(9)
                }
                ForEach(urls, id: \.path) { url in
                    VStack(alignment: .leading, spacing: 0) {
                        group(url, model.projects[url.path] ?? ProjectHistory())
                    }.padding(.bottom, 13)
                }
                if urls.contains(where: { model.projects[$0.path]?.trashed.isEmpty == false }) {
                    Menu("Trash", systemImage: "trash") {
                        ForEach(urls, id: \.path) { url in
                            if let item = model.projects[url.path], !item.trashed.isEmpty {
                                Section(model.projectLabel(url)) {
                                    ForEach(item.rows.filter { item.trashed.contains($0.id) }) { row in
                                        Button("Restore " + row.name) {
                                            model.projects[url.path]?.restore(row.id)
                                            archive = false
                                        }
                                    }
                                }
                            }
                        }
                    }
                    .menuStyle(.borderlessButton).padding(10).disabled(model.busy)
                }
                if urls.contains(where: { model.projects[$0.path]?.archived.isEmpty == false }) {
                    Button(archive ? "Back to conversations" : "Archived conversations") { archive.toggle() }
                        .font(FlightDeck.TypeScale.secondary).padding(10).foregroundStyle(FlightDeck.muted)
                }
            }
        }
        .task(id: scope) { await search(scope) }
        .task(id: pendingScope) { await refreshCounts(pendingScope) }
        .alert("Rename project in sidebar", isPresented: Binding(get: { renameProject != nil },
            set: { if !$0 { renameProject = nil } }), presenting: renameProject) { url in
            TextField("Project name", text: $name)
            Button("Rename") {
                let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
                model.projects[url.path]?.projectName = title.isEmpty ? nil : String(title.prefix(80))
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("Leave this blank to use the folder name. The folder stays in place.") }
        .alert("Rename conversation", isPresented: Binding(get: { renameID != nil },
            set: { if !$0 { renameID = nil } }), presenting: renameID) { id in
            TextField("Title", text: $name)
            Button("Rename") { model.rename(id, to: name.trimmingCharacters(in: .whitespacesAndNewlines)) }
            Button("Cancel", role: .cancel) {}
        }
    }

    private func search(_ key: SidebarScope) async {
        guard !Task.isCancelled else { return }
        results = SidebarResults(scope: key)
        guard !key.term.isEmpty, let server = model.workspace, key.server == ObjectIdentifier(server) else { return }
        results.searching = true
        let offline = model.offline
        do { try await Task.sleep(for: .milliseconds(180)) } catch { return }
        for id in key.sessions {
            do {
                let match = try await server.messageMatch(in: id, term: key.term, offline: offline)
                guard !Task.isCancelled, results.scope == key, model.workspace === server else { return }
                if let match {
                    results.hits[id] = match
                } else {
                    let earlier = try model.earlierChats(id)
                    results.hits[id] = earlier.reversed().lazy.flatMap(\.lines).compactMap {
                        ConversationMatch(text: $0.text, term: key.term)
                    }.first
                }
            } catch {
                guard !Task.isCancelled, results.scope == key else { return }
                results.incomplete = true
            }
        }
        if results.scope == key { results.searching = false }
    }

    private struct PendingScope: Equatable {
        let server: ObjectIdentifier?
        let ids: [String]
    }

    private var pendingScope: PendingScope {
        let pending = model.pendingReviews?.filter {
            $0.project == model.root?.path && $0.offline == model.offline && $0.connection == model.activeConnection
        }
        let ids = Set(pending?.map(\.session) ?? [])
        return PendingScope(server: scope.server, ids: scope.sessions.filter { $0 != scope.active && ids.contains($0) })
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
        let expanded = !item.collapsed || !query.isEmpty
        let current = url == model.root
        HStack {
            Button {
                model.projects[url.path, default: ProjectHistory()].collapsed.toggle()
            } label: {
                Label(model.projectLabel(url), systemImage: model.isChats(url) ? "bubble.left" : item.favorite ? "pin" : expanded ? "folder" : "folder.fill")
                    .lineLimit(1).font(FlightDeck.TypeScale.label)
            }.help(model.isChats(url) ? "Chats without a project" : url.path)
            Spacer()
            if !model.isChats(url) {
                Button { model.openHistory(url, id: nil) } label: { Image(systemName: "plus") }
                    .help("New chat in " + model.projectLabel(url)).disabled(model.busy)
            }
        }
        .padding(.horizontal, 9).frame(height: 30)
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
                }.disabled(current)
            }
        }
        if expanded {
            let matches = current ? results.matches(for: scope, in: model) : [:]
            let rows = item.visible(search: query, archive: archive, matching: Set(matches.keys))
            if !scope.term.isEmpty {
                if current && scope.server != nil {
                    let status = results.scope != scope || results.searching ? "Searching messages…"
                        : results.incomplete ? "Some chats unavailable" : rows.isEmpty ? "No matches" : "Titles, messages and drafts"
                    Text(status).font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted).padding(.leading, 32)
                } else {
                    Text(rows.isEmpty ? "No matching titles" : "Titles only")
                        .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted).padding(.leading, 32)
                }
            }
            ForEach(rows) { row in
                let selected = current && model.sessionID == row.id
                let match = matches[row.id]
                Button { model.openResult(url, id: row.id, match: match) } label: {
                    conversation(row, in: url, selected: selected, current: current, pinned: item.pinned.contains(row.id), match: match)
                }
                .accessibilityAddTraits(selected ? .isSelected : [])
                .help(row.name + (match.map { "\n" + $0.excerpt } ?? ""))
                .contextMenu {
                    if selected { Menu("Move to Project") { ProjectChoices() } }
                    Button("Rename…") { name = row.name; renameID = row.id }.disabled(!current || model.disconnected)
                    Button(item.pinned.contains(row.id) ? "Unpin" : "Pin") {
                        toggle(row.id, in: \.pinned, url: url)
                    }
                    Button(archive ? "Unarchive" : "Archive") { toggle(row.id, in: \.archived, url: url) }
                    Divider()
                    Button("Move to Trash", systemImage: "trash", role: .destructive) {
                        model.trashConversation(row.id, in: url)
                    }.disabled(model.busy)
                }
            }
        }
    }

    private func conversation(_ row: ProjectHistory.Row, in url: URL, selected: Bool, current: Bool,
                              pinned: Bool, match: ConversationMatch?) -> some View {
        let (text, attachmentCount) = current ? model.draftStatus(row.id)
            : model.parkedDraft(row.id, in: url, connection: model.projects[url.path]?.connectionKey ?? "")
        let unsent = !text.isEmpty || attachmentCount > 0 || model.hasPlan(row.id, in: url)
        let count = countedServer == scope.server && !selected ? counts[row.id] : nil
        let pending = current ? count ?? model.lastPendingCount(row.id) ?? 0 : 0
        return HStack(alignment: .firstTextBaseline, spacing: 6) {
            Circle().fill(selected ? FlightDeck.accent : .clear).frame(width: 6, height: 6).padding(.horizontal, 7)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    Text(verbatim: row.name).lineLimit(1).foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
                    Spacer(minLength: 0)
                    if pinned { Image(systemName: "pin.fill").font(FlightDeck.TypeScale.caption) }
                    TimelineView(.periodic(from: .now, by: 60)) { context in
                        Text(row.age(at: context.date)).font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                    }.fixedSize()
                }
                if let match {
                    Text(verbatim: match.excerpt).lineLimit(2).font(FlightDeck.TypeScale.caption)
                        .foregroundStyle(FlightDeck.muted).multilineTextAlignment(.leading)
                }
                if unsent || pending > 0 {
                    HStack(spacing: 8) {
                        if unsent {
                            Text(attachmentCount == 0 ? "Draft" : "Draft · \(attachmentCount) attached")
                        }
                        if pending > 0 { Text("\(pending) pending") }
                    }
                    .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.accent)
                }
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 6).frame(minHeight: 30)
        .background(selected ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .contentShape(Rectangle())
    }

    private func toggle(_ id: String, in key: WritableKeyPath<ProjectHistory, Set<String>>, url: URL) {
        model.projects[url.path]?[keyPath: key].formSymmetricDifference([id])
    }
}
