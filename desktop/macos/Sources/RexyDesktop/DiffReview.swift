import AppKit
import RexyClient
import SwiftUI

struct DiffReview: View {
    @EnvironmentObject private var model: DesktopModel
    let review: ReviewModel

    var body: some View {
        VStack(spacing: 0) {
            if review.waiting != nil {
                HStack {
                    if !model.paused && !model.disconnected { ProgressView().controlSize(.small) }
                    let activity = model.layout == .workspace ? model.progress : nil
                    Text(model.disconnected ? "Disconnected" : model.paused ? "Request paused" :
                         model.stopping ? "Pausing…" : activity ?? "Preparing a proposal for review…")
                    Spacer()
                    if model.layout == .workspace {
                        Button("Show chat") { model.revealConversation() }
                        if model.paused {
                            Button("Resume") { model.resumeGeneration() }
                        } else if model.generating {
                            Button("Stop") { model.stopGeneration() }
                                .accessibilityLabel("Stop generation")
                                .disabled(model.stopping)
                        }
                    }
                }
                .padding(12)
                .foregroundStyle(FlightDeck.working)
            } else if let response = review.responseWithoutEdit {
                HStack {
                    Label(response.kind == "assistant" ? "Rexy replied without a new proposal" : "Request interrupted",
                          systemImage: "bubble.left")
                    Spacer()
                    Button("View in chat") {
                        guard let session = model.sessionID, let root = model.root else { return }
                        model.messageLocation = .init(session: session, sequence: response.sequence, project: root.path)
                        model.revealConversation()
                    }
                }
                .padding(12)
            }
            if review.items.isEmpty && (review.waiting != nil || review.responseWithoutEdit != nil) {
                Spacer()
            } else if review.items.isEmpty {
                ContentUnavailableView {
                    Label("No edits yet", systemImage: "arrow.triangle.branch")
                } description: {
                    Text("See file changes and review pending proposals here.")
                } actions: {
                    proposalStart
                }
            } else {
                if let current = review.current {
                    details(current)
                    Divider()
                    if review.loading {
                        ProgressView("Loading saved diff…")
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else if let diff = review.diff {
                        DiffContent(diff: diff, edit: current, review: review).id(current.id)
                    } else {
                        Spacer()
                    }
                    Divider()
                    footer(current)
                } else {
                    editMenu(nil).padding()
                    Spacer()
                }
            }
        }
    }

    @ViewBuilder private var proposalStart: some View {
        if model.disconnected {
            Button("Reconnect") { model.reconnect() }
        } else if model.paused {
            Button("Resume") { model.resumeGeneration() }
        } else if model.generating {
            Text(model.progress ?? "Waiting for a response")
        } else if !model.hasProject {
            Menu("Move Chat to Project") { ProjectChoices() }.fixedSize()
        } else if model.localDraft {
            Button("Connect provider…") { model.setupProvider(for: model.root) }
        } else if model.review.access != .editFiles && !model.annotations.isEmpty {
            if let issue = model.proposalIssue {
                Text(issue)
                Button("Review notes") { model.showNotes() }
            } else {
                Button(model.proposalAction) { model.requestProposal() }
            }
        } else if let request = model.latestDiscussion {
            Button("Prepare changes from last answer…") { model.review.preparing = request }
        } else {
            if model.offline {
                Text("Drag a page element and attach the move to try an offline proposal.")
            } else {
                Text("Discuss a change in chat or attach a selection.")
            }
            Button("Go to chat") {
                model.revealConversation()
                model.composerRequest = UUID()
            }
        }
    }

    private func editMenu(_ current: EditSummary?) -> some View {
        Menu {
            ForEach(review.items) { edit in
                Button {
                    model.showEdits(edit)
                } label: {
                    let sample = review.alternatives[edit.id].map { " · \($0)" } ?? ""
                    let label = "#\(edit.id) · \(edit.path) · \(review.status(edit))\(sample)"
                    if edit.id == current?.id {
                        Label(label, systemImage: "checkmark")
                    } else {
                        Text(verbatim: label)
                    }
                }
            }
        } label: {
            Text(current.map { "#\($0.id)" } ?? "Choose edit")
                .monospacedDigit()
        }
        .menuStyle(.borderlessButton).fixedSize()
        .disabled(review.deciding)
        .accessibilityLabel("Choose edit")
        .accessibilityValue(current.map { "#\($0.id)" } ?? "")
        .help("Switch between \(review.items.count) edits")
    }

    private func details(_ edit: EditSummary) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                if review.items.count > 1 {
                    editMenu(edit)
                } else {
                    Text("#\(edit.id)").monospacedDigit().foregroundStyle(FlightDeck.muted)
                }
                let file = Label { Text(verbatim: edit.path).lineLimit(1).truncationMode(.middle) } icon: {
                    Image(systemName: "doc.text")
                }.font(FlightDeck.TypeScale.label)
                if let root = model.root, WorkspaceReference.file(edit.path, root: root) != nil {
                    Button { model.openSource(edit.path, at: nil) } label: {
                        HStack(spacing: 5) {
                            file
                            Image(systemName: "arrow.up.right").font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                        }
                    }
                    .buttonStyle(.plain)
                    .help("Open the current project file")
                    .accessibilityLabel("Open source file \(edit.path)")
                } else {
                    file.help(edit.path)
                }
                Spacer(minLength: 0)
                Text(review.status(edit)).foregroundStyle(edit.state.color).fixedSize()
                if let diff = review.diff {
                    Text("+\(diff.additions)").foregroundStyle(FlightDeck.success)
                    Text("−\(diff.deletions)").foregroundStyle(FlightDeck.error)
                }
                editDetails(edit)
            }
            if let ids = edit.undoEdits {
                Text("Reverses \(ids.count) edits from one request").foregroundStyle(FlightDeck.muted)
            } else if let original = edit.undoOf {
                Text("Reverses edit #\(original)").foregroundStyle(FlightDeck.muted)
            }
            if let source = review.sources[edit.id],
               let event = model.transcript.messages.first(where: { $0.sequence == source }) {
                let original = event.text ?? ""
                let caption = ReviewRequest.caption(original, offline: model.offline)
                let summary = (caption ?? ReviewRequest.chatCaption(original) ?? original).components(separatedBy: "\n\n").joined(separator: " · ")
                Text(verbatim: summary).lineLimit(2)
                    .foregroundStyle(FlightDeck.muted).help(summary)
            }
            if let warning = review.warning(edit) {
                HStack {
                    Text(warning)
                        .foregroundStyle(FlightDeck.warning)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Recheck") { model.showEdits(edit) }
                        .disabled(review.loading || model.busy || model.disconnected)
                }
            } else if edit.state == .stale && edit.detail == nil {
                Text("The file changed after this proposal. Request a fresh diff before applying.")
                    .foregroundStyle(FlightDeck.warning)
            } else if edit.state == .interrupted {
                Text("Check the working files before continuing. Some changes may already be present.")
                    .foregroundStyle(FlightDeck.warning)
            }
            if let detail = edit.detail { Text(detail).lineLimit(3).help(detail) }
        }
        .padding(12)
    }

    private func footer(_ edit: EditSummary) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let issue = review.issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            }
            ViewThatFits(in: .horizontal) {
                HStack {
                    nextPending
                    Spacer(minLength: 0)
                    decisionActions(edit)
                }.fixedSize(horizontal: false, vertical: true)
                VStack(alignment: .trailing, spacing: 8) {
                    nextPending
                    decisionActions(edit)
                }.frame(maxWidth: .infinity, alignment: .trailing)
            }
            .disabled(model.sending || model.connecting)
        }
        .padding(12)
        .task(id: edit) {
            if edit.state == .applied || edit.state == .rejected { await model.linkPreview(for: edit) }
        }
    }

    private func editDetails(_ edit: EditSummary) -> some View {
        Menu {
            Text(edit.digest)
            Button("Copy Full Digest") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(edit.digest, forType: .string)
            }
        } label: { Label("Edit details", systemImage: "info.circle").labelStyle(.iconOnly) }
        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
        .accessibilityLabel("Edit details")
        .help("Show edit digest")
    }

    @ViewBuilder private var nextPending: some View {
        if !model.disconnected, !review.deciding, review.issue == nil, let next = review.nextPending {
            Button("Next pending") { model.showEdits(next) }
                .disabled(review.loading)
                .help("Review #\(next.id) · \(next.path)")
        }
    }

    private func decisionActions(_ edit: EditSummary) -> some View {
        HStack {
            if model.disconnected {
                Button("Reconnect") { model.reconnect() }
            } else if review.deciding {
                ProgressView().controlSize(.small)
            } else if review.issue != nil {
                Button("Reload diff") { model.showEdits(edit) }
            } else {
                if edit.state == .applied {
                    previewAction(edit)
                    UndoEditButton(edit: edit)
                }
                if review.access == .editFiles && edit.state != .pending && model.layout == .workspace {
                    Button("Continue in chat") {
                        model.revealConversation()
                        model.composerRequest = UUID()
                    }
                } else if !model.offline && review.access == .review && edit.state.canRevise {
                    let issue = model.revisionIssue(for: edit)
                    Button("Request revision…") { review.revision = edit }
                        .disabled(issue != nil || model.busy || model.generating || model.paused)
                        .help(issue ?? "Request a new diff for separate approval. This decision stays in history.")
                }
                if review.access == .readOnly && edit.state == .pending {
                    Text("Read only").help("Change file access in chat to apply this proposal.")
                }
                if let snapshot = review.displayed, review.canDecide(snapshot, approve: false) {
                    Button("Reject") {
                        Task { await model.decide(snapshot, approve: false) }
                    }
                    .disabled(review.waiting != nil || model.busy || model.generating)
                }
                if let snapshot = review.displayed, review.canDecide(snapshot) {
                    Button("Apply #\(edit.id)") {
                        Task { await model.decide(snapshot, approve: true) }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(review.waiting != nil || model.busy || model.generating)
                    .help("Apply the entire displayed proposal to the project")
                    .accessibilityLabel("Approve and apply #\(edit.id) to \(edit.path)")
                }
            }
        }
    }

    @ViewBuilder private func previewAction(_ edit: EditSummary) -> some View {
        if let source = model.previewTab(for: edit), case .browser(let browser) = source.content {
            Button(browser.canReloadPreview ? "Reload preview" : "Open preview tab") {
                guard model.previewTab(for: edit)?.id == source.id else { return }
                model.tabs.reloadPreview(source.id)
            }
            .help(source.location)
        } else if let tab = model.tabs.onlyBrowserTab, case .browser(let browser) = tab.content {
            let reload = browser.canReloadPreview
            let page = browser.webView.url
            Button {
                guard model.tabs.onlyBrowserTab?.id == tab.id,
                      page == browser.webView.url, reload == browser.canReloadPreview else { return }
                model.tabs.reloadPreview(tab.id)
            } label: {
                Text(reload ? "Reload \(tab.location)" : "Open browser tab")
                    .lineLimit(1).truncationMode(.middle).frame(maxWidth: 168)
            }
            .help(reload ? "Reload the only open page · \(tab.title)" : "Open the browser without submitting its address")
        } else if model.tabs.browserTabs.isEmpty {
            Button("New Browser Tab") { model.newBrowser() }
        } else {
            Menu("Choose preview…") {
                ForEach(Array(model.tabs.browserTabs.enumerated()), id: \.element.id) { index, tab in
                    if case .browser(let browser) = tab.content {
                        let action = browser.canReloadPreview ? "Reload" : "Open tab"
                        let title = tab.location == tab.title ? tab.title : tab.title + " · " + tab.location
                        Button("\(action) \(index + 1) · \(title)") { model.tabs.reloadPreview(tab.id) }
                    }
                }
                Divider()
                Button("New Browser Tab") { model.newBrowser() }
            }
            .fixedSize()
            .help("Choose the browser tab to open or reload")
        }
    }
}

