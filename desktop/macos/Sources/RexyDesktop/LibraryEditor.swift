import SwiftUI

/// A single revision protects both the Markdown body and its frontmatter.
struct PageDraft: Codable, Equatable, Sendable {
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
    var focusLink: String?
    let createLink: (String) -> LibraryItem?
    let saved: (LibraryItem) -> Void
    let follow: (LibraryItem) -> Void
    let done: () -> Void
    @StateObject private var controls = PageWritingControls()
    @State private var failure: String?
    @State private var discard = false
    @State private var comparison: PageMerge?
    @State private var recovering = false
    @State private var unreadableDraft = false
    @State private var editorID = UUID()
    @State private var selectionAvailable = false
    @State private var previewOffset: Int?
    @State private var pending: Task<Void, Never>?
    @FocusState private var naming: Bool

    private var dirty: Bool { draft.changed(from: item) }
    private var markdown: Bool { item.kind != .code && item.kind != .diagram }

    var body: some View {
        Group {
            if let comparison {
                PageComparison(merge: comparison, tree: scope?.tree, shared: shared,
                               cancel: { self.comparison = nil }, apply: apply)
            } else {
                editor
            }
        }
        .onAppear { restoreDraft() }
        .onDisappear {
            pending?.cancel()
            model.libraryEditing = false
        }
    }

