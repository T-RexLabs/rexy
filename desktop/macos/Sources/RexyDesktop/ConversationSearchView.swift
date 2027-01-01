import RexyClient
import SwiftUI

struct ConversationSearch: View {
    @EnvironmentObject private var model: DesktopModel
    @FocusState private var focused: Bool
    @State private var query = ""
    @State private var filters: ConversationFilters
    @State private var selection: SidebarChat?
    @State private var hovered: SidebarChat?
    @State private var scanned: ConversationSearchScope?
    @State private var messages: [SidebarChat: ConversationMatch] = [:]
    @State private var searching = false
    @State private var incomplete = false
    let commands: (String) -> Void
    let open: (ConversationResult) -> Void

    init(project: URL?, archive: Bool, commands: @escaping (String) -> Void, open: @escaping (ConversationResult) -> Void) {
        _filters = State(initialValue: ConversationFilters(project: project, archive: archive))
        self.commands = commands
        self.open = open
    }

    var body: some View {
        let scope = ConversationSearchScope(model, query: query, filters: filters)
        let results = scope.results(messages: scanned == scope ? messages : [:])
        let duplicates = ConversationResult.duplicateTitles(in: results)
        let selected = results.first { $0.id == selection } ?? results.first
        let loading = scope.searchesMessages && (scanned != scope || searching)
        let unavailable = scanned == scope && incomplete
        VStack(spacing: 0) {
            SearchField(prompt: "Search conversations", icon: "magnifyingglass", query: $query,
                        focused: $focused, navigate: navigate)
            filterBar
            Hairline()
            if results.isEmpty {
                emptyState(loading: loading, unavailable: unavailable)
            } else {
                ScrollViewReader { reader in
                    ScrollView {
                        LazyVStack(spacing: 2) {
                            ForEach(results) { result in
                                row(result, term: scope.term, duplicate: duplicates.contains(result.id), selected: result.id == selected?.id)
                            }
                        }
                        .padding(FlightDeck.Spacing.small)
                    }
                    .onChange(of: selected?.id) {
                        if let selected { reader.scrollTo(selected.id) }
                    }
                }
            }
            Hairline()
            SearchFooter(action: "Open", hasResults: !results.isEmpty) {
                if loading {
                    ProgressView().controlSize(.small)
                    Text("Searching messages…")
                } else if unavailable {
                    Text("Some conversations unavailable").foregroundStyle(FlightDeck.warning)
                } else {
                    Text(results.count == 1 ? "1 conversation" : "\(results.count) conversations")
                }
                if query.isEmpty {
                    Button("> Commands") { commands("") }
                        .help("Type > to search for commands")
                }
            }
        }
        .onChange(of: query) {
            if query.hasPrefix(">") { commands(String(query.dropFirst()).trimmingCharacters(in: .whitespaces)) }
        }
        .onChange(of: filters) { focused = true }
        .task(id: scope) { await search(scope) }
    }

    private func navigate(_ key: KeyEquivalent) {
        // Message hits can arrive without another edit to the text field.
        // Resolve the selection when the key is pressed.
        let scope = ConversationSearchScope(model, query: query, filters: filters)
        let rows = scope.results(messages: scanned == scope ? messages : [:])
        guard !rows.isEmpty else { return }
        let index = rows.firstIndex { $0.id == selection } ?? 0
        if key == .return {
            if !model.busy { open(rows[index]) }
        } else {
            let next = index + (key == .downArrow ? 1 : -1)
            if rows.indices.contains(next) { selection = rows[next].id }
        }
    }

