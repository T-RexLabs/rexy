import SwiftUI

/// A single revision protects both the Markdown body and its frontmatter.
struct PageDraft: Equatable {
    var title: String
    var text: String
    var page: PageProperties
    var tags: String

    init(_ item: LibraryItem, page: PageProperties) {
        title = item.name
        text = item.text
        self.page = page
        tags = page.tags.joined(separator: ", ")
    }

    var properties: PageProperties {
        var result = page
        if tags != page.tags.joined(separator: ", ") {
            result.tags = tags.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty }
        }
        return result
    }

    func changed(from item: LibraryItem) -> Bool {
        title.trimmingCharacters(in: .whitespacesAndNewlines) != item.name ||
            !text.utf8.elementsEqual(item.text.utf8) || properties != item.page
    }

    func copy() -> LibraryItem {
        let fields = properties
        var item = LibraryItem.note(String((title.isEmpty ? "Untitled" : title).prefix(95)) + " copy", text: text)
        item.page = PageProperties(tags: fields.tags, status: fields.status, description: fields.description)
        return item
    }
}

struct LibraryEditor: View {
    @EnvironmentObject private var model: DesktopModel
    @AppStorage("desktop.bodySize") private var size = FlightDeck.TypeScale.Conversation.defaultSize
    @State var item: LibraryItem
    @State var draft: PageDraft
    @Binding var expanded: Bool
    @State var reading: Bool
    let scope: LibraryScope?
    let shared: Bool
    let store: LibraryStore
    let saved: (LibraryItem) -> Void
    let follow: (LibraryItem) -> Void
    let done: () -> Void
    @StateObject private var controls = PageWritingControls()
    @State private var failure: String?
    @State private var discard = false
    @State private var selectionAvailable = false
    @State private var pending: Task<Void, Never>?
    @FocusState private var naming: Bool

    private var dirty: Bool { draft.changed(from: item) }
    private var markdown: Bool { item.kind != .code && item.kind != .diagram }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                if let scope, let page = item.page {
                    PagePath(tree: scope.tree, page: page, follow: visit)
                }
                HStack(spacing: 10) {
                    TextField("Title", text: $draft.title).focused($naming)
                        .textFieldStyle(.plain).font(FlightDeck.TypeScale.title)
                    Text(dirty ? "Unsaved" : "Saved")
                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                    if !reading && selectionAvailable {
                        Button("Ask about selection", action: askSelection)
                            .disabled(dirty || model.busy || model.activeChat == nil || model.disconnected || model.localDraft)
                            .help("Attach only the selected text to a new discussion")
                    }
                    if reading {
                        Button("Edit") { reading = false }
                    }
                    Button {
                        if reading && expanded {
                            if save() { done() }
                        } else {
                            expanded.toggle()
                        }
                    } label: {
                        Label("Properties", systemImage: expanded ? "chevron.down" : "chevron.right")
                            .foregroundStyle(expanded ? FlightDeck.accent : FlightDeck.text)
                    }
                    Button("Done") {
                        if save() { done() }
                    }.keyboardShortcut("s", modifiers: .command).foregroundStyle(FlightDeck.accent)
                }
                if let scope, let page = item.page {
                    PageRelations(tree: scope.tree, page: page, metadata: !expanded, follow: visit)
                }
            }
            .buttonStyle(ControlStyle(size: .compact))
            if expanded {
                PagePropertiesEditor(tree: scope?.tree, shared: shared, page: $draft.page, tags: $draft.tags)
            }
            if markdown && !reading {
                PageWritingBar(controls: controls, scope: scope, page: item.page?.id)
            }
            Hairline()
            if reading {
                PropertyPreview(text: draft.text, code: item.kind == .code, size: size, scope: scope, follow: visit)
                    .id(scope?.group.id)
            } else {
                PageText(text: $draft.text, size: size, markdown: markdown, focus: !(item.name == "Untitled" && item.text.isEmpty),
                         controls: controls, links: markdown && scope != nil)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .onReceive(NotificationCenter.default.publisher(for: NSTextView.didChangeSelectionNotification)) { event in
                        guard let view = controls.view, event.object as? PageTextView === view else { return }
                        selectionAvailable = view.selectedRange().length > 0
                    }
            }
            if let failure {
                HStack {
                    Text(failure).foregroundStyle(FlightDeck.warning)
                    Spacer()
                    Button("Discard…") { discard = true }
                    Button("Save a copy") { saveCopy() }.disabled(draft.text.utf8.count > FileSnapshot.textLimit)
                }
            }
        }
        .padding(20).frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(FlightDeck.field)
        .onAppear { naming = item.name == "Untitled" && item.text.isEmpty }
        .onChange(of: draft) { schedule() }
        .onDisappear {
            pending?.cancel()
            model.libraryEditing = false
        }
        .alert("Discard unsaved edits?", isPresented: $discard) {
            Button("Cancel", role: .cancel) {}
            Button("Discard", role: .destructive, action: done)
        }
    }

    private func askSelection() {
        guard let view = controls.view else { return }
        let text = (view.string as NSString).substring(with: view.selectedRange())
        do {
            let file = try FileSnapshot(item.name, kind: "Text", parts: [DocumentPart("Selection", text)])
            guard file.options.count == 1 else {
                model.error = "Select up to 3,500 bytes to include the whole passage."
                return
            }
            model.askAboutSnapshot(file)
        } catch { model.error = error.localizedDescription }
    }

    private func visit(_ target: LibraryItem) {
        if save() { follow(target) }
    }

    private func schedule() {
        pending?.cancel()
        model.libraryEditing = dirty
        guard dirty else { failure = nil; return }
        pending = Task {
            try? await Task.sleep(for: .milliseconds(350))
            if !Task.isCancelled { _ = save() }
        }
    }

    private func save() -> Bool {
        guard dirty else { return true }
        do {
            item = try store.update(item, title: draft.title, text: draft.text, properties: draft.properties)
            if let page = item.page { draft.page = page }
            failure = nil
            model.libraryEditing = false
            saved(item)
            return true
        } catch {
            failure = error.localizedDescription
            return false
        }
    }

    private func saveCopy() {
        pending?.cancel()
        do {
            saved(try store.save(draft.copy(), image: nil))
            done()
        } catch { failure = error.localizedDescription }
    }
}

/// Keep the rendered body stable while frontmatter fields change.
private struct PropertyPreview: View {
    let text: String
    let code: Bool
    let size: Double
    let scope: LibraryScope?
    let follow: (LibraryItem) -> Void
    @State private var document: ReplyDocument?
    @State private var unavailable = false

    var body: some View {
        let fonts = FlightDeck.TypeScale.Conversation(size: size)
        ScrollView {
            if unavailable {
                Text("This page is unavailable in this base.").foregroundStyle(FlightDeck.warning)
            }
            if text.isEmpty {
                Text("Choose Edit to write in this note.").foregroundStyle(FlightDeck.muted)
            } else if code {
                Text(verbatim: text).font(fonts.code).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else if let document {
                PageReadingBody(document: document, fonts: fonts) { id in
                    if let target = scope?.tree.pages[id] { follow(target) }
                    else { unavailable = true }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: size) {
            if !code {
                document = ReplyDocument(text: text, fonts: fonts, project: nil, pageLinks: scope != nil)
            }
        }
    }
}
