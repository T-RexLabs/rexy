import RexyClient
import SwiftUI

struct ConversationSearch: View {
    @EnvironmentObject private var model: DesktopModel
    @Bindable var location: SearchLocation
    let links: ArtefactSearch.Links
    let headerHeight: CGFloat
    let inset: CGFloat
    let open: (ConversationResult) -> Void
    @State private var showResults = false
    // Keep an already rendered recent list for the return trip. Never run a
    // message scan or start preview reads behind the artefact list.
    @State private var parked: ConversationSearchScope?
    @State private var matches: ArtefactSearch.Matches?
    @State private var previews = SearchPreviews()
    @State private var scanned: ConversationSearchScope?
    @State private var messages: [SidebarChat: ConversationMatch] = [:]
    @State private var searching = false
    @State private var incomplete = false

    private var scope: ConversationSearchScope {
        ConversationSearchScope(model, query: location.query, filters: location.filters)
    }

    private func rows(_ scope: ConversationSearchScope) -> [ConversationResult] {
        location.order.arrange(scope.results(messages: scanned == scope ? messages : [:]))
    }

    var body: some View {
        let visibleScope = showResults && !location.artefacts ? scope : nil
        VStack(spacing: 0) {
            header(visibleScope)
            Hairline()
            SearchInput(location: location, showResults: $showResults) { key in
                if location.artefacts { matches?.navigate(key, location: location, model: model) }
                else { navigate(key) }
            }
            .frame(maxWidth: 840)
            .padding(.horizontal, FlightDeck.Spacing.section)
            .padding(.top, FlightDeck.Spacing.section)
            if showResults || location.artefacts {
                filterBar
                    .frame(maxWidth: 840)
                    .padding(.horizontal, FlightDeck.Spacing.section)
                    .padding(.top, FlightDeck.Spacing.row)
                ZStack {
                    if let displayed = visibleScope ?? parked {
                        conversations(displayed)
                            .opacity(location.artefacts ? 0 : 1)
                            .allowsHitTesting(!location.artefacts)
                            .accessibilityHidden(location.artefacts)
                            .disabled(location.artefacts)
                    }
                    if location.artefacts {
                        ArtefactSearch(location: location, matches: $matches, links: links)
                            .id(model.connectionKey)
                    }
                }
            } else {
                Spacer(minLength: 0)
            }
        }
        .background(FlightDeck.background)
        .foregroundStyle(FlightDeck.text)
        .buttonStyle(.plain)
        .onChange(of: location.artefacts) {
            if !location.artefacts, parked != nil { parked = nil }
        }
        .onChange(of: model.connectionKey) {
            parked = nil
            links.clear()
        }
        .onChange(of: location.query) {
            location.selection = nil
            location.selectedItem = nil
            if location.query.hasPrefix("rexy-item#") {
                location.artefacts = true
                location.artefactFilters = ArtefactFilters()
            }
            if location.query.hasPrefix(">") {
                let text = String(location.query.dropFirst()).trimmingCharacters(in: .whitespaces)
                location.query = ""
                model.presentSearch(.commandQuery(text))
            }
        }
        .onChange(of: location.filters) { location.selection = nil }
        .onChange(of: location.order) { location.selection = nil }
    }

    private func conversations(_ scope: ConversationSearchScope) -> some View {
        let results = rows(scope)
        let loading = scope.searchesMessages && (scanned != scope || searching)
        let unavailable = scanned == scope && incomplete
        return VStack(spacing: 0) {
            VStack(spacing: FlightDeck.Spacing.row) {
                HStack(spacing: FlightDeck.Spacing.small) {
                    Text(results.count == 1 ? "1 conversation" : "\(results.count) conversations")
                    if loading {
                        ProgressView().controlSize(.small)
                        Text("Searching messages…")
                    } else if unavailable {
                        Text("Some conversations unavailable").foregroundStyle(FlightDeck.warning)
                    }
                    Spacer()
                    filterMenu("Sort by", icon: "arrow.up.arrow.down", value: $location.order,
                               options: SearchLocation.Order.allCases) { $0.rawValue }.fixedSize()
                }
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                .padding(.top, FlightDeck.Spacing.small)
                Hairline()
            }
            .padding(.top, FlightDeck.Spacing.row)
            .frame(maxWidth: 840)
            .padding(.horizontal, FlightDeck.Spacing.section)
            if results.isEmpty {
                emptyState(loading: loading, unavailable: unavailable)
            } else {
                resultList(results, term: scope.term, loading: loading)
            }
        }
        .task(id: location.artefacts ? nil : scope) {
            if !location.artefacts { await search(scope) }
        }
    }

