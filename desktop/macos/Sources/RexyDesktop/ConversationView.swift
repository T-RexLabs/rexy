import SwiftUI
import UniformTypeIdentifiers
import RexyClient

struct ConversationView: View {
    let headerHeight: CGFloat
    let headerInset: CGFloat
    @EnvironmentObject private var model: DesktopModel

    @FocusState private var composing: Bool
    @State private var positionedSession: String?
    @State private var editingGoal = false
    @State private var preparing: Event?
    @AppStorage("desktop.bodySize") private var bodySize = FlightDeck.TypeScale.Conversation.defaultSize
    private var fonts: FlightDeck.TypeScale.Conversation { .init(size: bodySize) }

    var body: some View {
        VStack(spacing: 0) {
            header
            Hairline()
            if model.connecting {
                ProgressView("Opening workspace…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.sessionID == nil {
                welcome
            } else if model.review.showingDraft {
                DraftReview(tabs: model.tabs, inline: true)
            } else {
                if starting {
                    Spacer(minLength: 0)
                    if model.draft.isEmpty && model.annotations.isEmpty && model.options == ComposerOptions() {
                        ChatStart()
                            .frame(height: 76)
                    } else {
                        Color.clear.frame(height: 76)
                    }
                } else {
                    transcript
                }
                if let failure = model.providerFailure {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(failure.needsProviderSignIn
                             ? "Check your provider credentials, then retry the request."
                             : "The provider stopped the request.")
                            .foregroundStyle(FlightDeck.warning)
                            .fixedSize(horizontal: false, vertical: true)
                        HStack {
                            if failure.needsProviderSignIn {
                                Button(model.activeConnection == nil ? "Reload Configuration" : "Connect Provider…") {
                                    model.repairProvider()
                                }
                            }
                            Spacer()
                            Button("Retry") { model.resumeGeneration() }
                                .help("Retry the previous request without sending the draft")
                        }
                        .disabled(model.busy)
                    }
                    .padding(12)
                }
                if let issue = model.connectionIssue {
                    HStack {
                        Text("Disconnected. Your draft is still here.")
                            .foregroundStyle(FlightDeck.warning)
                            .help(issue)
                        Spacer()
                        Button("Reconnect") { model.reconnect() }
                            .disabled(model.busy)
                    }
                    .padding(12)
                } else if model.review.pending > 0 && !showingPendingEdit {
                    Button { model.showEdits() } label: {
                        HStack {
                            Image(systemName: "arrow.triangle.branch")
                            Text("Review changes · \(model.review.pending) pending")
                            Spacer()
                            Image(systemName: "chevron.right")
                        }
                        .padding(12)
                        .foregroundStyle(FlightDeck.accent)
                        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                    }
                    .buttonStyle(.plain)
                    .padding(.horizontal, 16)
                }
                composer.frame(maxWidth: starting ? 680 : 820)
                if starting { Spacer(minLength: 0) }
            }
        }
        .background(FlightDeck.background)
        .sheet(isPresented: $editingGoal) {
            ChatGoalEditor(goal: model.options.goal).environmentObject(model)
        }
        .sheet(item: $preparing) { request in
            ProposalSheet(previous: request)
        }
    }

    private var starting: Bool {
        model.layout == .chat && model.tabs.items.isEmpty && model.previous.isEmpty &&
        model.transcript.messages.isEmpty && model.transcript.draft == nil &&
        !model.generating && !model.paused && !model.disconnected && model.review.pending == 0
    }

    private var header: some View {
        let hasConversation = model.sessionID != nil && !model.connecting
        return HStack(spacing: 10) {
            if !model.showsSidebar {
                PanelButton(icon: "sidebar.left", title: "Show sidebar", action: model.toggleSidebar)
            }
            if hasConversation {
                Text(model.title == "New conversation" ? "New chat" : model.title).font(FlightDeck.TypeScale.heading).foregroundStyle(FlightDeck.text).lineLimit(1)
            }
            Spacer(minLength: 0)
            Menu {
                WorkspaceTools()
            } label: { Label("Tools", systemImage: "square.grid.2x2") }
            .menuStyle(.borderlessButton).tint(FlightDeck.muted).menuIndicator(.hidden).fixedSize()
            .font(FlightDeck.TypeScale.secondary)
            if hasConversation {
                Menu {
                    Button("New Chat") { model.newChat() }
                    Menu("Move to Project") { ProjectChoices() }
                    if !model.offline {
                        Toggle("Suggest Workspace Actions", isOn: $model.suggestActions)
                            .help("Ask for action buttons in replies. You choose which actions to run.")
                    }
                    Button("Copy Conversation") {
                        let text = model.conversationText
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(text, forType: .string)
                    }
                } label: { Image(systemName: "ellipsis") }
                .menuStyle(.borderlessButton).tint(FlightDeck.muted).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("Conversation actions")
            }
            PanelButton(icon: "sidebar.right", title: model.layout == .chat ? "Show workspace" : "Hide workspace",
                        action: model.toggleWorkspace)
        }
        .foregroundStyle(FlightDeck.muted)
        .padding(.leading, model.showsSidebar ? 20 : headerInset)
        .padding(.trailing, 14)
        .frame(height: headerHeight)
        .background(TitleDragArea())
    }

