import RexyClient
import SwiftUI

extension Annotation {
    var contextTitle: String {
        guard file != nil else { return targetTitle }
        return String(context.prefix { $0 != "\n" }).replacingOccurrences(of: "Project file: ", with: "", options: .anchored)
    }

    var isAttachedText: Bool {
        context.hasPrefix("Attached file: ") && context.hasSuffix("\n[End of attachment]")
    }

    // The heading identifies the source. Keep request metadata out of the code preview.
    var displayContext: String {
        if isTerminalOutput { return String(context.drop(while: { $0 != "\n" }).dropFirst()) }
        guard reviewLine != nil || lines != nil || isAttachedText,
              let end = context.firstIndex(of: "\n") else { return context }
        let body = context[context.index(after: end)...]
        return isAttachedText ? String(body.dropLast("\n[End of attachment]".count)) : String(body)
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
                        Text("Edits").tag(ReviewModel.Section.edits)
                        Text("History").tag(ReviewModel.Section.history)
                        Text("Summary").tag(ReviewModel.Section.summary)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .fixedSize()
                }
                Spacer()
                if model.layout == .workspace {
                    RequestControls()
                }
                if tabs.patch != nil {
                    Button("Back") { tabs.patch = nil }
                } else {
                    Menu {
                        Button("Open Patch File…") {
                            let panel = NSOpenPanel()
                            panel.directoryURL = model.root
                            panel.message = "Choose a unified diff or patch to review locally."
                            if panel.runModal() == .OK {
                                tabs.patch = panel.url?.resolvingSymlinksInPath().standardizedFileURL
                            }
                        }
                    } label: {
                        Label("More change actions", systemImage: "ellipsis").labelStyle(.iconOnly)
                    }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    .accessibilityLabel("More change actions")
                    .help("More change actions")
                }
            }
            .paneToolbar()
            Hairline()
            if let patch = tabs.patch {
                TextPreview(file: patch, diff: true)
            } else if review.section == .history {
                ChangeHistoryView(review: review).id(model.sessionID)
            } else if review.section == .summary {
                ConversationChanges(review: review).id(model.sessionID)
            } else {
                DiffReview(review: review)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct DraftReview: View {
    @EnvironmentObject private var model: DesktopModel
    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Message context").font(FlightDeck.TypeScale.label)
                Spacer()
                Button("Done", action: finishReview).keyboardShortcut(.cancelAction)
            }.padding(12)
            Hairline()
            if !model.hasMessageContext && model.draft.isEmpty {
                EmptyPane(title: "No attachments", icon: "paperclip",
                    detail: "Attach a file or add a note to a page or app window.").centered
            } else {
                ScrollViewReader { reader in
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 8) {
                            let text = model.outgoingText
                            if model.annotations.isEmpty {
                                messageText(text)
                            } else {
                                DisclosureGroup("Message text") { messageText(text) }
                                    .foregroundStyle(FlightDeck.muted)
                                attachmentSummary
                            }
                            ForEach(Array(model.annotations.enumerated()), id: \.element.id) { index, pin in
                                row(pin, number: index + 1).id(pin.id)
                            }
                            if model.canAttachPreview {
                                Button { model.reviewPageImage() } label: {
                                    Label("Review page screenshot…", systemImage: "camera")
                                }
                                .help("Preview the visible page before adding it")
                            }
                        }
                        .padding(12)
                    }
                    .task(id: model.review.attachmentFocus) {
                        guard let target = model.review.attachmentFocus else { return }
                        reader.scrollTo(target, anchor: .center)
                    }
                }
                if model.layout == .workspace {
                    Hairline()
                    Button("Continue in chat") {
                        model.revealConversation()
                        finishReview()
                    }.padding(12)
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(FlightDeck.background)
        .onChange(of: model.hasMessageContext) {
            if !model.hasMessageContext && model.review.showingDraft { finishReview() }
        }
    }

    @ViewBuilder
    private var attachmentSummary: some View {
        let web = model.annotations.filter { $0.selection?.unit == .css }
        HStack(spacing: 12) {
            if !web.isEmpty {
                let saved = web.filter { model.isSavedSelection($0) }.count
                if saved > 0 {
                    Label("\(saved) saved", systemImage: "clock")
                        .help("Saved targets stay in the message. Reselect to preview them again.")
                }
                if saved < web.count {
                    Label("\(web.count - saved) live on page", systemImage: "scope")
                        .foregroundStyle(FlightDeck.working)
                }
            }
            Spacer()
            let images = model.annotations.filter { $0.image != nil }.count
            Text(images == 0 ? "No image" : "\(images) image\(images == 1 ? "" : "s")")
        }
        .foregroundStyle(FlightDeck.muted)
        .lineLimit(1)
    }

    private func finishReview() {
        model.review.showingDraft = false
        if model.layout != .workspace { model.composerRequest = UUID() }
    }

    private func messageText(_ text: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: text.isEmpty ? "Write a message to preview it." : text)
                .textSelection(.enabled)
                .foregroundStyle(FlightDeck.text)
            Text("\(text.utf8.count) / \(4096) bytes · Current message only")
                .font(FlightDeck.TypeScale.caption)
                .foregroundStyle(text.utf8.count > 4096 ? FlightDeck.warning : FlightDeck.muted)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 6)
    }

    private func row(_ pin: Annotation, number: Int) -> some View {
        let saved = model.isSavedSelection(pin)
        let web = pin.selection?.unit == .css
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 5) {
                Text("\(number)").monospacedDigit().foregroundStyle(FlightDeck.accent)
                Text(verbatim: pin.selection != nil ? pin.targetTitle : pin.contextType)
                    .font(FlightDeck.TypeScale.label)
                    .lineLimit(2)
                    .help(pin.targetTitle)
                Spacer(minLength: 0)
                if web || pin.isTerminalOutput { SaveToolSnapshot(pin: pin) }
                if saved && web {
                    Button("Reselect") { model.reselect(pin, from: .context) }
                        .foregroundStyle(FlightDeck.accent)
                        .accessibilityLabel("Reselect attachment \(number)")
                        .help("Choose this saved target on the page")
                        .fixedSize()
                } else if !saved, pin.surfaceID != nil || pin.file != nil || pin.reviewLine != nil {
                    Button {
                        model.review.showingDraft = false
                        model.reveal(pin)
                    } label: { Image(systemName: "scope") }
                        .foregroundStyle(FlightDeck.working)
                        .accessibilityLabel("Locate attachment \(number)").help("Show in workspace")
                }
                Button {
                    // The sheet keeps both the review and the preview in place.
                    model.editor = pin
                } label: { Image(systemName: "pencil") }
                    .accessibilityLabel("Edit attachment \(number)")
                    .help(web && pin.localLabel != nil ? "Edit note and original label sharing" : "Edit note")
                Button { model.remove(pin) } label: { Image(systemName: "xmark") }
                    .accessibilityLabel("Remove attachment \(number)")
                    .help("Remove from draft")
            }
            .buttonStyle(ControlStyle())
            if pin.file != nil {
                Text(verbatim: pin.contextTitle).textSelection(.enabled)
                if pin.lines != nil {
                    Text(verbatim: pin.displayContext).font(FlightDeck.TypeScale.code).textSelection(.enabled)
                } else {
                    Text("Path only. Rexy can read the file using project tools.")
                        .foregroundStyle(FlightDeck.muted)
                }
            } else if pin.image != nil {
                let position = model.annotations.prefix(number).filter { $0.image != nil }.count
                Text("Image #\(position) · \(pin.targetTitle)")
                if let image = pin.previewImage {
                    Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 140)
                        .accessibilityLabel(pin.label)
                }
            } else if pin.reviewLine != nil {
                Text(verbatim: pin.targetTitle)
            }
            if saved && !web {
                Label("Saved snapshot", systemImage: "clock").foregroundStyle(FlightDeck.muted)
            }
            if let replacement = pin.selection?.replacementText {
                Label { Text(verbatim: replacement).textSelection(.enabled) } icon: {
                    Image(systemName: "arrow.right")
                }
                .foregroundStyle(FlightDeck.working)
            }
            if !pin.note.isEmpty { Text(verbatim: pin.note).textSelection(.enabled) }
            if let value = pin.selection {
                let unit = web ? "px" : "pt"
                let x = Int(value.sourceOffset.width)
                let y = Int(value.sourceOffset.height)
                if x != 0 || y != 0 {
                    let horizontal = x == 0 ? "" : "\(abs(x)) \(unit) \(x < 0 ? "left" : "right")"
                    let vertical = y == 0 ? "" : "\(abs(y)) \(unit) \(y < 0 ? "up" : "down")"
                    Label([horizontal, vertical].filter { !$0.isEmpty }.joined(separator: ", "),
                          systemImage: "arrow.up.and.down.and.arrow.left.and.right")
                }
                if let room = value.makesRoom {
                    Label(room ? "Make room" : "Move freely", systemImage: "arrow.up.and.down.and.arrow.left.and.right")
                }
                if let size = value.proposedSize {
                    Label("Resize to \(Int(size.width.rounded())) × \(Int(size.height.rounded())) \(unit)",
                          systemImage: "arrow.up.left.and.arrow.down.right")
                }
                if pin.includeLabel, pin.localLabel != nil {
                    Button {
                        if let i = model.annotations.firstIndex(where: { $0.id == pin.id }) {
                            model.annotations[i].includeLabel = false
                        }
                    } label: {
                        Label("Original label included", systemImage: "xmark.circle")
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(FlightDeck.accent)
                    .help("Leave the original label out of the message")
                    .accessibilityLabel("Stop sharing original label for attachment \(number)")
                }
            } else if pin.isAttachedText || pin.isTerminalOutput {
                DisclosureGroup {
                    Text(verbatim: pin.displayContext).foregroundStyle(FlightDeck.muted).textSelection(.enabled)
                } label: {
                    Text(verbatim: pin.targetTitle).lineLimit(2).truncationMode(.middle)
                }
            } else if pin.file == nil && pin.image == nil && pin.sampledControlTitle == nil {
                Text(verbatim: pin.displayContext).foregroundStyle(FlightDeck.muted).textSelection(.enabled)
            }
        }
        .accessibilityElement(children: .contain)
        .onHover { model.review.highlightedNote = $0 ? pin.id : nil }
        .onDisappear { if model.review.highlightedNote == pin.id { model.review.highlightedNote = nil } }
        .disabled(model.sending)
        .padding(10)
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .overlay {
            if model.review.attachmentFocus == pin.id {
                RoundedRectangle(cornerRadius: FlightDeck.Radius.row)
                    .strokeBorder(FlightDeck.accent).allowsHitTesting(false)
            }
        }
    }
}