extension EditState {
    var color: Color {
        switch self {
        case .pending: FlightDeck.accent
        case .applying: FlightDeck.working
        case .applied: FlightDeck.success
        case .rejected: FlightDeck.muted
        case .stale: FlightDeck.warning
        case .interrupted: FlightDeck.error
        }
    }
}

private struct DiffContent: View {
    let diff: UnifiedDiff
    let edit: EditSummary
    @EnvironmentObject private var model: DesktopModel
    @Bindable var review: ReviewModel
    @State private var pairs: [DiffPair]?
    @State private var syntax: Syntax?
    @State private var hunk = 0
    @State private var hoveredLine: Int?
    @FocusState private var focusedComment: String?
    @AppStorage("desktop.wrapDiff") private var wrap = true

    var body: some View {
        ScrollViewReader { reader in
            VStack(spacing: 0) {
                HStack {
                    Picker("Diff layout", selection: $review.split) {
                        Text("Unified").tag(false)
                        Text("Split").tag(true)
                    }
                    .labelsHidden().pickerStyle(.segmented).fixedSize().disabled(pairs == nil)
                    Spacer()
                    if !review.split {
                        Button { wrap.toggle() } label: {
                            Label("Wrap lines", systemImage: "arrow.turn.down.left")
                                .foregroundStyle(wrap ? FlightDeck.accent : FlightDeck.muted)
                                .padding(.horizontal, 8).padding(.vertical, 4)
                                .background(wrap ? FlightDeck.accent.opacity(0.10) : .clear,
                                            in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                        }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(wrap ? .isSelected : [])
                            .help("Wrap long lines in the unified diff")
                    }
                    if diff.hunks.count > 1 {
                        Text("Change \(hunk + 1) of \(diff.hunks.count)").monospacedDigit()
                        Button { hunk -= 1 } label: { Image(systemName: "chevron.up") }
                            .disabled(hunk == 0).help("Previous change")
                        Button { hunk += 1 } label: { Image(systemName: "chevron.down") }
                            .disabled(hunk + 1 >= diff.hunks.count).help("Next change")
                    }
                }
                .padding(8)
                .onChange(of: hunk) {
                        if diff.hunks.indices.contains(hunk) {
                            reader.scrollTo(diff.hunks[hunk], anchor: .topLeading)
                        }
                    }
                if review.split, let pairs { comparison(pairs) } else { lines }
            }
            .onChange(of: pairs != nil, initial: true) {
                guard let line = review.focusLine else { return }
                let pair = pairs?.first { $0.before?.id == line || $0.after?.id == line }
                reader.scrollTo(review.split ? pair?.id ?? line : line, anchor: .center)
            }
        }
        .task {
            let raw = diff.lines
            let aligned = await Task.detached(priority: .userInitiated) { DiffPair.align(raw) }.value
            guard !Task.isCancelled else { return }
            pairs = aligned
            let ext = URL(fileURLWithPath: edit.path).pathExtension.lowercased()
            let parsed = await Syntax.parseDiff(diff, extension: ext, binary: CodeLine.helper)
            if !Task.isCancelled { syntax = parsed }
        }
    }

    private var lines: some View {
        GeometryReader { proxy in
            ScrollView(wrap ? .vertical : [.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(diff.lines) { line in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            comment(line)
                            number(line.old)
                            number(line.new)
                            let rendered = visible(line.text)
                            CodeLine(line: rendered, tokens: rendered == line.text ? syntax?.lines[line.id] : nil)
                                .fixedSize(horizontal: !wrap, vertical: true)
                                .foregroundStyle(foreground(line.style))
                        }
                        .padding(.vertical, 3)
                        .padding(.trailing, 10)
                        .frame(minWidth: proxy.size.width, maxWidth: wrap ? proxy.size.width : nil, alignment: .leading)
                        .background(background(line.style))
                        .onHover { hover(line.id, inside: $0) }
                        .id(line.id)
                    }
                }
                .font(FlightDeck.TypeScale.code)
            }
            .defaultScrollAnchor(.topLeading)
        }
        .background(FlightDeck.background)
    }