    private var editor: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                if let scope, let page = item.page {
                    PagePath(tree: scope.tree, page: page, follow: visit)
                }
                HStack(spacing: 10) {
                    TextField("Title", text: $draft.title).focused($naming)
                        .textFieldStyle(.plain).font(FlightDeck.TypeScale.title)
                        .accessibilityLabel("Page title")
                    Spacer(minLength: 0)
                    Button(dirty || recovering ? "Save" : "Saved") { _ = save() }
                        .keyboardShortcut("s", modifiers: .command)
                        .disabled(!dirty && !recovering)
                        .help("Save and continue editing")
                        .fixedSize()
                    Button {
                        previewOffset = controls.view?.selectedRange().location
                        reading.toggle()
                        if reading {
                            if let view = controls.view, view.window?.firstResponder === view {
                                view.window?.makeFirstResponder(nil)
                            }
                        } else if let view = controls.view {
                            view.window?.makeFirstResponder(view)
                        }
                    } label: {
                        Label(reading ? "Edit" : "Preview", systemImage: reading ? "pencil" : "eye")
                            .frame(minWidth: 76)
                    }
                    .fixedSize()
                    Button { expanded.toggle() } label: {
                        Label("Properties", systemImage: expanded ? "chevron.down" : "chevron.right")
                            .foregroundStyle(expanded ? FlightDeck.accent : FlightDeck.text)
                    }
                    .fixedSize()
                    Button("Done") {
                        if save() { done() }
                    }.foregroundStyle(FlightDeck.accent).fixedSize()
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
                HStack(spacing: FlightDeck.Spacing.small) {
                    PageWritingBar(controls: controls, scope: scope, page: item.page?.id,
                                   create: createLink, selected: selectionAvailable)
                    if selectionAvailable, model.activeChat != nil, !model.disconnected, !model.localDraft {
                        Spacer(minLength: 0)
                        Button("Ask Rexy", action: askSelection)
                            .buttonStyle(ControlStyle(size: .compact))
                            .disabled(dirty || model.busy)
                            .help("Attach only the selected text to a new discussion")
                    }
                }
            }
            Hairline()
            // Keep the text view and its undo manager, selection and scroll
            // position alive while inspecting the rendered Markdown.
            ZStack {
                PageText(text: $draft.text, size: size, markdown: markdown, focus: !reading && !(item.name == "Untitled" && item.text.isEmpty),
                         controls: controls, links: markdown && scope != nil, focusLink: focusLink)
                    .id(editorID)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .onReceive(NotificationCenter.default.publisher(for: NSTextView.didChangeSelectionNotification)) { event in
                        guard let view = controls.view, event.object as? PageTextView === view else { return }
                        selectionAvailable = view.selectedRange().length > 0
                    }
                    .opacity(reading ? 0 : 1)
                    .allowsHitTesting(!reading)
                    .accessibilityHidden(reading)
                    .disabled(reading)
                if draft.text.isEmpty && !reading {
                    Text(markdown ? "Start writing or type / to insert a block" : "Start writing")
                        .font(.system(size: size)).foregroundStyle(FlightDeck.muted)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                        .allowsHitTesting(false)
                }
                if reading, let scope, markdown, !draft.text.isEmpty {
                    PageContent(source: draft.text, fonts: .init(size: size), tree: scope.tree,
                                position: previewOffset, open: { id in
                        if let target = scope.tree.pages[id] { visit(target) }
                    }, toggle: { edit in
                        guard let view = controls.view, view.string == draft.text else { return }
                        let selection = view.selectedRange()
                        view.insertText(edit.text, replacementRange: edit.range)
                        view.setSelectedRange(selection)
                    })
                } else if reading {
                    PropertyPreview(text: draft.text, code: item.kind == .code, size: size, scope: scope, follow: visit)
                        .id(scope?.group.id)
                }
            }
            if let failure {
                VStack(alignment: .leading, spacing: 8) {
                    Text(verbatim: failure).foregroundStyle(FlightDeck.warning).textSelection(.enabled)
                    HStack {
                        if !unreadableDraft {
                            Button("Compare latest", action: compare)
                            Button("Keep draft") {
                                if keepDraft() { finish() }
                            }
                        }
                        if !unreadableDraft || dirty {
                            Button("Save a copy") { saveCopy() }.disabled(draft.text.utf8.count > FileSnapshot.textLimit)
                            Spacer()
                            Button("Discard…") { discard = true }
                        }
                    }
                }
            }
        }
        .padding(20).frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(FlightDeck.field)
        .onAppear {
            if item.name == "Untitled" && item.text.isEmpty { naming = true }
        }
        .onChange(of: draft) { schedule() }
        .alert("Discard unsaved edits?", isPresented: $discard) {
            Button("Cancel", role: .cancel) {}
            Button("Discard", role: .destructive) {
                if clearDraft() { finish() }
            }
        }
    }

    private func restoreDraft() {
        do {
            guard let record = try store.recovery(item) else { return }
            item = record.original
            draft = record.draft
            editorID = UUID()
            reading = false
            recovering = true
            model.libraryEditing = true
            failure = "Recovered an unsaved draft. Compare it with the current file."
        } catch {
            unreadableDraft = true
            failure = "Cannot read the local draft. Check Source health before editing."
        }
    }

    private func keepDraft() -> Bool {
        pending?.cancel()
        do {
            try store.checkpoint(item, draft: draft)
            recovering = true
            return true
        } catch {
            failure = "Could not keep this draft. " + error.localizedDescription
            return false
        }
    }

    private func clearDraft() -> Bool {
        pending?.cancel()
        guard recovering else { return true }
        do {
            try store.clearRecovery(item)
            recovering = false
            return true
        } catch {
            failure = error.localizedDescription
            return false
        }
    }

    private func finish() {
        pending?.cancel()
        model.libraryRevision = UUID()
        done()
    }

    private func compare() {
        pending?.cancel()
        guard let latest = store.entry(item.digest) else {
            failure = "The file is missing or unreadable. Keep your draft and check Source health."
            return
        }
        do {
            comparison = try PageMerge(original: item, draft: draft, latest: latest)
        } catch { failure = error.localizedDescription }
    }

    private func apply(_ review: PageMerge) throws {
        let result = review.result
        do {
            let updated = try store.update(review.latest, title: result.title, text: result.text, properties: result.properties)
            saved(updated)
            guard clearDraft() else { comparison = nil; return }
            finish()
        } catch {
            guard store.entry(item.digest)?.page?.revision != review.latest.page?.revision else {
                throw error
            }
            // Preserve the reviewed result as the new draft if the file changed during review.
            item = review.latest
            draft = result
            comparison = nil
            failure = "The file changed again. Compare your result with the latest version."
            _ = keepDraft()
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
        model.libraryEditing = dirty || recovering
        guard dirty || recovering else {
            failure = unreadableDraft ? "Cannot read the local draft. Check Source health before editing." : nil
            return
        }
        pending = Task {
            try? await Task.sleep(for: .milliseconds(350))
            guard !Task.isCancelled else { return }
            if recovering { _ = keepDraft() }
            else { _ = save() }
        }
    }

    private func save() -> Bool {
        if unreadableDraft && dirty {
            failure = "Cannot replace an unreadable draft. Save your changes as a copy."
            return false
        }
        if recovering, store.entry(item.digest)?.page?.revision != item.page?.revision {
            compare()
            return false
        }
        guard dirty else { return clearDraft() }
        let span = DesktopTelemetry.begin(.pageSave)
        defer { span?.end([.cancelled: failure == nil ? 0 : 1]) }
        do {
            item = try store.update(item, title: draft.title, text: draft.text, properties: draft.properties)
            if let page = item.page { draft.page = page }
            guard clearDraft() else { return false }
            failure = nil
            model.libraryEditing = false
            saved(item)
            return true
        } catch {
            failure = error.localizedDescription
            _ = keepDraft()
            return false
        }
    }

    private func saveCopy() {
        pending?.cancel()
        do {
            let copy = try store.save(draft.copy(), image: nil)
            saved(copy)
            if clearDraft() { finish() }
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
        .measureScrolling(.libraryScroll)
        .task(id: size) {
            if !code {
                document = ReplyDocument(text: text, fonts: fonts, project: nil, pageLinks: scope != nil)
            }
        }
    }
}
