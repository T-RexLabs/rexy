import RexyClient
import SwiftUI

extension DesktopModel {
    static var historyKey: String { "desktop.projectIndex.v1" }
    static var orderKey: String { "desktop.projectOrder.v1" }

    static func restoreOrder(_ paths: [String], projects: [String: ProjectHistory]) -> [URL] {
        var remaining = Set(projects.keys)
        let ordered = paths.filter { remaining.remove($0) != nil }
        // Earlier versions stored only the index, in alphabetical path order on display.
        return (ordered + remaining.sorted()).map { URL(fileURLWithPath: $0, isDirectory: true) }
    }

    var sortedProjects: [URL] {
        recent.sorted { projects[$0.path]?.favorite == true && projects[$1.path]?.favorite != true }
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

    func recordHistory() {
        guard let root, let sessionID else { return }
        let key = root.path
        var item = projects[key] ?? ProjectHistory()
        if item.connection != activeConnection { item.rows = [] }
        item.connection = activeConnection
        item.record(sessions, active: sessionID, provider: offline ? "offline" : provider?.rawValue ?? "configured",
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
            select(id ?? UUID().uuidString)
            return
        }
        let mode = projects[url.path]?.provider
        let target = id ?? UUID().uuidString
        if let mode, Provider(rawValue: mode) != nil {
            setupProvider(for: url)
            historyTarget = target
        } else {
            openProject(url, offline: mode != "configured", requested: target)
        }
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
                if urls.isEmpty {
                    Button("Open project…") { model.chooseProject(offline: true) }.padding(9)
                }
                ForEach(urls, id: \.path) { url in
                    VStack(alignment: .leading, spacing: 0) {
                        group(url, model.projects[url.path] ?? ProjectHistory())
                    }.padding(.bottom, 13)
                }
                if model.projects.values.contains(where: { !$0.archived.isEmpty }) {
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
                if let match { results.hits[id] = match }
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
                Label(item.projectName ?? url.lastPathComponent, systemImage: item.favorite ? "pin" : expanded ? "folder" : "folder.fill")
                    .lineLimit(1).font(FlightDeck.TypeScale.label)
            }.help(url.path)
            Spacer()
            Button { model.openHistory(url, id: nil) } label: { Image(systemName: "plus") }
                .help("New chat in " + url.lastPathComponent).disabled(model.busy)
        }
        .padding(.horizontal, 9).frame(height: 30)
        .contextMenu {
            Button("Rename in Sidebar…") {
                name = item.projectName ?? url.lastPathComponent
                renameProject = url
            }
            Button(item.favorite ? "Unpin Project" : "Pin Project") { model.projects[url.path]?.favorite.toggle() }
            Button("Open Offline") { model.openProject(url, offline: true) }
            Button("Open with Provider…") { model.setupProvider(for: url) }
            Button("Use Rexy Configuration") { model.openProject(url, offline: false) }
            Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
            Button("Restore Hidden Chats") { model.projects[url.path]?.hidden = [] }.disabled(item.hidden.isEmpty)
            Button("Remove from Sidebar") {
                model.recent.removeAll { $0.path == url.path }
                model.projects[url.path] = nil
            }.disabled(current)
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
                    conversation(row, selected: selected, current: current, pinned: item.pinned.contains(row.id), match: match)
                }
                .accessibilityAddTraits(selected ? .isSelected : [])
                .help(row.name + (match.map { "\n" + $0.excerpt } ?? ""))
                .contextMenu {
                    Button("Rename…") { name = row.name; renameID = row.id }.disabled(!current || model.disconnected)
                    Button(item.pinned.contains(row.id) ? "Unpin" : "Pin") {
                        toggle(row.id, in: \.pinned, url: url)
                    }
                    Button(archive ? "Unarchive" : "Archive") { toggle(row.id, in: \.archived, url: url) }
                    Button("Remove from Sidebar") { toggle(row.id, in: \.hidden, url: url) }
                }
            }
        }
    }

    private func conversation(_ row: ProjectHistory.Row, selected: Bool, current: Bool,
                              pinned: Bool, match: ConversationMatch?) -> some View {
        let (text, attachmentCount) = current ? model.draftStatus(row.id) : ("", 0)
        let unsent = !text.isEmpty || attachmentCount > 0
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
