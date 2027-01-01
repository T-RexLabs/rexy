import SwiftUI
import UniformTypeIdentifiers
import RexyClient

// The macOS 14 direction check needs the previous offset. Scrolling inside
// the transcript must not invalidate every message for each new offset.
private final class TranscriptGeometry {
    var last: CGRect?
}

struct ConversationView: View {
    let headerHeight: CGFloat
    let headerInset: CGFloat
    var inLibrary = false
    var retained = false
    @EnvironmentObject private var model: DesktopModel

    @Environment(\.controlActiveState) private var windowState
    @State private var following = true
    // A section jump suspends following even when the target already fits
    // at the end. Only offer a jump if there is actually more to see.
    @State private var atBottom = true
    @State private var reading = false
    @State private var geometry = TranscriptGeometry()
    @State private var navigation = ReplyNavigation()
    @State private var composerHeight: CGFloat = 0
    @State private var contentHeight: CGFloat?
    @AppStorage("desktop.bodySize") private var bodySize = FlightDeck.TypeScale.Conversation.defaultSize
    private var fonts: FlightDeck.TypeScale.Conversation { .init(size: bodySize) }

    var body: some View {
        VStack(spacing: 0) {
            if !inLibrary {
                GeometryReader { frame in
                    header(width: frame.size.width)
                }
                .frame(height: headerHeight)
                Hairline()
            }
            if model.connecting && model.sessionID == nil {
                ProgressView("Opening workspace…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.sessionID == nil {
                welcome
            } else {
                if model.review.showingDraft {
                    DraftReview()
                } else {
                    conversation
                }
                // Keep the hidden transcript at the same height without a focusable editor.
                if retained {
                    Color.clear.frame(height: composerHeight)
                } else {
                    ConversationComposer().frame(maxWidth: starting ? 680 : 820)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { composerHeight = $0 }
                        .task(id: model.attachmentSearch?.id) { model.revealAttachmentMatch() }
                }
                if starting && !inLibrary && !model.review.showingDraft { Spacer(minLength: 0) }
            }
        }
        .background(FlightDeck.background)
        .disabled(model.connecting || retained)
        .overlay(alignment: .top) {
            if model.connecting && model.sessionID != nil {
                ProgressView().progressViewStyle(.linear).accessibilityLabel("Connecting")
            }
        }
    }

    @ViewBuilder
    private var conversation: some View {
        if model.loadingTranscript && !model.disconnected {
            ProgressView("Opening conversation…").controlSize(.small)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if starting && inLibrary {
            let attached = model.libraryDiscussion?.group == nil
            EmptyPane(title: attached ? "Ask about an attachment" : "Ask about your sources", icon: "text.quote",
                      detail: attached ? "Only the items you attach go with your question."
                          : "Check the excerpts above the message field before sending. Browsing other pages keeps the same sources.")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if starting {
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
        RequestRecovery()
        if !model.disconnected && model.review.pending > 0 && model.visibleEditID == nil {
            Button { model.showEdits() } label: {
                HStack {
                    Image(systemName: "arrow.triangle.branch")
                    if let edit = model.singleReviewLink {
                        Text(verbatim: "Review #\(edit.id) · \(edit.path)").lineLimit(1).truncationMode(.middle)
                    } else {
                        Text("Review changes · \(model.review.pending) pending")
                    }
                    Spacer()
                    Image(systemName: "chevron.right")
                }
                .font(FlightDeck.TypeScale.secondary)
                .padding(.horizontal, FlightDeck.Spacing.row).padding(.vertical, FlightDeck.Spacing.small)
                .foregroundStyle(FlightDeck.accent)
                .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            }
            .buttonStyle(.plain)
            .padding(.horizontal, FlightDeck.Spacing.panel)
        }
    }

    private var starting: Bool {
        !model.loadingTranscript && model.layout == .chat && model.tabs.items.isEmpty && model.previous.isEmpty &&
        model.transcript.messages.isEmpty && model.transcript.draft == nil &&
        !model.generating && !model.paused && !model.disconnected && model.review.pending == 0
    }

    private func header(width: CGFloat) -> some View {
        let hasConversation = model.sessionID != nil
        return HStack(spacing: FlightDeck.Spacing.row) {
            if !model.showsSidebar {
                PanelButton(icon: "sidebar.left", title: "Show sidebar", action: model.toggleSidebar)
            }
            if hasConversation {
                Text(model.title == "New conversation" ? "New chat" : model.title).font(FlightDeck.TypeScale.title).foregroundStyle(FlightDeck.text).lineLimit(1)
            }
            Spacer(minLength: 0)
            if hasConversation {
                if !model.review.showingDraft && !model.loadingTranscript {
                    ReplyHeaderActions(navigation: navigation, width: width - (model.showsSidebar ? 0 : headerInset + 38))
                        .font(FlightDeck.TypeScale.secondary)
                }
                Menu {
                    CommandButton(model: model, command: .palette)
                    Divider()
                    CommandButton(model: model, command: .newChat, label: "New Chat")
                    CommandButton(model: model, command: .memory)
                    Menu("Move to Project") { ProjectChoices() }
                    if !model.offline {
                        Toggle("Suggest Workspace Actions", isOn: $model.suggestActions)
                            .help("Ask for action buttons in replies. You choose which actions to run.")
                    }
                    Divider()
                    CommandButton(model: model, command: .copyContext)
                        .help("Copy a local reference and diagnostics without message text")
                    Button("Copy Conversation") {
                        let text = model.conversationText
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(text, forType: .string)
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .frame(width: FlightDeck.Control.regular, height: FlightDeck.Control.regular)
                        .contentShape(Rectangle())
                }
                .menuStyle(.button).buttonStyle(ControlStyle()).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("Conversation actions").help("Conversation actions")
            }
            PanelButton(icon: "sidebar.right", title: model.layout == .chat ? "Show workspace" : "Hide workspace",
                        action: model.toggleWorkspace)
        }
        .foregroundStyle(FlightDeck.muted)
        .padding(.leading, model.showsSidebar ? FlightDeck.Spacing.transcript : headerInset)
        .padding(.trailing, FlightDeck.Control.panelInset)
        .frame(height: headerHeight)
        .background(TitleDragArea())
    }

    private var welcome: some View {
        VStack(spacing: FlightDeck.Spacing.panel) {
            RexyWordmark(large: true)
            if let error = model.error { Text(error).foregroundStyle(FlightDeck.warning) }
            Text("Start a conversation here or open a project to work with files.")
                .multilineTextAlignment(.center).foregroundStyle(FlightDeck.muted)
            Button("New chat") { model.newChat() }
                .buttonStyle(.borderedProminent).controlSize(.large)
        }
        .padding(FlightDeck.Spacing.major)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var transcript: some View {
        GeometryReader { viewport in
            messages(viewport: viewport.size)
        }
    }

    private func messages(viewport: CGSize) -> some View {
        ScrollViewReader { reader in
            ScrollView {
                VStack(alignment: .leading, spacing: FlightDeck.Spacing.transcript) {
                    let rows = model.transcript.rows
                    let recent = TranscriptPosition.recentStart(in: rows, limit: TranscriptPosition.rowLimit)
                    if recent > 0 || !model.previous.isEmpty {
                        LazyVStack(alignment: .leading, spacing: FlightDeck.Spacing.transcript) {
                            PreviousConversation(fonts: fonts)
                            messages(rows, in: 0..<recent)
                        }
                    }
                    messages(rows, in: recent..<rows.count)
                    if let progress = model.progress {
                        VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
                            if rows.last?.first.kind != "tool" { RexyWordmark() }
                            if let draft = model.transcript.draft, !draft.isEmpty {
                                AssistantText(text: draft, fonts: fonts, streaming: true)
                            }
                            if model.stopping || model.transcript.draft?.isEmpty != false || model.tabs.appWindow.control != nil {
                                HStack(spacing: FlightDeck.Spacing.small) {
                                    if let request = model.tabs.appWindow.control, let plan = request.proposal {
                                        if !request.running {
                                            Label("Review in App Window", systemImage: "macwindow")
                                        } else {
                                            Text(request.status)
                                            if plan.steps.count > 1 {
                                                if request.paused {
                                                    Button("Resume") { model.tabs.appWindow.approveControls() }
                                                        .disabled(request.inFlight)
                                                } else {
                                                    Button("Pause") { model.tabs.appWindow.pauseControl() }
                                                }
                                            }
                                        }
                                        Button("Stop") { model.tabs.appWindow.resume() }
                                    } else {
                                        ProgressView().controlSize(.small).accessibilityHidden(true)
                                        Text(model.stopping ? "Pausing…" : model.tabs.appWindow.control?.status ?? progress)
                                    }
                                }
                                .foregroundStyle(FlightDeck.muted)
                                .font(FlightDeck.TypeScale.secondary)
                            }
                        }
                    }
                    Color.clear.frame(height: 1).id("end")
                }
                .padding([.top, .horizontal], FlightDeck.Spacing.transcript)
                // Short conversations start at the top.
                .frame(maxWidth: 820, minHeight: viewport.height, alignment: .topLeading)
                .frame(maxWidth: .infinity)
                .lineSpacing(fonts.lineSpacing)
                .font(fonts.body)
                .textSelection(.enabled)
                .onGeometryChange(for: CGRect.self) { proxy in
                    proxy.frame(in: .scrollView)
                } action: { frame in
                    let nearBottom = frame.maxY <= viewport.height + 8
                    if atBottom != nearBottom { atBottom = nearBottom }
                    if following && contentHeight != frame.height { contentHeight = frame.height }
                    let next: Bool
                    if #available(macOS 15, *) {
                        guard reading else { return }
                        next = nearBottom
                    } else {
                        next = TranscriptPosition.followsLatest(following, previous: geometry.last,
                                                                frame: frame, viewport: viewport.height)
                        if let previous = geometry.last, previous.size == frame.size, previous.minY != frame.minY,
                           NSApp.currentEvent?.type == .scrollWheel, model.messageLocation != nil {
                            model.messageLocation = nil
                        }
                        geometry.last = frame
                    }
                    if next != following { following = next }
                }
            }
            .trackReading($reading)
            .measureScrolling(.chatScroll)
            .onChange(of: !retained && following && windowState == .key ? model.activeChat : nil, initial: true) { _, visibleChat in
                model.readReplies(in: visibleChat)
            }
            .onDisappear { model.readReplies(in: nil) }
            .onChange(of: reading) {
                if reading, model.messageLocation != nil { model.messageLocation = nil }
            }
            .onChange(of: model.newTurn) { following = true }
            .overlay(alignment: .bottom) {
                if !following && !atBottom {
                    Button {
                        DesktopTelemetry.interaction(.jump)
                        model.messageLocation = nil
                        following = true
                        reader.scrollTo("end", anchor: .bottom)
                    } label: {
                        Image(systemName: "arrow.down")
                            .frame(width: 30, height: 30)
                            .background(FlightDeck.panel, in: Circle())
                            .overlay(Circle().strokeBorder(FlightDeck.line.opacity(0.5)))
                    }
                    .buttonStyle(.plain)
                    .help("Jump to latest")
                    .accessibilityLabel("Jump to latest")
                    .padding(.bottom, FlightDeck.Spacing.panel)
                }
            }
            .onChange(of: model.sessionID, initial: true) {
                geometry = TranscriptGeometry()
                contentHeight = nil
                reading = false
                following = true
            }
            .task(id: ScrollTarget(viewport: viewport, contentHeight: following && model.messageLocation == nil ? contentHeight : nil,
                                   location: model.messageLocation,
                                   last: model.transcript.messages.last?.sequence,
                                   draft: model.transcript.draft?.utf8.count,
                                   progress: model.progress, reviewing: model.review.pending > 0)) {
                await Task.yield()
                guard !Task.isCancelled else { return }
                if let target = model.messageLocation, target.session == model.sessionID {
                    let span = DesktopTelemetry.begin(.restore)
                    defer { span?.end([.cancelled: Task.isCancelled ? 1 : 0]) }
                    following = false
                    switch target.target {
                    case .message:
                        reader.scrollTo(target.sequence, anchor: .center)
                    case .reading(let section):
                        // A heading in lazy history exists only after its row appears.
                        if section == nil || navigation.current?.anchor.message != target.sequence {
                            reader.scrollTo(target.sequence, anchor: .top)
                            await Task.yield()
                            guard !Task.isCancelled else { return }
                        }
                        if let section {
                            reader.scrollTo(ReplyAnchor(message: target.sequence, block: section), anchor: .top)
                        }
                    }
                } else if following {
                    reader.scrollTo("end", anchor: .bottom)
                }
            }
        }
    }

    private func messages(_ rows: [ConversationRow], in range: Range<Int>) -> some View {
        ForEach(range.map { (index: $0, row: rows[$0]) }, id: \.row.id) { index, row in
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.transcript) {
                let request = ConversationRow.reviewRequest(at: index, in: rows)
                Group {
                    if row.first.kind == "assistant" {
                        let operations = index > 0 ? rows[index - 1].operations : []
                        reply(row.first, operations: operations, request: request, latest: index == rows.count - 1)
                    } else if !row.operations.isEmpty {
                        VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
                            RexyWordmark()
                            ActivityRow(events: row.operations)
                            // A steered turn can span two messages. Use the actual tool
                            // result without inventing ownership for request-level undo.
                            ForEach(row.operations) { operation in
                                if let id = operation.editDiffId, model.review.sources[id] == nil {
                                    DecisionCard(request: nil, editID: id)
                                }
                            }
                        }
                    } else if row.first.kind != "suspended" || index != rows.count - 1 ||
                                (!model.paused && model.providerFailure == nil && !model.disconnected) {
                        message(row.first)
                    }
                }
                .background {
                    if model.messageLocation?.session == model.sessionID, model.messageLocation?.sequence == row.id,
                       model.messageLocation?.target == .message {
                        RoundedRectangle(cornerRadius: FlightDeck.Radius.row)
                            .fill(FlightDeck.accent.opacity(0.10)).padding(-5)
                    }
                }
                .task(id: model.review.items.map(\.id)) {
                    if let request { await model.linkEdits(request) }
                }
                if let request {
                    ForEach(model.review.linkedEdits(for: request.sequence)) { edit in
                        DecisionCard(request: request.sequence, editID: edit.id)
                    }
                    RequestUndoButton(request: request.sequence)
                }
            }
            .id(row.id)
        }
    }

    @ViewBuilder
    private func message(_ event: Event) -> some View {
        switch event.kind {
        case "user":
            let visible = event.text.map { EarlierChat.visibleText($0, prior: model.previous) }
            UserMessage(text: visible ?? "", offline: model.offline, fonts: fonts, sequence: event.sequence, messageID: event.messageId)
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
            if let detail = event.detail ?? event.reason {
                DisclosureGroup(event.interruption) {
                    Text(verbatim: detail).foregroundStyle(FlightDeck.muted)
                }
                .font(FlightDeck.TypeScale.secondary)
            } else {
                Text(event.interruption).foregroundStyle(FlightDeck.warning)
            }
        }
    }

    private func reply(_ event: Event, operations: [Event], request: Event?, latest: Bool) -> some View {
        VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
            if operations.isEmpty { RexyWordmark().foregroundStyle(FlightDeck.text) }
            AssistantText(text: event.text ?? "", fonts: fonts, operations: operations,
                          hasReview: request.map { !model.review.linkedEdits(for: $0.sequence).isEmpty } ?? false,
                          sequence: event.sequence, navigation: navigation)
            .id(model.activeChat)
            if let request, let text = request.text, let record = KnowledgeIndex.unpack(text) {
                ForEach(model.sentPages(request.messageId), id: \.row) { page in
                    if record.sources.indices.contains(page.row), page.matches(record.sources[page.row]) {
                        let source = record.sources[page.row]
                        OpenSentPage(citation: page, excerpt: source.text, title: source.name)
                            .help(Text(verbatim: source.collection + " · " + source.text))
                    }
                }
            }
            if let receipt = model.libraryReceipt, let chat = model.activeChat,
               receipt.reply == "\(chat.reference)/\(event.sequence)" {
                OpenFiledPage(receipt: receipt).id(receipt.id)
            }
            HStack(spacing: FlightDeck.Spacing.row) {
                Button { copyText(event) } label: { Image(systemName: "square.on.square") }
                    .disabled(event.text?.isEmpty != false)
                    .buttonStyle(ControlStyle())
                    .accessibilityLabel("Copy response")
                    .help("Copy response. Right-click for Copy Context.")
                if event.text?.isEmpty == false {
                    Button { model.saveReply(event.sequence) } label: { Image(systemName: "bookmark") }
                        .iconControl("Save reply to Library")
                    ReadingButton(sequence: event.sequence)
                }
                if !event.replyMetrics.isEmpty {
                    ViewThatFits(in: .horizontal) {
                        Text(verbatim: event.replyMetrics.joined(separator: "  ·  ")).fixedSize()
                        Text(verbatim: event.replyMetrics.joined(separator: " · ")).fixedSize(horizontal: false, vertical: true)
                    }
                    .font(FlightDeck.TypeScale.caption.monospacedDigit())
                    .help("Output tokens, elapsed time for the turn and output tokens per second during generation. Only available measurements are shown.")
                }
                if latest, let request = model.latestDiscussion {
                    Button { model.review.preparing = request } label: {
                        Label("Prepare changes…", systemImage: "arrow.triangle.branch")
                    }
                    .help(model.review.enabled ? "Prepare changes from this answer…" : "Review the request before switching this chat to Ask before editing")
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

    @ViewBuilder private func copyMessage(_ event: Event) -> some View {
        if event.kind == "assistant", event.text?.isEmpty == false {
            Button("Open in Reading View") { model.readReply(event.sequence) }
            if model.hasProject {
                Button("Save to Project Notes…") {
                    model.noteReply = event.text
                    model.runCommand(.projectNotes)
                }.disabled(!DesktopCommand.projectNotes.info(model).enabled)
            }
        }
        Button("Copy Context") { model.copyContext(event: event.sequence) }
            .help("Copy diagnostics and a reference to this message")
        Button("Copy Message") { copyText(event) }
            .disabled(event.text?.isEmpty != false)
    }
}

private struct ConversationComposer: View {
    @EnvironmentObject private var model: DesktopModel
    @FocusState private var composing: Bool
    @State private var positionedSession: String?
    @State private var restoredSelection: NSRange?

    var body: some View {
        let bytes = model.outgoingText.utf8.count
        let canSend = !model.hasUnresolvedFiles && !model.editingWebNote && !model.disconnected &&
            !model.stopping && !model.knowledgeBlocked && (1...4096).contains(bytes)
        func deliveryButton(_ action: DesktopModel.Delivery, _ title: String, help: String) -> some View {
            let primary = action == model.returnAction
            return Button { model.send(delivery: action) } label: {
                HStack(spacing: FlightDeck.Spacing.tight) {
                    Text(title)
                    if primary { Image(systemName: "return").imageScale(.small).accessibilityHidden(true) }
                }
                .fixedSize()
            }
            .foregroundStyle(primary ? FlightDeck.accent : FlightDeck.muted)
            .help(primary ? help + " (Return)" : help)
            .accessibilityHint(primary ? "Press Return. " + help : help)
            .disabled(!canSend)
        }
        return VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.row) {
                if !model.waiting.isEmpty {
                    WaitingMessages().id(model.activeChat)
                }
                ComposerChips(editingGoal: $model.editingGoal)
                if model.knowledge.chat != nil && model.knowledge.chat == model.activeChat {
                    KnowledgeChip().id(model.activeChat)
                }
                if !model.review.showingDraft {
                    ComposerAttachments()
                        .disabled(model.editingWebNote)
                }
                ConversationField(prompt: model.paused ? "Steer and resume…" :
                                  model.generating ? "Queue a follow-up or steer this request…" :
                                  "Ask Rexy or describe a change…",
                                  text: $model.draft)
                    .focused($composing)
                    .onChange(of: model.draft) { old, new in
                        guard composing, !model.busy, new == old + "@", old.last?.isWhitespace != false,
                              let editor = NSApp.keyWindow?.firstResponder as? NSTextView,
                              editor.string == new, !editor.hasMarkedText() else { return }
                        model.draft = old
                        model.pickingLibrary = true
                    }
                    .onKeyPress(keys: [.return], phases: [.down, .repeat]) { key in
                        guard composing, key.modifiers.intersection([.command, .control, .option]).isEmpty,
                              let editor = NSApp.keyWindow?.firstResponder as? NSTextView,
                              !editor.hasMarkedText() else { return .ignored }
                        if key.modifiers.contains(.shift) {
                            // SwiftUI's vertical field can select the entire draft on Return.
                            editor.insertText("\n", replacementRange: editor.selectedRange())
                            return .handled
                        }
                        if key.phase == .down && canSend && !model.busy, let action = model.returnAction {
                            model.send(delivery: action)
                        }
                        return .handled
                    }
                    .help(model.disconnected ? "Reconnect to send · Shift Return for a new line" :
                          model.generating ? "Return to queue after this reply · Steer to change the current request" :
                          model.paused ? "Return to steer and resume · Resume keeps the draft" :
                          "Return to send · Shift Return for a new line")
                    .task(id: model.sessionID) {
                        await Task.yield()
                        guard !Task.isCancelled, !model.editingWebNote else { return }
                        restoredSelection = model.takeComposerSelection()
                        guard restoredSelection != nil || model.transcript.messages.isEmpty else { return }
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
                        if let range = restoredSelection, NSMaxRange(range) <= length {
                            restoredSelection = nil
                            editor.setSelectedRange(range)
                        } else if length > 0, editor.selectedRange().length == length {
                            editor.setSelectedRange(NSRange(location: length, length: 0))
                        }
                    }
                    .onChange(of: model.composerRequest) {
                        // Restore focus after SwiftUI has re-enabled the field.
                        let session = model.sessionID
                        Task { @MainActor in
                            await Task.yield()
                            guard model.sessionID == session, !model.connecting, !model.showingProviders else { return }
                            if !composing { positionedSession = nil }
                            composing = true
                        }
                    }
                    .lineLimit(2...8)
                    .onPasteCommand(of: [.image]) { _ in model.pasteImage() }
                    .padding(.horizontal, FlightDeck.Spacing.compact).padding(.vertical, FlightDeck.Spacing.compact)
                HStack {
                    ComposerAddMenu(model: model, editingGoal: $model.editingGoal)
                        .frame(width: 24, height: 24)
                    if !model.localDraft { ModelMenu() }
                    Spacer(minLength: 0)
                    if model.generating {
                        if bytes > 0 && !model.stopping {
                            deliveryButton(.steer, "Steer", help: "Correct this request at the next safe step. Completed edits stay in place.")
                            deliveryButton(.later, "Queue", help: "Send after this reply")
                        }
                        Button { model.runCommand(.pause) } label: {
                            Image(systemName: "pause.fill").frame(width: 30, height: 30)
                                .foregroundStyle(FlightDeck.background)
                                .background(FlightDeck.accent, in: Circle())
                        }
                        .help(model.tabs.appWindow.control == nil ? "Pause at the next safe step. Completed edits stay in place." :
                              "Pause the request and end App Window control. Select controls again to restart it.")
                        .accessibilityLabel(model.stopping ? "Pausing request" : "Pause request")
                        .disabled(model.stopping)
                    } else if model.localDraft {
                        Button("Connect to send") { model.setupProvider(for: model.root) }
                            .foregroundStyle(FlightDeck.accent)
                            .keyboardShortcut(.return, modifiers: .command)
                    } else if model.paused {
                        if bytes > 0 {
                            deliveryButton(.steer, "Steer", help: "Send this correction and resume. Completed edits stay in place.")
                        }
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
                        .help(model.disconnected ? "Reconnect before sending" : bytes > 4096 ? "Shorten your message to send" :
                            model.sendHint)
                        .accessibilityLabel(model.options.plan ? "Request plan once" : "Send message")
                    }
                }
                .foregroundStyle(FlightDeck.muted)
            }
            .buttonStyle(.plain)
            .dropDestination(for: URL.self) { urls, _ in model.prepareFiles(urls) }
            .disabled(model.busy)
            .padding(.horizontal, FlightDeck.Spacing.row).padding(.vertical, FlightDeck.Spacing.small)
            .background(LinearGradient(colors: [FlightDeck.composer.opacity(0.8), FlightDeck.composer.opacity(0.64)],
                                       startPoint: .topLeading, endPoint: .bottomTrailing), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.composer))
            .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.composer)
                .strokeBorder(FlightDeck.line.opacity(composing ? 0.85 : 0.44)).allowsHitTesting(false))
            VStack(spacing: 0) {
                HStack {
                    Menu {
                        Section("Move Chat to Project") { ProjectChoices() }
                    } label: {
                        Label(model.projectName, systemImage: "folder").lineLimit(1).truncationMode(.middle)
                    }
                    .frame(maxWidth: model.repository == nil ? 168 : 116, alignment: .leading)
                    .accessibilityLabel(model.projectName)
                    .menuStyle(.borderlessButton).tint(FlightDeck.muted)
                    .help(model.hasProject ? "Move conversation to or from a project" : "This chat has no project file access. Choose a project to move it.")
                    if model.hasProject && !model.localDraft { WorkspaceStatus() }
                    if model.localDraft { Spacer(minLength: 0) }
                    else { RequestUsage() }
                }
                .lineLimit(1)
                if bytes >= 3072 {
                    HStack {
                        Spacer()
                        if bytes > 4096 {
                            Text("\(bytes - 4096) bytes over")
                                .foregroundStyle(FlightDeck.warning)
                                .help("Shorten the message or remove a note before sending.")
                        } else {
                            Text("\(4096 - bytes) bytes left").monospacedDigit()
                        }
                    }
                }
            }
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
            .frame(minHeight: FlightDeck.Spacing.footer)
        }
        .padding(.horizontal, FlightDeck.Spacing.panel)
        .padding(.top, FlightDeck.Spacing.small)
    }
}