    private var welcome: some View {
        VStack(spacing: 16) {
            RexyWordmark(large: true)
            if let error = model.error { Text(error).foregroundStyle(FlightDeck.warning) }
            Button("New Chat") { model.newChat() }
        }
        .padding(30)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var showingPendingEdit: Bool {
        guard model.layout != .chat, case .changes = model.tabs.active.content,
              model.tabs.patch == nil, model.review.section == .edits else { return false }
        return model.review.current?.state == .pending
    }

    private var transcript: some View {
        GeometryReader { viewport in
            messages(minHeight: viewport.size.height)
        }
    }

    private func messages(minHeight: CGFloat) -> some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 18) {
                    PreviousConversation(fonts: fonts)
                    let rows = model.transcript.rows
                    ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                        let request = ConversationRow.reviewRequest(at: index, in: rows)
                        Group {
                            if row.first.kind == "assistant" {
                                let operations = index > 0 ? rows[index - 1].operations : []
                                reply(row.first, operations: operations, request: request, latest: index == rows.count - 1)
                            } else if row.operations.isEmpty {
                                message(row.first)
                            } else if index + 1 == rows.count || rows[index + 1].first.kind != "assistant" {
                                ActivityRow(events: row.operations)
                            }
                        }
                        .background {
                            if model.messageLocation?.session == model.sessionID, model.messageLocation?.sequence == row.id {
                                RoundedRectangle(cornerRadius: FlightDeck.Radius.row)
                                    .fill(FlightDeck.accent.opacity(0.10)).padding(-5)
                            }
                        }
                        .id(row.id)
                        .task(id: model.review.items.map(\.id)) {
                            if let request { await model.linkEdits(request) }
                        }
                        if let request {
                            ForEach(model.review.linkedEdits(for: request.sequence)) { edit in
                                DecisionCard(request: request.sequence, editID: edit.id)
                            }
                        }
                    }
                    if let draft = model.transcript.draft {
                        HStack(alignment: .top) {
                            RexyWorkingMark()
                            Text(verbatim: draft).foregroundStyle(FlightDeck.muted)
                        }
                    }
                    Color.clear.frame(height: 1).id("end")
                }
                .padding(FlightDeck.Spacing.transcript)
                // Short conversations start at the top even with a bottom scroll anchor.
                .frame(maxWidth: 820, minHeight: minHeight, alignment: .topLeading)
                .frame(maxWidth: .infinity)
                .lineSpacing(fonts.lineSpacing)
                .font(fonts.body)
                .textSelection(.enabled)
            }
            .defaultScrollAnchor(.bottom)
            // Clearing a filter removes the highlight without moving the reader.
            .onChange(of: model.messageLocation) {
                if let target = model.messageLocation, target.session == model.sessionID {
                    reader.scrollTo(target.sequence, anchor: .center)
                }
            }
            .task(id: ScrollTarget(last: model.transcript.messages.last?.sequence,
                                   draft: model.transcript.draft?.utf8.count,
                                   reviewing: model.review.pending > 0)) {
                await Task.yield()
                guard !Task.isCancelled else { return }
                if let target = model.messageLocation, target.session == model.sessionID {
                    reader.scrollTo(target.sequence, anchor: .center)
                } else {
                    reader.scrollTo("end", anchor: .bottom)
                }
            }
        }
    }

    @ViewBuilder
    private func message(_ event: Event) -> some View {
        switch event.kind {
        case "user":
            let visible = event.text.map { EarlierChat.visibleText($0, prior: model.previous) }
            UserMessage(text: visible ?? "", offline: model.offline, fonts: fonts)
                .contextMenu { copyMessage(event) }
            if let text = visible, let request = DesktopAction.pageRequest(in: text) {
                let url = request.url
                Group {
                    if let selector = request.selector, model.layout == .split,
                       model.tabs.showsPage(url, in: model.tabs.active) {
                        Button {
                            guard model.layout == .split, model.tabs.showsPage(url, in: model.tabs.active) else { return }
                            model.execute(.select(selector))
                        } label: {
                            Label("Select \(selector) in preview", systemImage: "scope")
                        }
                        .disabled(model.busy)
                    } else {
                        Button { model.follow(url) } label: {
                            Label("Open \(url.host ?? "page") in Browser", systemImage: "globe")
                        }
                    }
                }
                .font(FlightDeck.TypeScale.interface)
                .help(url.absoluteString)
                .frame(maxWidth: .infinity, alignment: .trailing)
            }
        default:
            Text(event.detail ?? event.reason ?? "Session paused")
                .foregroundStyle(FlightDeck.warning)
        }
    }

    private func reply(_ event: Event, operations: [Event], request: Event?, latest: Bool) -> some View {
        VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
            RexyWordmark().foregroundStyle(FlightDeck.text)
            if !operations.isEmpty { ActivityRow(events: operations) }
            AssistantText(text: event.text ?? "", fonts: fonts,
                          hasReview: request.map { !model.review.linkedEdits(for: $0.sequence).isEmpty } ?? false)
            HStack(spacing: 12) {
                Button { copyText(event) } label: { Image(systemName: "square.on.square") }
                    .disabled(event.text?.isEmpty != false)
                    .accessibilityLabel("Copy response")
                    .help("Copy response")
                if latest, model.hasProject, !model.offline, let request, let text = request.text,
                   request.messageId != nil, ReviewRequest.caption(text, offline: false) == nil,
                   model.review.linkedEdits(for: request.sequence).isEmpty {
                    Button { preparing = request } label: {
                        Image(systemName: "arrow.triangle.branch")
                    }
                    .accessibilityLabel("Prepare changes…")
                    .help("Prepare changes from this answer…")
                    .disabled(model.busy || model.disconnected || model.generating || model.paused)
                }
            }
            .buttonStyle(.plain)
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
        }
        .contextMenu { copyMessage(event) }
    }

    private func copyText(_ event: Event) {
        guard let text = event.text, !text.isEmpty else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    private func copyMessage(_ event: Event) -> some View {
        Button("Copy Message") { copyText(event) }
            .disabled(event.text?.isEmpty != false)
    }

    private var composer: some View {
        let bytes = model.message.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count
        let canSend = !model.editingWebNote && !model.disconnected && (1...4096).contains(bytes)
        return VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 10) {
                ComposerChips(editingGoal: $editingGoal)
                let pending = model.editingWebNote ? nil : model.pendingWebSelection
                let others = model.otherWebMoves
                if !model.annotations.isEmpty || pending != nil || !others.isEmpty {
                    HStack {
                        AttachmentStrip(pending: pending, otherMoves: others)
                        if !model.annotations.isEmpty {
                            Button("Review draft") { model.review.showingDraft = true }
                                .buttonStyle(.plain).foregroundStyle(FlightDeck.accent)
                                .font(FlightDeck.TypeScale.secondary).fixedSize()
                        }
                    }.disabled(model.editingWebNote)
                }
                ConversationField(prompt: "Ask Rexy or describe a change…", text: $model.draft)
                    .focused($composing)
                    .onKeyPress(keys: [.return], phases: [.down, .repeat]) { key in
                        guard composing, key.modifiers.intersection([.command, .control, .option]).isEmpty,
                              let editor = NSApp.keyWindow?.firstResponder as? NSTextView,
                              !editor.hasMarkedText() else { return .ignored }
                        if key.modifiers.contains(.shift) {
                            // SwiftUI's vertical field can select the entire draft on Return.
                            editor.insertText("\n", replacementRange: editor.selectedRange())
                            return .handled
                        }
                        if key.phase == .down && canSend && !model.busy && !model.generating && !model.paused {
                            model.send()
                        }
                        return .handled
                    }
                    .help("Return to send · Shift Return for a new line")
                    .task(id: model.sessionID) {
                        await Task.yield()
                        guard !Task.isCancelled, !model.editingWebNote, model.transcript.messages.isEmpty else { return }
                        composing = true
                    }
                    .onReceive(NotificationCenter.default.publisher(for: NSTextView.didChangeSelectionNotification)) { event in
                        // Only the first automatic selection on a restored draft belongs to us.
                        // Leave later user selections and marked text alone.
                        guard let session = model.sessionID, positionedSession != session,
                              let editor = event.object as? NSTextView, editor.isEditable,
                              editor.window?.firstResponder === editor, editor.string == model.draft,
                              !editor.hasMarkedText() else { return }
                        positionedSession = session
                        let length = editor.string.utf16.count
                        if length > 0, editor.selectedRange().length == length {
                            editor.setSelectedRange(NSRange(location: length, length: 0))
                        }
                    }
                    .onChange(of: model.composerRequest) { composing = true }
                    .lineLimit(2...8)
                    .onPasteCommand(of: [.image]) { _ in model.pasteImage() }
                    .padding(.horizontal, 5).padding(.vertical, 6)
                HStack {
                    ComposerAddMenu(model: model, editingGoal: $editingGoal)
                        .frame(width: 24, height: 24)
                    if !model.localDraft { ModelMenu() }
                    Spacer(minLength: 0)
                    if model.paused {
                        Button { model.resumeGeneration() } label: {
                            Label("Resume", systemImage: "play.fill").foregroundStyle(FlightDeck.accent)
                        }.help("Resume the paused request without sending the draft")
                    } else if model.generating {
                        Button { model.stopGeneration() } label: {
                            Image(systemName: "stop.fill").frame(width: 30, height: 30)
                                .foregroundStyle(FlightDeck.background)
                                .background(FlightDeck.accent, in: Circle())
                        }
                        .help("Stop generation").accessibilityLabel("Stop generation")
                    } else if model.localDraft {
                        Button("Connect to send") { model.setupProvider(for: model.root) }
                            .foregroundStyle(FlightDeck.accent)
                            .keyboardShortcut(.return, modifiers: .command)
                    } else {
                    Button { model.send() } label: {
                        if model.sending {
                            ProgressView().controlSize(.small).frame(width: 28, height: 28)
                                .accessibilityLabel("Sending")
                        } else {
                            Image(systemName: "paperplane")
                                .rotationEffect(.degrees(45))
                                .font(FlightDeck.TypeScale.icon.weight(.medium))
                                .foregroundStyle(FlightDeck.background)
                                .frame(width: 30, height: 30)
                                .background(FlightDeck.accent, in: Circle())
                        }
                    }
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(!canSend || model.sending)
                    .help(bytes > 4096 ? "Shorten your message to send" :
                        "Send message (Return)")
                    .accessibilityLabel("Send message")
                    }
                }
                .foregroundStyle(FlightDeck.muted)
            }
            .buttonStyle(.plain)
            .dropDestination(for: URL.self) { urls, _ in model.attachFiles(urls) }
            .disabled(model.busy)
            .padding(.horizontal, 10).padding(.top, 11).padding(.bottom, 9)
            .background(LinearGradient(colors: [FlightDeck.composer.opacity(0.8), FlightDeck.composer.opacity(0.64)],
                                       startPoint: .topLeading, endPoint: .bottomTrailing), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.composer))
            .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.composer)
                .strokeBorder(FlightDeck.line.opacity(composing ? 0.85 : 0.44)).allowsHitTesting(false))
            HStack {
                Menu {
                    Section("Move Chat to Project") { ProjectChoices() }
                } label: {
                    Label(model.projectName, systemImage: "folder").lineLimit(1).truncationMode(.middle)
                }
                .fixedSize().frame(maxWidth: 168, alignment: .leading).clipped()
                .menuStyle(.borderlessButton).tint(FlightDeck.muted)
                .help(model.hasProject ? "Move conversation to or from a project" : "This chat has no project file access. Choose a project to move it.")
                if model.hasProject && !model.localDraft { WorkspaceStatus() }
                if model.hasProject && !model.localDraft && !model.disconnected && !model.annotations.isEmpty {
                    if let issue = model.proposalIssue {
                        Text("Offline requires one web move")
                            .help(issue).accessibilityLabel(issue)
                    } else {
                        Button(model.proposalAction) { model.requestProposal() }
                            .buttonStyle(.plain)
                            .foregroundStyle(FlightDeck.accent)
                            .disabled(model.busy)
                    }
                }
                Spacer()
                if bytes > 4096 {
                    Text("\(bytes - 4096) bytes over")
                        .foregroundStyle(FlightDeck.warning)
                        .help("Shorten the message or remove a note before sending.")
                } else if bytes >= 3072 {
                    Text("\(4096 - bytes) bytes left").monospacedDigit()
                }
            }
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
            .frame(minHeight: FlightDeck.Spacing.footer)
        }
        .padding(.horizontal, FlightDeck.Spacing.panel)
        .padding(.top, 8)
    }
}

