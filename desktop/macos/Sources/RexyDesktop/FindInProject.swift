import RexyClient
import SwiftUI

struct FindInProject: View {
    @EnvironmentObject private var model: DesktopModel
    let root: URL
    let open: (ProjectFileTarget) -> Void
    @State private var text: String
    @State private var caseSensitive: Bool
    @FocusState private var focused: Bool
    @State private var refresh = UUID()
    @State private var completed: Request?
    @State private var results = ProjectSearch.Results()
    @State private var selected = 0
    @State private var hovered: String?
    @State private var pending: ProjectSearch.Hit?
    @State private var issue: String?

    private struct Request: Equatable {
        let search: ProjectSearch
        let refresh: UUID
    }

    private var request: Request {
        Request(search: ProjectSearch(text: text, caseSensitive: caseSensitive), refresh: refresh)
    }

    private var rows: [ProjectSearch.Hit] { completed == request ? results.hits : [] }

    init(root: URL, initial: ProjectSearch, open: @escaping (ProjectFileTarget) -> Void) {
        self.root = root
        self.open = open
        _text = State(initialValue: initial.text)
        _caseSensitive = State(initialValue: initial.caseSensitive)
    }

    var body: some View {
        VStack(spacing: 0) {
            SearchField(prompt: "Find text in project", icon: "text.magnifyingglass",
                        query: $text, focused: $focused, navigate: navigate)
            Hairline()
            if let issue {
                Text(issue).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.warning)
                    .padding(.top, FlightDeck.Spacing.row)
            }
            content
            Hairline()
            SearchFooter(action: "Open", hasResults: !rows.isEmpty) {
                Text(verbatim: model.projectName).lineLimit(1).truncationMode(.middle)
                Button {
                    caseSensitive.toggle()
                    focused = true
                } label: {
                    Text("Aa").font(FlightDeck.TypeScale.heading)
                        .foregroundStyle(caseSensitive ? FlightDeck.accent : FlightDeck.muted)
                        .frame(width: 30, height: 24)
                        .background(caseSensitive ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: 5))
                }
                .help("Match case").accessibilityLabel("Match case")
                .accessibilityValue(caseSensitive ? "On" : "Off")
                Button { reload() } label: { Image(systemName: "arrow.clockwise") }
                    .disabled(request.search.empty)
                    .help("Refresh results").accessibilityLabel("Refresh results")
                if completed == request {
                    if !results.hits.isEmpty {
                        Text(results.hits.count == 1 ? "1 line" : "\(results.hits.count) lines")
                    }
                    if results.partial {
                        Text("Partial results").foregroundStyle(FlightDeck.warning)
                            .help("Some files could not be searched or a search limit was reached.")
                    }
                }
            }
        }
        .onChange(of: request.search) { issue = nil }
        .task(id: request) { await search(request) }
        .task(id: pending) {
            if let pending { await choose(pending) }
        }
    }

    @ViewBuilder private var content: some View {
        let hits = rows
        if hits.isEmpty {
            Group {
                if request.search.empty {
                    Label("Search across project files", systemImage: "doc.text.magnifyingglass")
                } else if completed != request {
                    ProgressView("Searching…").controlSize(.small)
                } else if results.partial {
                    Text("No matches in the files searched")
                } else {
                    EmptyPane(title: "No matching lines", icon: "magnifyingglass", detail: "Try a different phrase or check the search options.")
                }
            }
            .foregroundStyle(FlightDeck.muted)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollViewReader { reader in
                ScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(hits.indices, id: \.self) { index in
                            row(hits[index], index: index)
                        }
                    }
                    .padding(FlightDeck.Spacing.small)
                }
                .onChange(of: selected, initial: true) { reader.scrollTo(selected) }
            }
        }
    }

    private func row(_ hit: ProjectSearch.Hit, index: Int) -> some View {
        Button { pending = hit } label: {
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                HStack(spacing: FlightDeck.Spacing.compact) {
                    Text(verbatim: hit.path).lineLimit(1).truncationMode(.middle)
                    Text("L\(hit.line)").foregroundStyle(FlightDeck.muted)
                }
                .font(FlightDeck.TypeScale.secondary)
                (Text(verbatim: String(hit.before.drop(while: \.isWhitespace)))
                    + Text(verbatim: hit.match).foregroundColor(FlightDeck.accent).bold()
                    + Text(verbatim: hit.after))
                    .font(FlightDeck.TypeScale.code).lineLimit(1)
            }
            .padding(.horizontal, FlightDeck.Spacing.row).frame(maxWidth: .infinity, minHeight: 50, alignment: .leading)
            .background(selected == index ? FlightDeck.active : hovered == hit.id ? FlightDeck.panel : .clear,
                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .contentShape(Rectangle())
        }
        .accessibilityLabel("\(hit.path), line \(hit.line), \(hit.before)\(hit.match)\(hit.after)")
        .accessibilityAddTraits(selected == index ? .isSelected : [])
        .onHover { inside in
            if inside { hovered = hit.id }
            else if hovered == hit.id { hovered = nil }
        }
    }

    private func search(_ request: Request) async {
        pending = nil
        selected = 0
        completed = nil
        results = ProjectSearch.Results()
        guard !request.search.empty else { return }
        do {
            try await Task.sleep(for: .milliseconds(160))
            let found = try await request.search.run(in: root)
            guard !Task.isCancelled else { return }
            results = found
            // Reopening Find after inspecting a hit should resume at that line.
            if request.search == model.tabs.projectSearch, let file = model.commandFile,
               let line = model.tabs.previousSelection(in: model.tabs.active.id)?.lowerBound,
               let index = found.hits.firstIndex(where: { $0.line == line && root.appendingPathComponent($0.path) == file }) {
                selected = index
            }
        } catch {
            guard !Task.isCancelled else { return }
            issue = "Couldn’t read this project."
            results.partial = true
        }
        completed = request
    }

    private func navigate(_ key: KeyEquivalent) {
        guard rows.indices.contains(selected) else { return }
        if key == .return {
            pending = rows[selected]
            return
        }
        let next = selected + (key == .downArrow ? 1 : -1)
        if rows.indices.contains(next) { selected = next }
    }

    private func reload(_ message: String? = nil) {
        issue = message
        refresh = UUID()
        focused = true
    }

    private func choose(_ hit: ProjectSearch.Hit) async {
        guard let completed, completed == request else { return }
        let current = await completed.search.isCurrent(hit, in: root)
        guard !Task.isCancelled, completed == request, pending == hit else { return }
        let target = ProjectFileTarget(root: root, path: hit.path, line: hit.line, search: completed.search)
        guard current, target.resolve(in: model.root) != nil else {
            reload("This match changed. Check the refreshed results.")
            return
        }
        open(target)
    }
}