// A lazy transcript row can outlive a decision. Read the current state in the
// card itself, even when neither the request nor the proposal ID changed.
private struct DecisionCard: View {
    @EnvironmentObject private var model: DesktopModel
    let request: Int64?
    let editID: Int64

    var body: some View {
        if let edit = model.review.items.first(where: { $0.id == editID }) {
            if model.visibleEditID != edit.id {
                if model.singleReviewLink?.id != edit.id { reviewLink(edit) }
            } else if edit.state != .pending {
                Label {
                    Text(verbatim: "\(model.review.status(edit)) · #\(edit.id) · \(edit.path)")
                        .lineLimit(1).truncationMode(.middle)
                } icon: { Image(systemName: "doc.text") }
                .font(FlightDeck.TypeScale.secondary)
                .foregroundStyle(FlightDeck.muted)
                .accessibilityLabel("Viewing edit #\(edit.id) for \(edit.path), \(model.review.status(edit))")
            }
        }
    }

    private func reviewLink(_ edit: EditSummary) -> some View {
        HStack(spacing: FlightDeck.Spacing.small) {
            Button { model.showEdits(edit) } label: {
                VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                    HStack {
                        Image(systemName: "doc.text")
                        Text("#\(edit.id)").monospacedDigit().foregroundStyle(FlightDeck.muted)
                        Text(edit.path).lineLimit(1).truncationMode(.middle)
                        Spacer(minLength: 0)
                        Text(model.review.status(edit)).foregroundStyle(edit.state.color).fixedSize()
                        Image(systemName: "chevron.right")
                    }
                    if let sample = model.review.alternatives[edit.id] {
                        Text(verbatim: sample).lineLimit(1).truncationMode(.middle)
                            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                            .help(sample)
                    }
                }
                .font(FlightDeck.TypeScale.interface)
                .padding(FlightDeck.Spacing.row)
                .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            }
            .buttonStyle(.plain)
            if edit.state == .applied, request.flatMap({ model.review.requestUndo($0) }) == nil,
               model.review.reversal(of: edit).target.id == model.review.items.first(where: { $0.state == .applied })?.id {
                UndoEditButton(edit: edit)
            }
        }
    }
}