// A lazy transcript row can outlive a decision. Read the current state in the
// card itself, even when neither the request nor the proposal ID changed.
private struct DecisionCard: View {
    @EnvironmentObject private var model: DesktopModel
    let request: Int64
    let editID: Int64

    var body: some View {
        if let edit = model.review.linkedEdits(for: request).first(where: { $0.id == editID }) {
            Button { model.showEdits(edit) } label: {
                HStack {
                    Image(systemName: "doc.text")
                    Text("#\(edit.id)").monospacedDigit().foregroundStyle(FlightDeck.muted)
                    Text(edit.path).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Text(model.review.status(edit)).foregroundStyle(edit.state.color)
                    Image(systemName: "chevron.right")
                }
                .font(FlightDeck.TypeScale.interface)
                .padding(10)
                .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            }
            .buttonStyle(.plain)
        }
    }
}

private struct ScrollTarget: Equatable {
    let last: Int64?
    let draft: Int?
    let reviewing: Bool
}

private struct ActivityRow: View {
    let events: [Event]
    private static let titles = ["workspace.read": "Read file", "workspace.search": "Searched project",
                                 "workspace.list": "Listed files", "workspace.apply_patch": "Prepared patch",
                                 "workspace.edit": "Prepared edit", "workspace.replace": "Prepared replacement"]
    private var summary: String {
        let reads = events.filter { $0.name == "workspace.read" }.count
        let edits = events.filter { ["workspace.edit", "workspace.replace", "workspace.apply_patch"].contains($0.name) }.count
        if reads + edits == events.count {
            var labels: [String] = []
            if reads > 0 { labels.append(reads == 1 ? "1 file read" : "\(reads) file reads") }
            if edits > 0 { labels.append(edits == 1 ? "1 edit request" : "\(edits) edit requests") }
            return labels.joined(separator: " · ")
        }
        return "Workspace activity · \(events.count)"
    }