    private func scopeButton(_ title: String, artefacts: Bool, visibleScope: ConversationSearchScope? = nil) -> some View {
        let active = location.artefacts == artefacts
        return Button {
            guard !active else { return }
            showResults = true
            DesktopTelemetry.interaction(artefacts ? .switchArtefacts : .switchConversations)
            if artefacts { location.prepareSavedRead(model) }
            parked = location.query.isEmpty ? visibleScope : nil
            location.artefacts = artefacts
        } label: {
            Text(verbatim: title).font(FlightDeck.TypeScale.secondary)
                .foregroundStyle(active ? FlightDeck.text : FlightDeck.muted)
                .padding(.horizontal, FlightDeck.Spacing.row)
                .frame(height: 26)
                .background(active ? FlightDeck.active : Color.clear,
                            in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
        }
        .buttonStyle(ControlStyle(size: .compact))
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    private func header(_ visibleScope: ConversationSearchScope?) -> some View {
        HStack(spacing: FlightDeck.Spacing.row) {
            if !model.showsSidebar {
                PanelButton(icon: "sidebar.left", title: "Show sidebar", action: model.toggleSidebar)
            }
            Text("Search").font(FlightDeck.TypeScale.title)
            HStack(spacing: FlightDeck.Spacing.tight) {
                scopeButton("Conversations", artefacts: false)
                scopeButton("Artefacts", artefacts: true, visibleScope: visibleScope)
            }
            .padding(FlightDeck.Spacing.tight)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            Spacer()
            let palette = DesktopCommand.palette.info(model)
            Button { model.runCommand(.palette) } label: {
                Label("Commands", systemImage: palette.symbol)
                    .padding(.horizontal, FlightDeck.Spacing.small)
                    .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            }
            .keyboardShortcut(palette.shortcut)
            .help(Text(verbatim: [palette.title, palette.keys].compactMap { $0 }.joined(separator: " ")))
            Button(action: model.leaveSearch) { Image(systemName: "xmark") }
                .iconControl(model.showingLibrary ? "Return to Library" : "Close search")
                .keyboardShortcut(.cancelAction)
        }
        .buttonStyle(ControlStyle())
        .padding(.leading, inset + 18).padding(.trailing, FlightDeck.Control.panelInset)
        .frame(height: headerHeight).background(TitleDragArea())
    }

    private func resultList(_ results: [ConversationResult], term: String, loading: Bool) -> some View {
        let duplicates = ConversationResult.duplicateTitles(in: results)
        let selected = results.first { $0.id == location.selection } ?? results.first
        return ScrollViewReader { reader in
            ScrollView {
                LazyVStack(spacing: FlightDeck.Spacing.tight) {
                    ForEach(results) { result in
                        SearchResultRow(result: result, project: projectName(result.id.url), term: term,
                                        duplicate: duplicates.contains(result.id), selected: result.id == selected?.id,
                                        previews: previews, loading: loading,
                                        first: result.id == results.first?.id) {
                            choose(result)
                        }
                        .disabled(model.busy)
                    }
                }
                .frame(maxWidth: 840)
                .padding(.horizontal, FlightDeck.Spacing.section)
                .padding(.vertical, FlightDeck.Spacing.small)
                .frame(maxWidth: .infinity)
            }
            .measureScrolling(.searchScroll)
            .onChange(of: selected?.id, initial: location.selection != nil) {
                if let selected { reader.scrollTo(selected.id) }
            }
        }
    }

    private func choose(_ result: ConversationResult) {
        location.selection = result.id
        open(result)
    }

    private func navigate(_ key: KeyEquivalent) {
        let rows = rows(scope)
        guard !rows.isEmpty else { return }
        let index = rows.firstIndex { $0.id == location.selection } ?? 0
        if key == .return {
            if !model.busy { choose(rows[index]) }
        } else {
            let next = index + (key == .downArrow ? 1 : -1)
            if rows.indices.contains(next) { location.selection = rows[next].id }
        }
    }

    private var filterBar: some View {
        SearchFilterLayout {
            HStack(spacing: FlightDeck.Spacing.small) { criteria }
            HStack(spacing: FlightDeck.Spacing.small) {
                if location.artefacts { artefactCriteria } else { states }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
    }

    @ViewBuilder private var criteria: some View {
        let filters = $location.artefactFilters
        filterMenu("Project", icon: "folder", value: location.artefacts ? filters.project : $location.filters.project,
                   options: [nil] + model.sortedProjects.map(Optional.some)) {
            $0.map(projectName) ?? "All projects"
        }.frame(maxWidth: 196, alignment: .leading)
        filterMenu("Last activity", icon: "calendar", value: location.artefacts ? filters.activity : $location.filters.activity,
                   options: ConversationFilters.Activity.allCases) { $0.rawValue }.fixedSize()
        if !location.artefacts {
            filterMenu("Search in", icon: "text.alignleft", value: $location.filters.field,
                       options: ConversationFilters.Field.allCases) { $0.rawValue }.fixedSize()
        }
    }

    @ViewBuilder private var artefactCriteria: some View {
        filterMenu("Type", icon: "doc", value: $location.artefactFilters.kind,
                   options: [nil] + LibraryItem.Kind.allCases.map(Optional.some)) { $0?.rawValue ?? "All types" }
        filterMenu("Origin", icon: "link", value: $location.artefactFilters.origin,
                   options: ArtefactFilters.Origin.allCases) { $0.rawValue }
        if location.artefactFilters != ArtefactFilters() {
            Button("Reset") { location.artefactFilters = ArtefactFilters() }
                .foregroundStyle(FlightDeck.accent)
                .keyboardAction { location.artefactFilters = ArtefactFilters() }
                .accessibilityLabel("Reset filters")
        }
    }

    @ViewBuilder private var states: some View {
        toggle("Pinned", icon: "pin", value: $location.filters.pinned)
        toggle("Unread", icon: "envelope", value: $location.filters.unread)
        if location.filters.archive || model.sortedProjects.contains(where: { model.projects[$0.path]?.archived.isEmpty == false }) {
            toggle("Archived", icon: "archivebox", value: $location.filters.archive)
        }
        if location.filters != ConversationFilters() {
            Button("Reset") { location.filters = ConversationFilters() }
                .foregroundStyle(FlightDeck.accent)
                .keyboardAction { location.filters = ConversationFilters() }
                .accessibilityLabel("Reset filters")
        }
    }

    private func toggle(_ name: String, icon: String, value: Binding<Bool>) -> some View {
        Button { value.wrappedValue.toggle() } label: {
            filterLabel(name, icon: icon, active: value.wrappedValue, menu: false)
        }
        .keyboardAction { value.wrappedValue.toggle() }
        .accessibilityAddTraits(value.wrappedValue ? .isSelected : [])
    }

}

extension View {
    func filterMenu<Value: Equatable>(_ name: String, icon: String, value: Binding<Value>,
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

    fileprivate func filterLabel(_ title: String, icon: String, active: Bool, menu: Bool = true) -> some View {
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

}

extension ConversationSearch {
    private func projectName(_ url: URL) -> String {
        model.isChats(url) ? "No project" : model.projectLabel(url)
    }

    private func emptyState(loading: Bool, unavailable: Bool) -> some View {
        VStack(spacing: FlightDeck.Spacing.small) {
            if loading {
                Color.clear
            } else if location.filters.field == .messages && location.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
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
        guard scope.searchesMessages || scanned != nil else { return }
        messages = [:]
        scanned = scope.searchesMessages ? scope : nil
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

// Focus changes update the field border without rebuilding the result set.
struct SearchInput: View {
    @Bindable var location: SearchLocation
    @Binding var showResults: Bool
    let navigate: (KeyEquivalent) -> Void
    @FocusState private var focused: Bool

    var body: some View {
        SearchField(prompt: location.artefacts ? "Search artefacts by name, content or reference" : "Search conversations, messages and drafts",
                    icon: "magnifyingglass",
                    query: $location.query, focused: $focused, navigate: navigate, showsClose: false)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.row)
                .strokeBorder(focused ? FlightDeck.accent.opacity(0.65) : FlightDeck.rule))
            .onChange(of: focused) { if focused { location.fieldFocused() } }
            // Let AppKit hand over the field editor before building the list.
            // A background window may never grant keyboard focus.
            .task(id: focused) {
                guard !showResults else { return }
                if location.artefacts { showResults = true; return }
                if focused { await Task.yield() }
                else { try? await Task.sleep(for: .milliseconds(100)) }
                if !Task.isCancelled { showResults = true }
            }
            .onChange(of: location.artefacts) { focused = true }
            .onChange(of: location.filters) { focused = true }
            .onChange(of: location.order) { focused = true }
            .onChange(of: location.focusRequest) {
                if focused, let editor = NSApp.keyWindow?.firstResponder as? NSTextView, !editor.hasMarkedText() {
                    editor.selectAll(nil)
                }
                focused = true
            }
    }
}

// Measure each group once, keeping the same native menus when wrapping.
struct SearchFilterLayout: Layout {
    private let gap = FlightDeck.Spacing.small

    func makeCache(subviews: Subviews) -> [CGSize] {
        subviews.map { $0.sizeThatFits(.unspecified) }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGSize]) -> CGSize {
        let width = cache[0].width + gap + cache[1].width
        let available = proposal.width ?? width
        let height = width > available ? cache[0].height + gap + cache[1].height : max(cache[0].height, cache[1].height)
        return CGSize(width: available, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGSize]) {
        let wrap = cache[0].width + gap + cache[1].width > bounds.width
        subviews[0].place(at: bounds.origin, proposal: ProposedViewSize(cache[0]))
        let next = wrap ? CGPoint(x: bounds.minX, y: bounds.minY + cache[0].height + gap)
                        : CGPoint(x: bounds.minX + cache[0].width + gap, y: bounds.minY)
        subviews[1].place(at: next, proposal: ProposedViewSize(cache[1]))
    }
}

private struct SearchResultRow: View {
    @EnvironmentObject private var model: DesktopModel
    let result: ConversationResult
    let project: String
    let term: String
    let duplicate: Bool
    let selected: Bool
    let previews: SearchPreviews
    let loading: Bool
    let first: Bool
    let open: () -> Void
    @State private var hovered = false
    @State private var preview: String?

    // Keep the disambiguating suffix visible when the project name truncates.
    private var detail: String? {
        var parts = [String]()
        if let match = result.match {
            parts.append(match.sequence != nil ? "Message" : result.attachmentID != nil ? "Attachment" : "Draft match")
        }
        if duplicate {
            let time = result.activity.map { $0.formatted(.dateTime.hour().minute().second()) + " " } ?? ""
            parts.append(time + "#" + result.id.reference.suffix(6))
        }
        return parts.isEmpty ? nil : "· " + parts.joined(separator: " · ")
    }

    private var snippet: String? {
        if let match = result.match { return match.excerpt }
        return result.draftPreview ?? preview
    }

    var body: some View {
        Button(action: open) {
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.compact) {
                HStack(spacing: FlightDeck.Spacing.small) {
                    if result.unread {
                        Circle().fill(FlightDeck.accent).frame(width: 7, height: 7).accessibilityLabel("Unread")
                    }
                    highlighted(result.title, term: term)
                        .font(FlightDeck.TypeScale.heading).foregroundStyle(FlightDeck.text).lineLimit(1).truncationMode(.middle)
                    if result.pinned { Image(systemName: "pin.fill").accessibilityLabel("Pinned") }
                    if result.hasDraft { Text("Draft").foregroundStyle(FlightDeck.accent) }
                    Spacer(minLength: 0)
                    if let date = result.activity {
                        Text(date, format: .dateTime.month(.abbreviated).day().year()).fixedSize()
                    }
                }
                if let snippet, snippet != result.title {
                    highlighted(snippet, term: term)
                        .lineLimit(2).font(FlightDeck.TypeScale.interface)
                        .multilineTextAlignment(.leading).foregroundStyle(FlightDeck.muted)
                }
                HStack(spacing: FlightDeck.Spacing.compact) {
                    Image(systemName: model.isChats(result.id.url) ? "bubble.left" : "folder")
                        .accessibilityHidden(true)
                    Text(verbatim: project).lineLimit(1).truncationMode(.middle)
                    if let detail { Text(verbatim: detail).fixedSize() }
                }
            }
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
            .padding(FlightDeck.Spacing.row)
            .frame(maxWidth: .infinity, minHeight: 88, alignment: .leading)
            .background(selected ? FlightDeck.active : hovered ? FlightDeck.panel : .clear,
                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .contentShape(Rectangle())
        }
        .onHover { hovered = $0 }
        .accessibilityAddTraits(selected ? .isSelected : [])
        .task(id: loading || snippet != nil || model.conversationSearch.artefacts) {
            guard !loading, snippet == nil, !model.conversationSearch.artefacts else { return }
            let text = try? await previews.load(result, model: model, first: first)
            if !Task.isCancelled, let text {
                preview = text
                model.conversationSearch.previewLoaded()
            }
        }
    }

}

extension View {
    func highlighted(_ text: String, term: String) -> Text {
        guard !term.isEmpty else { return Text(verbatim: text) }
        var value = AttributedString(text)
        if let range = value.range(of: term, options: [.caseInsensitive, .diacriticInsensitive]) {
            value[range].foregroundColor = FlightDeck.accent
        }
        return Text(value)
    }
}

extension View {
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
        var titles: [String] = []
        var selected: Int?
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
        control.isEnabled = context.environment.isEnabled
        control.choose = choose
        control.setAccessibilityLabel(name)
        control.setAccessibilityValue(selected.map { titles[$0] } ?? "")
        let sameMenu = control.titles == titles
        if sameMenu && control.selected == selected { return }
        control.selected = selected
        if sameMenu {
            for item in control.itemArray.dropFirst() { item.state = item.tag == selected ? .on : .off }
            return
        }
        control.titles = titles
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