extension View {
    @ViewBuilder
    func trackReading(_ reading: Binding<Bool>) -> some View {
        if #available(macOS 15, *) {
            onScrollPhaseChange { _, phase in
                reading.wrappedValue = phase == .interacting || phase == .decelerating || phase == .tracking
            }
        } else {
            self
        }
    }
}

enum TranscriptPosition {
    // Keep a stable boundary while scrolling. Promoting rows from LazyVStack
    // during the first scroll repeatedly invalidates the document height and
    // moves the reader. Bound the interactive tail by row count and source size.
    static let rowLimit = 96
    static func recentStart(in rows: [ConversationRow], limit: Int) -> Int {
        var bytes = 0
        for index in rows.indices.suffix(limit).reversed() {
            bytes += rows[index].first.text?.utf8.count ?? 0
            if bytes > 65_536 { return index + 1 }
        }
        return max(0, rows.count - limit)
    }

    static func followsLatest(_ following: Bool, previous: CGRect?, frame: CGRect, viewport: CGFloat) -> Bool {
        if frame.maxY <= viewport + 8 { return true }
        // Lazy rows change the estimated height while history and edit cards
        // arrive. A shift during reflow is not evidence of scrolling up.
        guard let previous, previous.size == frame.size else { return following }
        return following && frame.minY <= previous.minY + 0.5
    }
}