    private var afterLabel: String { review.current?.state == .applied ? "Applied" : "Proposed" }

    private func comparison(_ pairs: [DiffPair]) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Text("Before").frame(maxWidth: .infinity)
                Text(afterLabel).frame(maxWidth: .infinity)
            }.font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted).padding(.bottom, 6)
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(pairs) { pair in
                        HStack(alignment: .top, spacing: 0) {
                            cell(pair.before, after: false)
                            cell(pair.after, after: true)
                        }.id(pair.id)
                    }
                }
                .font(FlightDeck.TypeScale.code)
            }
        }
        .background(FlightDeck.background)
    }

    private func cell(_ line: DiffLine?, after: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 3) {
            if let line {
                comment(line, before: !after)
                number(after ? line.new : line.old)
                let rendered = visible(line.text)
                CodeLine(line: rendered, tokens: rendered == line.text ? syntax?.lines[line.id] : nil)
                    .foregroundStyle(foreground(line.style))
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                Color.clear.frame(height: 1)
            }
        }
        .padding(.vertical, 3)
        .padding(.trailing, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(line.map { background($0.style) } ?? .clear)
        .onHover { if let line { hover(line.id, inside: $0) } }
    }

    private func hover(_ id: Int, inside: Bool) {
        if inside { hoveredLine = id }
        else if hoveredLine == id { hoveredLine = nil }
    }

    @ViewBuilder private func comment(_ line: DiffLine, before: Bool = false) -> some View {
        if let n = before ? line.old : line.new ?? line.old {
            let side = before || line.new == nil ? "Before" : afterLabel
            let location = "\(side) L\(n)"
            // A comment attached before approval still belongs to this same diff.
            let saved = model.annotations.first { note in
                guard let target = note.reviewLine else { return false }
                return target.belongs(to: edit) && target.lineID == line.id && target.before == (side == "Before")
            }
            let key = "\(line.id)-\(side)"
            let show = saved != nil || hoveredLine == line.id || focusedComment == key || review.focusLine == line.id
            Button {
                model.editor = saved ?? Annotation(tabID: model.tabs.active.id, edit: edit, line: line,
                                                   location: location, excerpt: visible(line.text))
            } label: {
                Image(systemName: saved == nil ? "plus.bubble" : "bubble.left.fill")
                    .foregroundStyle(saved == nil ? FlightDeck.muted : FlightDeck.accent)
                    .background(review.focusLine == line.id ? FlightDeck.active : .clear)
                    .opacity(show ? 1 : 0)
                    .frame(width: 22, height: 18).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .focused($focusedComment, equals: key)
            .help(saved?.note ?? "Comment on \(location)")
            .accessibilityLabel("Comment on \(location)")
        } else {
            Color.clear.frame(width: 22, height: 1)
        }
    }

    // Render control characters explicitly so a bidi override cannot reverse the visible code.
    private func visible(_ text: String) -> String {
        var result = ""
        for scalar in text.unicodeScalars {
            switch scalar.value {
            case 9: result += "    "
            case 0...31, 127...159, 0x061C, 0x200B...0x200F, 0x2028...0x202E, 0x2066...0x2069:
                result += "⟨U+\(String(scalar.value, radix: 16, uppercase: true))⟩"
            default: result.unicodeScalars.append(scalar)
            }
        }
        return result
    }

    private func number(_ number: Int?) -> some View {
        Text(number.map { String($0) } ?? "").frame(width: 39, alignment: .trailing)
            .foregroundStyle(FlightDeck.line)
    }

    private func foreground(_ style: DiffLine.Style) -> Color {
        switch style {
        case .added: FlightDeck.success
        case .removed: FlightDeck.error
        case .hunk: FlightDeck.working
        case .file: FlightDeck.emphasis
        case .context: FlightDeck.text
        }
    }

    private func background(_ style: DiffLine.Style) -> Color {
        switch style {
        case .added: FlightDeck.addedBackground
        case .removed: FlightDeck.removedBackground
        case .file, .hunk: FlightDeck.panel
        case .context: .clear
        }
    }
}
