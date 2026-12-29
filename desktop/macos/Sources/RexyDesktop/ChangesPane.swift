import RexyClient
import SwiftUI

extension Annotation {
    // The title already identifies the proposal and line. Keep the digest
    // in the actual request and show only the code in the comment editor.
    var displayContext: String {
        guard reviewLine != nil, let end = context.firstIndex(of: "\n") else { return context }
        return String(context[context.index(after: end)...])
    }
}

struct ChangesPane: View {
    @EnvironmentObject private var model: DesktopModel
    @Bindable var tabs: WorkspaceTabs

    var body: some View {
        @Bindable var review = model.review
        VStack(spacing: 0) {
            HStack {
                if let patch = tabs.patch {
                    Text(patch.lastPathComponent).font(FlightDeck.TypeScale.label).lineLimit(1)
                } else {
                    Picker("Changes", selection: $review.section) {
                        Text("Summary").tag(ReviewModel.Section.summary)
                        Text("Notes · \(model.annotations.count)").tag(ReviewModel.Section.notes)
                        Text("Edits · \(review.items.count)").tag(ReviewModel.Section.edits)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .frame(maxWidth: 340)
                }
                Spacer()
                if tabs.patch != nil {
                    Button("Back") { tabs.patch = nil }
                } else {
                    Button("Open Diff…") {
                        let panel = NSOpenPanel()
                        panel.directoryURL = model.root
                        panel.message = "Choose a unified diff or patch to review locally."
                        if panel.runModal() == .OK { tabs.patch = panel.url?.resolvingSymlinksInPath().standardizedFileURL }
                    }
                }
            }
            .padding(.horizontal, 16)
            .frame(height: 48)
            Divider()
            if let patch = tabs.patch {
                TextPreview(file: patch, diff: true)
            } else if review.section == .summary {
                ConversationChanges(review: review).id(model.sessionID)
            } else if review.section == .edits {
                DiffReview(review: review)
            } else {
                DraftReview(tabs: tabs)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct DraftReview: View {
    @EnvironmentObject private var model: DesktopModel
    let tabs: WorkspaceTabs
    var inline = false

    var body: some View {
        VStack(spacing: 0) {
            if inline {
                HStack {
                    Text("Review draft").font(FlightDeck.TypeScale.label)
                    Spacer()
                    Button("Done") { model.review.showingDraft = false }
                        .keyboardShortcut(.cancelAction)
                }.padding(16)
                Hairline()
            }
            if model.annotations.isEmpty {
                ContentUnavailableView("No notes yet", systemImage: "bubble.left",
                    description: Text("Attach a file, select lines of code or comment on a page or app window. You can ask a question before proposing changes."))
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        ForEach(Array(model.annotations.enumerated()), id: \.element.id) { index, pin in
                            row(pin, number: index + 1)
                        }
                        if !model.draft.isEmpty {
                            Text(verbatim: model.draft).textSelection(.enabled)
                        }
                        let images = model.annotations.filter { $0.image != nil }.count
                        if model.annotations.contains(where: { $0.selection?.unit == .css }) {
                            Text(images == 0 ? "Targets and changes included · No image"
                                 : "Targets and changes included · \(images) image\(images == 1 ? "" : "s")")
                                .foregroundStyle(FlightDeck.muted)
                        }
                        if model.canAttachPreview {
                            Button { model.reviewPageImage() } label: {
                                Label("Review page screenshot…", systemImage: "camera")
                            }
                            .help("Preview the visible page before adding it")
                        }
                        DisclosureGroup("Preview message") {
                            Text(verbatim: model.message).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 6)
                        }
                        .foregroundStyle(FlightDeck.muted)
                    }
                    .padding(16)
                }
                if model.hasProject || (!inline && model.layout == .workspace) {
                    Hairline()
                    HStack {
                        if !inline && model.layout == .workspace {
                            Button("Continue in chat") { model.revealConversation() }
                        }
                        if model.hasProject { proposalControls }
                    }
                    .padding(12)
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(FlightDeck.background)
    }

    @ViewBuilder
    private var proposalControls: some View {
        if model.localDraft {
            Button("Connect provider…") { model.setupProvider(for: model.root) }
        } else if model.review.access == .editFiles {
            Button("Continue in chat") {
                model.revealConversation()
                model.composerRequest = UUID()
            }
        } else if let issue = model.proposalIssue {
            Text(issue).foregroundStyle(FlightDeck.muted)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            Label("Approval required", systemImage: "shield").foregroundStyle(FlightDeck.muted)
            Spacer()
            Button(model.proposalAction) { model.requestProposal() }
                .buttonStyle(.borderedProminent)
                .disabled(model.busy || model.sessionID == nil)
        }
    }

    private func hasSource(_ pin: Annotation) -> Bool {
        guard let id = pin.surfaceID else { return true }
        guard let tab = tabs.items.first(where: { $0.id == pin.tabID }) else { return false }
        switch tab.content {
        case .browser(let browser): return browser.surfaceID == id
        case .app: return tabs.appWindow.surfaceID == id
        default: return false
        }
    }

    private func row(_ pin: Annotation, number: Int) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("\(number) · \(pin.targetTitle)").font(FlightDeck.TypeScale.label).foregroundStyle(FlightDeck.accent)
                Spacer()
                if hasSource(pin), pin.surfaceID != nil || pin.file != nil || pin.reviewLine != nil {
                    Button {
                        model.review.showingDraft = false
                        model.reveal(pin)
                    } label: { Image(systemName: "scope") }
                        .accessibilityLabel("Locate attachment \(number)").help("Show in workspace")
                }
                Button { model.editNote(pin) } label: { Image(systemName: "pencil") }
                    .accessibilityLabel("Edit attachment \(number)").help("Edit note")
                Button { model.remove(pin) } label: { Image(systemName: "trash") }
                    .help("Remove from draft")
            }
            if !hasSource(pin) {
                Label("Saved snapshot · original view changed or closed", systemImage: "clock")
                    .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
            }
            if let replacement = pin.selection?.replacementText {
                Label { Text(verbatim: replacement).textSelection(.enabled) } icon: {
                    Image(systemName: "character.cursor.ibeam")
                }
                .foregroundStyle(FlightDeck.working)
            }
            if !pin.note.isEmpty { Text(verbatim: pin.note).textSelection(.enabled) }
            if let value = pin.selection, value.unit == .css {
                let x = Int(value.sourceOffset.width)
                let y = Int(value.sourceOffset.height)
                if x != 0 || y != 0 {
                    let horizontal = x == 0 ? "" : "\(abs(x)) px \(x < 0 ? "left" : "right")"
                    let vertical = y == 0 ? "" : "\(abs(y)) px \(y < 0 ? "up" : "down")"
                    Label([horizontal, vertical].filter { !$0.isEmpty }.joined(separator: ", "),
                          systemImage: "arrow.up.and.down.and.arrow.left.and.right")
                }
                if let size = value.proposedSize {
                    Label("Resize to \(Int(size.width.rounded())) × \(Int(size.height.rounded())) px",
                          systemImage: "arrow.up.left.and.arrow.down.right")
                }
                if pin.localLabel != nil {
                    Toggle("Include original label", isOn: Binding(get: { pin.includeLabel }, set: { include in
                        if let i = model.annotations.firstIndex(where: { $0.id == pin.id }) {
                            model.annotations[i].includeLabel = include
                        }
                    })).foregroundStyle(FlightDeck.muted)
                }
            } else {
                Text(verbatim: pin.displayContext).foregroundStyle(FlightDeck.muted).textSelection(.enabled)
            }
        }
        .onHover { model.review.highlightedNote = $0 ? pin.id : nil }
        .onDisappear { if model.review.highlightedNote == pin.id { model.review.highlightedNote = nil } }
        .disabled(model.sending)
        .padding(16)
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }
}

struct AnnotationEditor: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State private var annotation: Annotation
    @State private var editingText: Bool
    @State private var replacement: String
    @State private var details = false
    private enum Field { case text, comment }
    @FocusState private var focus: Field?

    init(annotation: Annotation, editingText: Bool) {
        _annotation = State(initialValue: annotation)
        let selection = annotation.selection
        _editingText = State(initialValue: editingText || selection?.replacementText != nil)
        _replacement = State(initialValue: selection?.replacementText ?? selection?.editableText ?? "")
    }

    private var draft: Annotation {
        var result = annotation
        if let selection = annotation.selection, selection.editableText != nil {
            result.updatePlacement(selection.replacingText(with: editingText ? replacement : nil))
        }
        return result
    }

    private var canPreview: Bool {
        guard let tab = model.tabs.items.first(where: { $0.id == annotation.tabID }),
              case .browser(let browser) = tab.content else { return false }
        return browser.picking && browser.surfaceID == annotation.surfaceID
    }

    var body: some View {
        let saved = model.annotations.contains { $0.id == annotation.id }
        let target = annotation.targetTitle
        let proposed = draft
        let textChange = proposed.selection?.replacementText != nil
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: editingText ? "character.cursor.ibeam" : "bubble.left")
                    .foregroundStyle(FlightDeck.accent)
                Text(verbatim: target).font(FlightDeck.TypeScale.heading)
                    .lineLimit(2).fixedSize(horizontal: false, vertical: true).help(target)
                Spacer(minLength: 0)
                if annotation.selection?.editableText != nil {
                    Button(editingText ? "Use original" : "Edit text") {
                        editingText.toggle()
                        focus = editingText ? .text : .comment
                    }
                    .buttonStyle(.plain).foregroundStyle(FlightDeck.accent)
                    .font(FlightDeck.TypeScale.secondary).fixedSize()
                }
            }
            if let encoded = annotation.image, let comma = encoded.firstIndex(of: ","),
               let bytes = Data(base64Encoded: String(encoded[encoded.index(after: comma)...])),
               let image = NSImage(data: bytes) {
                Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 140)
                    .accessibilityLabel(annotation.label)
                Text("The provider will see everything in this image when you send it. Check for private details before attaching.")
                    .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            } else if annotation.selection == nil {
                context
            }
            if editingText {
                ConversationField(prompt: "Replacement text", text: $replacement)
                    .lineLimit(1...4).focused($focus, equals: .text)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(10)
                    .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                Text(canPreview ? "The page can read your replacement when you preview it. Project files stay unchanged."
                                : "This selection is from an earlier view. The replacement will be attached without a preview.")
                    .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            }
            ConversationField(prompt: editingText || annotation.file != nil ? "Add a comment (optional)" : "What should change?", text: $annotation.note)
                .lineLimit(2...5)
                .focused($focus, equals: .comment)
                .fixedSize(horizontal: false, vertical: true)
                .padding(12)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            if annotation.selection?.unit == .css {
                if annotation.localLabel != nil {
                    Toggle("Include original label", isOn: $annotation.includeLabel)
                }
                if !editingText && !canPreview {
                    Text("Saved selection from an earlier view.")
                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                }
            } else if annotation.selection != nil {
                DisclosureGroup(isExpanded: $details) {
                    VStack(alignment: .leading, spacing: 8) {
                        context
                        if annotation.localLabel != nil {
                            Toggle("Include original label in message", isOn: $annotation.includeLabel)
                        }
                        Text("No screenshot attached. Use + in chat to add one.")
                            .foregroundStyle(FlightDeck.muted)
                    }.padding(.top, 6)
                } label: {
                    Text(annotation.includeLabel ? "Details · Original label included" : "Details")
                        .foregroundStyle(FlightDeck.muted)
                }
                .font(FlightDeck.TypeScale.secondary)
            }
            let draftBytes = model.projectedBytes(for: proposed)
            if draftBytes > 4096 {
                Text("This draft is \(draftBytes - 4096) bytes over the send limit. You can save the note and shorten it later.")
                    .foregroundStyle(FlightDeck.warning)
                    .font(FlightDeck.TypeScale.secondary)
            }
            if model.sessionID == nil {
                Text("Open a project before attaching notes to a conversation.")
                    .foregroundStyle(FlightDeck.warning)
            }
            HStack {
                if saved {
                    Button("Remove", role: .destructive) {
                        model.remove(annotation)
                        dismiss()
                    }
                    .disabled(model.sending || model.connecting)
                }
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(textChange && canPreview ? (saved ? "Update preview" : "Preview & attach")
                       : (saved ? "Save note" : "Attach to chat")) {
                    model.attach(proposed)
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(model.sessionID == nil || model.sending || model.connecting ||
                          (editingText && replacement.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
            }
        }
        .padding(18)
        .frame(width: 410)
        .background(FlightDeck.field)
        .onAppear { focus = editingText ? .text : .comment }
    }

    private var context: some View {
        ScrollView {
            Text(verbatim: annotation.displayContext).font(FlightDeck.TypeScale.code).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .foregroundStyle(FlightDeck.muted)
        }
        .frame(maxHeight: 90).scrollBounceBehavior(.basedOnSize)
    }
}