    var body: some View {
        DisclosureGroup {
            ForEach(events) { event in
                let name = event.name ?? "Tool"
                Text(Self.titles[name] ?? name).help(name)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        } label: { Label(summary, systemImage: "checklist") }
        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
    }
}

private struct ChatStart: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var emptyFolder: URL?

    var body: some View {
        VStack(spacing: 10) {
            HStack(spacing: 10) {
                RexyAvatar(scale: 1.25)
                Text(model.hasProject ? model.projectName : "What can I help with?")
                    .font(FlightDeck.TypeScale.brand).lineLimit(1).truncationMode(.middle)
            }
            if model.offline && !model.localDraft {
                Text("Offline test · Rexy echoes your message.").foregroundStyle(FlightDeck.muted)
            } else if model.hasProject {
                if emptyFolder == model.root {
                    Text("This folder is empty. What would you like to build?").foregroundStyle(FlightDeck.muted)
                } else {
                    Button("Browse files", systemImage: "folder") { model.browseProjectFiles() }
                        .buttonStyle(.plain).foregroundStyle(FlightDeck.muted)
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .padding(.horizontal, 16)
        .task(id: model.root) {
            guard model.hasProject, let root = model.root else { return }
            let empty = await Task.detached { Self.isEmpty(root) }.value
            if !Task.isCancelled { emptyFolder = empty ? root : nil }
        }
    }

    nonisolated static func isEmpty(_ root: URL) -> Bool {
        var failed = false
        let entries = FileManager.default.enumerator(at: root, includingPropertiesForKeys: [],
            options: [.skipsHiddenFiles, .skipsSubdirectoryDescendants]) { _, _ in
                failed = true
                return false
            }
        guard let entries else { return false }
        return entries.nextObject() == nil && !failed
    }
}

/// Keep a moved request readable without discarding the original annotation details.
struct UserMessage: View {
    let text: String
    let offline: Bool
    let fonts: FlightDeck.TypeScale.Conversation

    static func summary(_ text: String, offline: Bool) -> String? {
        ReviewRequest.caption(text, offline: offline) ?? ComposerOptions.caption(text)
    }

    var body: some View {
        Group {
            if let summary = Self.summary(text, offline: offline) {
                VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
                    let paragraphs = TranscriptProse.paragraphs(summary)
                    ForEach(paragraphs.indices, id: \.self) { index in
                        Text(verbatim: paragraphs[index])
                    }
                    DisclosureGroup {
                        Text(verbatim: text).font(fonts.code)
                    } label: {
                        Label("Full request", systemImage: "arrow.triangle.branch")
                            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                    }
                }
            } else {
                Text(verbatim: text)
            }
        }
        .padding(.vertical, 10).padding(.horizontal, 14)
        .background(FlightDeck.panel, in: UnevenRoundedRectangle(
            topLeadingRadius: 17, bottomLeadingRadius: 17, bottomTrailingRadius: 5, topTrailingRadius: 17))
        .padding(.leading, 48)
        .frame(maxWidth: .infinity, alignment: .trailing)
    }
}
