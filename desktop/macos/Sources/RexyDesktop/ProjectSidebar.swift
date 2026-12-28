import RexyClient
import SwiftUI

extension DesktopModel {
    static var historyKey: String { "desktop.projectIndex.v1" }

    var sortedProjects: [URL] {
        recent.sorted { projects[$0.path]?.favorite == true && projects[$1.path]?.favorite != true }
    }

    func openFirstMatch(_ query: String, archived: Bool) -> Bool {
        guard !busy else { return false }
        for url in sortedProjects {
            guard let item = projects[url.path], !item.collapsed || !query.isEmpty,
                  let row = item.visible(search: query, archive: archived).first else { continue }
            openHistory(url, id: row.id)
            return true
        }
        return false
    }

    func recordHistory() {
        guard let root, let sessionID else { return }
        let key = root.path
        var item = projects[key] ?? ProjectHistory()
        item.connection = activeConnection
        item.record(sessions, active: sessionID, provider: offline ? "offline" : provider?.rawValue ?? "configured")
        if projects[key] != item { projects[key] = item }
    }

    func rename(_ id: String, to title: String) {
        guard let workspace, !busy, !title.isEmpty else { return }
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
        if url == root { select(id ?? UUID().uuidString); return }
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

struct ProjectSidebar: View {
    @EnvironmentObject private var model: DesktopModel
    let query: String
    @Binding var archive: Bool
    @State private var renameProject: URL?
    @State private var renameID: String?
    @State private var name = ""

    var body: some View {
        let urls = model.sortedProjects
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 4) {
                if urls.isEmpty {
                    Button("Open project…") { model.chooseProject(offline: true) }.padding(9)
                }
                ForEach(urls, id: \.path) { url in
                    group(url, model.projects[url.path] ?? ProjectHistory())
                }
                if model.projects.values.contains(where: { !$0.archived.isEmpty }) {
                    Button(archive ? "Back to conversations" : "Archived conversations") { archive.toggle() }
                        .font(.callout).padding(10).foregroundStyle(FlightDeck.muted)
                }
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
        .alert("Rename conversation", isPresented: Binding(get: { renameID != nil },
            set: { if !$0 { renameID = nil } }), presenting: renameID) { id in
            TextField("Title", text: $name)
            Button("Rename") { model.rename(id, to: name.trimmingCharacters(in: .whitespacesAndNewlines)) }
            Button("Cancel", role: .cancel) {}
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
                    .lineLimit(1).font(.headline)
            }.help(url.path)
            Spacer()
            Button { model.openHistory(url, id: nil) } label: { Image(systemName: "plus") }
                .help("New chat in " + url.lastPathComponent).disabled(model.busy)
        }
        .padding(9)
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
            let rows = item.visible(search: query, archive: archive)
            if rows.isEmpty && !query.isEmpty { Text("No matches").foregroundStyle(FlightDeck.muted).padding(.leading, 32) }
            ForEach(rows) { row in
                let selected = current && model.sessionID == row.id
                Button { model.openHistory(url, id: row.id) } label: {
                    HStack(spacing: 9) {
                        Circle().fill(selected ? FlightDeck.accent : .clear).frame(width: 6, height: 6)
                        Text(row.name).lineLimit(1).foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
                        Spacer(minLength: 0)
                        if item.pinned.contains(row.id) { Image(systemName: "pin.fill").font(.caption) }
                        TimelineView(.periodic(from: .now, by: 60)) { context in
                            Text(row.age(at: context.date)).font(.caption).foregroundStyle(FlightDeck.muted)
                        }.fixedSize()
                    }
                    .padding(.horizontal, 12).frame(height: 34)
                    .background(selected ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                    .contentShape(Rectangle())
                }
                .accessibilityAddTraits(selected ? .isSelected : [])
                .help(row.name)
                .contextMenu {
                    Button("Rename…") { name = row.name; renameID = row.id }.disabled(!current)
                    Button(item.pinned.contains(row.id) ? "Unpin" : "Pin") {
                        toggle(row.id, in: \.pinned, url: url)
                    }
                    Button(archive ? "Unarchive" : "Archive") { toggle(row.id, in: \.archived, url: url) }
                    Button("Remove from Sidebar") { toggle(row.id, in: \.hidden, url: url) }
                }
            }
        }
    }

    private func toggle(_ id: String, in key: WritableKeyPath<ProjectHistory, Set<String>>, url: URL) {
        model.projects[url.path]?[keyPath: key].formSymmetricDifference([id])
    }
}
