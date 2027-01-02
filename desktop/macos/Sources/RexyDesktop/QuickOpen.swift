import SwiftUI

struct QuickOpen: View {
    @EnvironmentObject private var model: DesktopModel
    let root: URL
    let findText: (String) -> Void
    let open: (ProjectFileTarget) -> Void
    @State private var text = ""
    @FocusState private var focused: Bool
    @State private var selected: String?
    @State private var hovered: String?
    @State private var refresh = UUID()
    @State private var index: ProjectFileIndex?
    @State private var results: ProjectFileIndex.Results?
    @State private var searched: String?
    @State private var issue: String?

    private var query: ProjectFileIndex.Query { .init(text) }
    private var rows: [ProjectFileIndex.Entry] { searched == query.lookup ? results?.rows ?? [] : [] }

    private func relative(_ url: URL) -> String? {
        guard url.pathComponents.starts(with: root.pathComponents) else { return nil }
        return url.pathComponents.dropFirst(root.pathComponents.count).joined(separator: "/")
    }

    private var openFiles: [String] {
        model.tabs.items.compactMap {
            if case .files(let file?) = $0.content { return relative(file) }
            return nil
        }
    }

    private var recent: [String] {
        let active = model.commandFile.flatMap(relative)
        let paths = model.tabs.recentFiles.compactMap(relative) + openFiles
        // Return with an empty query should switch away from the active tab.
        if let active, query.term.isEmpty {
            if query.line != nil { return [active] + paths }
            return paths.filter { $0 != active } + [active]
        }
        return paths
    }

    var body: some View {
        VStack(spacing: 0) {
            SearchField(prompt: "Search files by name or path", icon: "doc.text.magnifyingglass",
                        query: $text, focused: $focused, navigate: navigate)
            Hairline()
            if let index {
                fileList.task(id: query.lookup) { await search(index) }
            } else {
                placeholder(issue ?? "Finding project files…")
            }
            Hairline()
            SearchFooter(action: "Open", hasResults: !rows.isEmpty) {
                Text(verbatim: model.projectName).lineLimit(1).truncationMode(.middle)
                if let issue {
                    Text(issue).foregroundStyle(FlightDeck.warning)
                } else if index?.partial == true {
                    Text("Partial results").foregroundStyle(FlightDeck.warning)
                } else if let results, results.count > results.rows.count {
                    Text("First \(results.rows.count) of \(results.count)")
                }
                Button { reload() } label: { Image(systemName: "arrow.clockwise") }
                    .help("Refresh files").accessibilityLabel("Refresh files")
                if let line = query.line { Text("Line \(line)") }
                else { Text("Go to line · :42").help("Append :42 to open line 42") }
            }
        }
        .onChange(of: text) { if index != nil { issue = nil } }
        .task(id: refresh) {
            do {
                let snapshot = try await ProjectFileIndex.scan(root)
                if !Task.isCancelled { index = snapshot }
            } catch {
                if !Task.isCancelled { issue = "Couldn’t read this folder" }
            }
        }
    }

    @ViewBuilder private var fileList: some View {
        let items = rows
        let current = selected ?? items.first?.id
        if items.isEmpty {
            VStack(spacing: FlightDeck.Spacing.row) {
                if searched != query.lookup {
                    Text("Searching…")
                } else if index?.entries.isEmpty == true {
                    EmptyPane(title: "No project files", icon: "folder")
                } else {
                    EmptyPane(title: "No matching files", icon: "doc.text.magnifyingglass")
                    Button("Find in Project…") { findText(text) }
                        .foregroundStyle(FlightDeck.accent)
                }
            }
            .foregroundStyle(FlightDeck.muted)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            let opened = Set(openFiles)
            let visited = Set(model.tabs.recentFiles.compactMap(relative))
            ScrollViewReader { reader in
                ScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(items) { entry in
                            let status = opened.contains(entry.id) ? "Open" : visited.contains(entry.id) ? "Recent" : ""
                            row(entry, status: status, active: current == entry.id)
                        }
                    }
                    .padding(FlightDeck.Spacing.small)
                }
                .onChange(of: current) { if let current { reader.scrollTo(current) } }
            }
        }
    }

    private func placeholder(_ message: String) -> some View {
        Text(message).foregroundStyle(FlightDeck.muted)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func row(_ file: ProjectFileIndex.Entry, status: String, active: Bool) -> some View {
        Button { choose(file) } label: {
            HStack(spacing: FlightDeck.Spacing.row) {
                Image(systemName: "doc.text").frame(width: 18)
                    .foregroundStyle(active ? FlightDeck.accent : FlightDeck.muted).accessibilityHidden(true)
                Text(verbatim: file.name).lineLimit(1).truncationMode(.middle).layoutPriority(1)
                if !file.folder.isEmpty {
                    Text(verbatim: file.folder).lineLimit(1).truncationMode(.middle)
                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                }
                Spacer(minLength: 0)
                Text(status).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            }
            .padding(.horizontal, FlightDeck.Spacing.row).frame(height: 34)
            .background(active ? FlightDeck.active : hovered == file.id ? FlightDeck.panel : .clear,
                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .contentShape(Rectangle())
        }
        .onHover { inside in
            if inside { hovered = file.id }
            else if hovered == file.id { hovered = nil }
        }
        .help(file.id)
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    private func search(_ snapshot: ProjectFileIndex) async {
        let request = query
        guard let found = try? await snapshot.search(request, recent: recent),
              !Task.isCancelled, request.lookup == query.lookup else { return }
        selected = nil
        results = found
        searched = request.lookup
    }

    private func reload(_ message: String? = nil) {
        index = nil
        results = nil
        searched = nil
        issue = message
        refresh = UUID()
        focused = true
    }

    private func navigate(_ key: KeyEquivalent) {
        let items = rows
        guard !items.isEmpty else { return }
        let position = items.firstIndex { $0.id == selected } ?? 0
        if key == .return { choose(items[position]); return }
        let next = position + (key == .downArrow ? 1 : -1)
        if items.indices.contains(next) { selected = items[next].id }
    }

    private func choose(_ entry: ProjectFileIndex.Entry) {
        let target = ProjectFileTarget(root: root, path: entry.id, line: query.line)
        guard target.resolve(in: model.root) != nil else {
            reload("File unavailable. List refreshed.")
            return
        }
        open(target)
    }
}