struct AnnotationEditor: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State private var annotation: Annotation
    @State private var editingText: Bool
    @State private var replacement: String
    @State private var details = false
    @State private var referenceOnly = false
    private enum Field { case text, comment }
    @FocusState private var focus: Field?

    init(annotation: Annotation, editingText: Bool) {
        _annotation = State(initialValue: annotation)
        let selection = annotation.selection
        _editingText = State(initialValue: editingText || selection?.replacementText != nil)
        _replacement = State(initialValue: selection?.replacementText ?? selection?.editableText ?? "")
    }

    private var draft: Annotation? {
        if referenceOnly { return model.reference(for: annotation) }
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
        if let proposed = draft {
            editor(proposed)
        } else {
            VStack {
                Text("This file reference is no longer available.")
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
            }.padding()
        }
    }

    private func editor(_ proposed: Annotation) -> some View {
        let saved = model.annotations.contains { $0.id == annotation.id }
        let tooLarge = proposed.lines != nil && proposed.context.utf8.count > 4096
        let target = proposed.contextTitle
        let textChange = proposed.selection?.replacementText != nil
        return VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: annotation.file != nil ? "doc.text" : editingText ? "character.cursor.ibeam" : "bubble.left")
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
            if annotation.lines != nil {
                if model.reference(for: annotation) != nil {
                    Picker("Include", selection: $referenceOnly) {
                        Text("Selected lines").tag(false)
                        Text("File reference").tag(true)
                    }
                    .pickerStyle(.segmented).labelsHidden()
                } else {
                    Text("Selected lines · File reference already attached")
                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                }
            }
            if let image = annotation.previewImage {
                Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 140)
                    .accessibilityLabel(annotation.label)
                Text("The provider will see everything in this image when you send it. Check for private details before attaching.")
                    .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            } else if proposed.file != nil && proposed.lines == nil {
                Text("Path only. Rexy can read the file using project tools.")
                    .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            } else if annotation.selection == nil {
                context(proposed)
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
            ConversationField(prompt: editingText || annotation.selection == nil ? "Add a comment (optional)" : "What should change?", text: $annotation.note)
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
                        context(proposed)
                        if annotation.localLabel != nil {
                            Toggle("Include original label in message", isOn: $annotation.includeLabel)
                        }
                        Text("No screenshot attached.")
                            .foregroundStyle(FlightDeck.muted)
                    }.padding(.top, 6)
                } label: {
                    Text(annotation.includeLabel ? "Details · Original label included" : "Details")
                        .foregroundStyle(FlightDeck.muted)
                }
                .disclosureGroupStyle(SectionDisclosureStyle())
                .font(FlightDeck.TypeScale.secondary)
            }
            let draftBytes = model.projectedBytes(for: proposed)
            if tooLarge {
                Text(model.reference(for: annotation) == nil
                     ? "This excerpt is too large. Select fewer lines or use the attached reference."
                     : "This excerpt is too large. Choose File reference or select fewer lines.")
                    .foregroundStyle(FlightDeck.warning)
                    .font(FlightDeck.TypeScale.secondary)
            } else if draftBytes > 4096 {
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
                if proposed.selection?.unit == .css {
                    SaveToolSnapshot(pin: proposed)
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
                .disabled(tooLarge || model.sessionID == nil || model.sending || model.connecting ||
                          (editingText && replacement.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
            }
        }
        .padding(18)
        .frame(width: 410)
        .background(FlightDeck.field)
        .onAppear { focus = editingText ? .text : .comment }
    }

    private func context(_ draft: Annotation) -> some View {
        ScrollView {
            // Limit layout work for a selection that cannot be sent.
            let text = draft.displayContext
            let preview = draft.lines != nil && text.utf8.count > 4096 ? String(text.prefix(4096)) + "…" : text
            Text(verbatim: preview).font(FlightDeck.TypeScale.code).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .foregroundStyle(FlightDeck.muted)
        }
        .frame(maxHeight: 90).scrollBounceBehavior(.basedOnSize)
    }
}