    private var filterBar: some View {
        HStack(spacing: FlightDeck.Spacing.small) {
            filterMenu("Project", icon: "folder", value: $filters.project,
                       options: [nil] + model.sortedProjects.map(Optional.some)) {
                $0.map(projectName) ?? "All projects"
            }
            filterMenu("Search in", icon: "text.alignleft", value: $filters.field,
                       options: ConversationFilters.Field.allCases) { $0.rawValue }.fixedSize()
            filterMenu("Last activity", icon: "calendar", value: $filters.activity,
                       options: ConversationFilters.Activity.allCases) { $0.rawValue }.fixedSize()
            Button { filters.pinned.toggle() } label: {
                filterLabel("Pinned", icon: filters.pinned ? "pin.fill" : "pin", active: filters.pinned, menu: false)
            }
            .keyboardAction { filters.pinned.toggle() }
            .accessibilityAddTraits(filters.pinned ? .isSelected : [])
            if filters.archive || model.sortedProjects.contains(where: { model.projects[$0.path]?.archived.isEmpty == false }) {
                Button { filters.archive.toggle() } label: {
                    filterLabel("Archived", icon: "archivebox", active: filters.archive, menu: false)
                }
                .keyboardAction { filters.archive.toggle() }
                .accessibilityAddTraits(filters.archive ? .isSelected : [])
            }
            Spacer(minLength: 0)
            if filters != ConversationFilters() {
                Button("Reset") { filters = ConversationFilters() }
                    .foregroundStyle(FlightDeck.accent)
                    .keyboardAction { filters = ConversationFilters() }
                    .accessibilityLabel("Reset filters")
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .padding(.horizontal, FlightDeck.Spacing.panel).padding(.bottom, FlightDeck.Spacing.row)
    }

    private func filterMenu<Value: Equatable>(_ name: String, icon: String, value: Binding<Value>,
                                               options: [Value], title: (Value) -> String) -> some View {
        let current = title(value.wrappedValue)
        return filterLabel(current, icon: icon, active: value.wrappedValue != options.first)
            .accessibilityHidden(true)
            .overlay {
                SearchFilterMenu(name: name, titles: options.map(title),
                                 selected: options.firstIndex(of: value.wrappedValue)) { index in
                    value.wrappedValue = options[index]
                }
            }
    }

    private func filterLabel(_ title: String, icon: String, active: Bool, menu: Bool = true) -> some View {
        HStack(spacing: FlightDeck.Spacing.compact) {
            Image(systemName: icon).accessibilityHidden(true)
            Text(verbatim: title).lineLimit(1).truncationMode(.middle)
            if menu {
                Image(systemName: "chevron.down").font(FlightDeck.TypeScale.caption).accessibilityHidden(true)
            }
        }
        .padding(.horizontal, FlightDeck.Spacing.small).frame(height: 26)
        .contentShape(Rectangle())
        .foregroundStyle(active ? FlightDeck.accent : FlightDeck.muted)
        .background(active ? FlightDeck.accent.opacity(0.12) : FlightDeck.panel,
                    in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }

    private func projectName(_ url: URL) -> String {
        model.isChats(url) ? "No project" : model.projectLabel(url)
    }

    private func row(_ result: ConversationResult, term: String, duplicate: Bool, selected: Bool) -> some View {
        Button { open(result) } label: {
            HStack(alignment: .firstTextBaseline, spacing: FlightDeck.Spacing.row) {
                Image(systemName: result.pinned ? "pin.fill" : "bubble.left")
                    .foregroundStyle(selected ? FlightDeck.accent : FlightDeck.muted)
                VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                    HStack(spacing: FlightDeck.Spacing.small) {
                        highlighted(result.title, term: term)
                            .font(FlightDeck.TypeScale.label).lineLimit(1).truncationMode(.middle)
                        if result.hasDraft {
                            Text("Draft").foregroundStyle(FlightDeck.accent).font(FlightDeck.TypeScale.caption)
                        }
                        Spacer(minLength: 0)
                        Text(projectName(result.id.url)).lineLimit(1).truncationMode(.middle)
                            .frame(maxWidth: 165, alignment: .trailing)
                        if let date = result.activity {
                            Text(date, format: .dateTime.month(.abbreviated).day().year()).fixedSize()
                        }
                    }
                    .font(FlightDeck.TypeScale.secondary)
                    if duplicate {
                        HStack(spacing: FlightDeck.Spacing.small) {
                            if let date = result.activity {
                                Text(date, format: .dateTime.hour().minute().second())
                            }
                            Text(verbatim: "#" + result.id.reference.suffix(6))
                        }
                        .font(FlightDeck.TypeScale.caption.monospacedDigit())
                    }
                    if let match = result.match, match.excerpt != result.title {
                        highlighted(match.excerpt, term: term).lineLimit(2)
                            .font(FlightDeck.TypeScale.secondary).multilineTextAlignment(.leading)
                    }
                }
            }
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, FlightDeck.Spacing.row).padding(.vertical, FlightDeck.Spacing.row)
            .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
            .background(selected ? FlightDeck.active : hovered == result.id ? FlightDeck.panel : .clear,
                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .contentShape(Rectangle())
        }
        .onHover { inside in
            if inside { hovered = result.id }
            else if hovered == result.id { hovered = nil }
        }
        .disabled(model.busy)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func highlighted(_ text: String, term: String) -> Text {
        var value = AttributedString(text)
        if !term.isEmpty, let range = value.range(of: term, options: [.caseInsensitive, .diacriticInsensitive]) {
            value[range].foregroundColor = FlightDeck.accent
        }
        return Text(value).foregroundColor(FlightDeck.text)
    }

    private func emptyState(loading: Bool, unavailable: Bool) -> some View {
        VStack(spacing: FlightDeck.Spacing.small) {
            if loading {
                Color.clear
            } else if filters.field == .messages && query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text("Enter a phrase to search messages")
            } else {
                EmptyPane(title: unavailable ? "No matches in available conversations" : "No conversations found",
                          icon: "magnifyingglass", detail: "Try a different phrase or clear the filters.")
            }
        }
        .foregroundStyle(FlightDeck.muted)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func search(_ scope: ConversationSearchScope) async {
        guard !Task.isCancelled else { return }
        selection = nil
        messages = [:]
        scanned = scope
        incomplete = false
        searching = scope.searchesMessages
        guard searching else { return }
        do { try await Task.sleep(for: .milliseconds(180)) } catch { return }
        let span = DesktopTelemetry.begin(.search)
        defer { span?.end([.cancelled: Task.isCancelled ? 1 : 0, .rows: scope.candidates.count]) }
        // Preserve progressive results on slow histories without sorting
        // and laying out the entire list once per matching conversation.
        var hits = [SidebarChat: ConversationMatch]()
        var nextUpdate = ContinuousClock.now.advanced(by: .milliseconds(100))
        for row in scope.candidates where row.match == nil {
            do {
                try Task.checkCancellation()
                let hit = try await model.searchMessages(row.id, term: scope.term)
                guard !Task.isCancelled else { return }
                if let hit { hits[row.id] = hit }
            } catch {
                guard !Task.isCancelled else { return }
                if !incomplete { incomplete = true }
            }
            if ContinuousClock.now >= nextUpdate && hits.count != messages.count {
                messages = hits
                nextUpdate = ContinuousClock.now.advanced(by: .milliseconds(100))
            }
        }
        guard !Task.isCancelled else { return }
        if hits.count != messages.count { messages = hits }
        searching = false
    }
}

private extension View {
    func keyboardAction(_ action: @escaping () -> Void) -> some View {
        focusable(interactions: .edit)
            .onKeyPress(keys: [.space, .return]) { _ in
                action()
                return .handled
            }
    }
}

// Use a native pull-down so Tab and Space work even when macOS keyboard
// navigation is limited to text fields. SwiftUI draws the visible label.
private struct SearchFilterMenu: NSViewRepresentable {
    let name: String
    let titles: [String]
    let selected: Int?
    let choose: (Int) -> Void

    final class Control: NSPopUpButton {
        var choose: ((Int) -> Void)?
        override var acceptsFirstResponder: Bool { true }
        override var canBecomeKeyView: Bool { true }

        override func keyDown(with event: NSEvent) {
            switch event.specialKey {
            case .carriageReturn, .downArrow, .enter: performClick(nil)
            default: super.keyDown(with: event)
            }
        }

        @objc func selectChoice(_ item: NSMenuItem) { choose?(item.tag) }
    }

    func makeNSView(context: Context) -> Control {
        let control = Control(frame: .zero, pullsDown: true)
        control.isBordered = false
        (control.cell as? NSPopUpButtonCell)?.arrowPosition = .noArrow
        control.setContentHuggingPriority(.defaultLow, for: .horizontal)
        return control
    }

    func updateNSView(_ control: Control, context: Context) {
        control.choose = choose
        control.setAccessibilityLabel(name)
        control.setAccessibilityValue(selected.map { titles[$0] } ?? "")
        if control.itemTitles.dropFirst().elementsEqual(titles) {
            for item in control.itemArray.dropFirst() { item.state = item.tag == selected ? .on : .off }
            return
        }
        let menu = NSMenu()
        menu.addItem(withTitle: "", action: nil, keyEquivalent: "")
        for (index, title) in titles.enumerated() {
            let item = menu.addItem(withTitle: title, action: #selector(Control.selectChoice(_:)), keyEquivalent: "")
            item.tag = index
            item.target = control
            item.state = index == selected ? .on : .off
        }
        control.menu = menu
    }
}