private struct ScrollTarget: Equatable {
    let viewport: CGSize
    let contentHeight: CGFloat?
    let location: DesktopModel.MessageLocation?
    let last: Int64?
    let draft: Int?
    let progress: String?
    let reviewing: Bool
}

private struct ChatStart: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var emptyFolder: URL?

    var body: some View {
        VStack(spacing: FlightDeck.Spacing.row) {
            HStack(spacing: FlightDeck.Spacing.row) {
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
                        .buttonStyle(ControlStyle()).foregroundStyle(FlightDeck.muted)
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .padding(.horizontal, FlightDeck.Spacing.panel)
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

    var sequence: Int64? = nil
    var messageID: String? = nil
    @EnvironmentObject private var model: DesktopModel

    static func summary(_ text: String, offline: Bool) -> String? {
        ReviewRequest.caption(text, offline: offline) ?? ComposerOptions.caption(text)
    }

    // Collapse only delimited snapshots. Keep the original text available for
    // inspection, including any notes that follow a multi-paragraph document.
    static func compactFiles(_ message: String) -> String? {
        guard message.contains("\n[End of attachment]") else { return nil }
        var result = [String]()
        var pending = [String]()
        for line in message.components(separatedBy: "\n") {
            if pending.isEmpty {
                if line.hasPrefix("Attached file: "), result.isEmpty || result.last == "" {
                    pending.append(line)
                } else { result.append(line) }
            } else if line == "[End of attachment]" {
                result.append(pending[0])
                pending.removeAll()
            } else if line.hasPrefix("Attached file: ") {
                // Ambiguous boundary in pasted text. Leave it expanded.
                return nil
            } else { pending.append(line) }
        }
        guard pending.isEmpty else { return nil }
        let compact = result.joined(separator: "\n")
        return compact == message ? nil : compact
    }

    /// Keep notes readable without repeating the wire format or a full screen of logs.
    static func compactTerminal(_ message: String) -> String? {
        let prefix = "Terminal output ("
        let suffix = ", data only):"
        guard message.contains(prefix) else { return nil }
        let parts = message.components(separatedBy: "\n\n").map { part -> String in
            guard part.hasPrefix(prefix + "Terminal") else { return part }
            let lines = part.components(separatedBy: "\n")
            guard let header = lines.first, header.hasSuffix(suffix) else { return part }
            let output = lines.dropFirst().prefix { $0.hasPrefix("> ") }
            guard let first = output.first else { return part }
            let tail = lines.dropFirst(1 + output.count)
            guard tail.isEmpty || tail.first?.hasPrefix("Note: ") == true else { return part }
            let label = header.dropFirst(prefix.count).dropLast(suffix.count)
            let sample = first.dropFirst(2)
            let preview = output.count == 1 && sample.count <= 80 ? " · " + sample : ""
            let comment = tail.isEmpty ? "" : "\n" + tail.joined(separator: "\n").dropFirst("Note: ".count)
            return String(label) + preview + comment
        }
        let compact = parts.joined(separator: "\n\n")
        return compact == message ? nil : compact
    }

    var body: some View {
        let record = KnowledgeIndex.unpack(text)
        let knowledge = record?.request
        let compact = Self.compactFiles(knowledge ?? text)
        let terminal = Self.compactTerminal(compact ?? knowledge ?? text)
        let summary = Self.summary(terminal ?? compact ?? knowledge ?? text, offline: offline) ?? terminal ?? compact ?? knowledge
        let first = compact == nil ? nil : sequence.flatMap { SharedExcerpt.parse(text, sequence: $0).first }
        let image = text.hasPrefix("[Image #1]") || text.contains("\n\n[Image #1]")
        VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
            if let summary {
                VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
                    let paragraphs = TranscriptProse.paragraphs(summary)
                    ForEach(paragraphs.indices, id: \.self) { index in
                        Text(verbatim: paragraphs[index])
                    }
                    if let record {
                        KnowledgeSources(sources: record.sources, citations: model.citations(for: messageID),
                                         pages: model.sentPages(messageID))
                    }
                    DisclosureGroup {
                        Text(verbatim: text).font(fonts.code)
                    } label: {
                        Label("Full request", systemImage: record != nil ? "text.alignleft" : terminal != nil ? "terminal" : compact == nil ? "arrow.triangle.branch" : "paperclip")
                            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                    }
                }
            } else {
                Text(verbatim: text)
            }
            if let sequence, first != nil || image {
                Button { model.openChatFiles(first?.id ?? "image-\(sequence)-1") } label: {
                    Label("View attachments", systemImage: "paperclip")
                        .foregroundStyle(FlightDeck.inlineCode).font(FlightDeck.TypeScale.secondary)
                }.buttonStyle(ControlStyle(size: .compact))
            }
        }
        .padding(.vertical, FlightDeck.Spacing.row).padding(.horizontal, 14)
        .background(FlightDeck.panel, in: UnevenRoundedRectangle(
            topLeadingRadius: 17, bottomLeadingRadius: 17, bottomTrailingRadius: 5, topTrailingRadius: 17))
        .padding(.leading, 48)
        .frame(maxWidth: .infinity, alignment: .trailing)
    }
}
