import SwiftUI
import RexyClient

struct ConversationView: View {
    @EnvironmentObject private var model: DesktopModel

    @FocusState private var composing: Bool

    var body: some View {
        VStack(spacing: 0) {
            if model.connecting {
                ProgressView("Opening workspace…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.sessionID == nil {
                welcome
            } else {
                HStack {
                    Text(model.title).font(.headline).lineLimit(1)
                    Spacer()
                    Menu {
                        Button("New Conversation") { model.select(UUID().uuidString) }
                        Button("Copy Conversation") {
                            let text = model.transcript.messages.compactMap(\.text).joined(separator: "\n\n")
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(text, forType: .string)
                        }
                    } label: { Image(systemName: "ellipsis") }
                    .menuStyle(.borderlessButton).tint(FlightDeck.muted).menuIndicator(.hidden).fixedSize()
                    .accessibilityLabel("Conversation actions")
                    Button { model.layout = model.layout == .chat ? .split : .chat } label: {
                        Image(systemName: "sidebar.right")
                    }
                    .buttonStyle(.plain)
                    .help("Toggle workspace")
                }
                .padding(.horizontal, 18)
                .frame(height: FlightDeck.Spacing.header).background(TitleDragArea())
                Hairline()
                transcript
                if model.review.pending > 0 {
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
                composer
            }
        }
        .background(FlightDeck.background)
    }

    private var welcome: some View {
        VStack(spacing: 16) {
            RexyAvatar(scale: 2)
            Text("Rexy Desktop").font(.title.bold())
            Text("Sign in with ChatGPT, use an API key, or try a project offline.")
                .multilineTextAlignment(.center)
                .foregroundStyle(FlightDeck.muted)
            Button { model.setupProvider(for: nil) } label: {
                Label("Connect Provider…", systemImage: "sparkles")
                    .font(.headline)
                    .padding(.horizontal, 15).padding(.vertical, 9)
                    .foregroundStyle(FlightDeck.background)
                    .background(FlightDeck.accent, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            }
            .buttonStyle(.plain)
            Button("Open Project Offline…") { model.chooseProject(offline: true) }
            Button("Use Rexy Configuration…") { model.chooseProject(offline: false) }
            Text("Offline replies use Rexy’s local test provider.")
                .font(.caption)
                .foregroundStyle(FlightDeck.muted)
        }
        .padding(30)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var transcript: some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 26) {
                    if model.transcript.messages.isEmpty {
                        Text(model.offline ? "Send hello to test the local server." : "Ask Rexy about this project.")
                            .foregroundStyle(FlightDeck.muted)
                    }
                    ForEach(ConversationRow.group(model.transcript.messages)) { row in
                        if row.operations.isEmpty { message(row.first) }
                        else { ActivityRow(events: row.operations) }
                    }
                    if let draft = model.transcript.draft {
                        HStack(alignment: .top) {
                            RexyAvatar()
                            Text(verbatim: draft).foregroundStyle(FlightDeck.muted)
                        }
                    }
                    Color.clear.frame(height: 1).id("end")
                }
                .padding(FlightDeck.Spacing.transcript)
                .lineSpacing(4)
                .font(FlightDeck.TypeScale.body)
                .textSelection(.enabled)
            }
            .task(id: ScrollTarget(last: model.transcript.messages.last?.sequence,
                                   draft: model.transcript.draft?.utf8.count,
                                   reviewing: model.review.pending > 0)) {
                await Task.yield()
                if !Task.isCancelled { reader.scrollTo("end", anchor: .bottom) }
            }
        }
    }

    @ViewBuilder
    private func message(_ event: Event) -> some View {
        switch event.kind {
        case "user":
            Group {
                if model.offline, let text = event.text, let summary = ReviewRequest.offlineCaption(text) {
                    VStack(alignment: .leading, spacing: 8) {
                        Label("CSS proposal", systemImage: "arrow.triangle.branch")
                            .font(.caption.bold()).foregroundStyle(FlightDeck.accent)
                        Text(verbatim: summary)
                        DisclosureGroup("Full request") {
                            Text(verbatim: text).font(.callout.monospaced())
                        }
                    }
                } else {
                    Text(verbatim: event.text ?? "")
                }
            }
                .padding(.vertical, 12).padding(.horizontal, 16)
                .background(FlightDeck.panel, in: UnevenRoundedRectangle(
                    topLeadingRadius: 14, bottomLeadingRadius: 14,
                    bottomTrailingRadius: 4, topTrailingRadius: 14))
                .padding(.leading, 32)
                .frame(maxWidth: .infinity, alignment: .trailing)
                .contextMenu { copyMessage(event) }
                .task(id: model.review.items.map(\.id)) { await model.linkEdits(event) }
            ForEach(model.review.items.filter { model.review.sources[$0.id] == event.sequence }) { edit in
                Button { model.showEdits(edit) } label: {
                    HStack {
                        Image(systemName: "doc.text")
                        Text(edit.path).lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Text(edit.state.label).foregroundStyle(edit.state.color)
                        Image(systemName: "chevron.right")
                    }
                    .padding(10)
                    .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                }
                .buttonStyle(.plain)
            }
        case "assistant":
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    RexyAvatar()
                    Text("Rexy")
                }
                .font(.headline)
                .foregroundStyle(FlightDeck.text)
                AssistantText(text: event.text ?? "")
                ResponseActions(event: event, session: model.sessionID ?? "")
            }
            .contextMenu { copyMessage(event) }
        default:
            Text(event.detail ?? event.reason ?? "Session paused")
                .foregroundStyle(FlightDeck.warning)
        }
    }

    private func copyMessage(_ event: Event) -> some View {
        Button("Copy Message") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(event.text ?? "", forType: .string)
        }
        .disabled(event.text?.isEmpty != false)
    }

    private var composer: some View {
        let bytes = model.message.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count
        let canSend = (1...4096).contains(bytes)
        return VStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 10) {
                if !model.annotations.isEmpty {
                    if model.annotations.count == 1, let pin = model.annotations.first {
                        HStack(spacing: 8) {
                            Button { model.editor = pin } label: {
                                Label(pin.note.isEmpty ? pin.label : pin.note, systemImage: "viewfinder")
                                    .lineLimit(1)
                            }
                            .help(pin.text)
                            Button { model.remove(pin) } label: { Image(systemName: "xmark") }
                                .accessibilityLabel("Remove annotation")
                                .help("Remove annotation")
                        }
                        .padding(.horizontal, 8).padding(.vertical, 5)
                        .foregroundStyle(FlightDeck.accent)
                        .background(FlightDeck.accent.opacity(0.08), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                        .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact).strokeBorder(FlightDeck.accent.opacity(0.38))
                            .allowsHitTesting(false))
                    } else {
                        HStack {
                            Menu {
                                ForEach(Array(model.annotations.enumerated()), id: \.element.id) { index, pin in
                                    Button("\(index + 1) · \(String((pin.note.isEmpty ? pin.label : pin.note).prefix(70)))") {
                                        model.editor = pin
                                    }
                                }
                            } label: {
                                Label("\(model.annotations.count) attached notes", systemImage: "viewfinder")
                            }
                            .menuStyle(.borderlessButton).tint(FlightDeck.muted).fixedSize()
                            Spacer()
                            Button("Review all") { model.showNotes() }
                        }
                        .foregroundStyle(FlightDeck.accent)
                    }
                }
                TextField("Message", text: $model.draft,
                          prompt: Text("Ask Rexy or describe a change…").foregroundColor(FlightDeck.muted.opacity(0.85)),
                          axis: .vertical)
                    .focused($composing)
                    .onChange(of: model.composerRequest) { composing = true }
                    .lineLimit(2...7)
                    .textFieldStyle(.plain)
                    .font(FlightDeck.TypeScale.body)
                HStack {
                    Menu {
                        Button("New Browser Tab") { model.newBrowser() }
                        Button("Open App Window") {
                            model.revealWorkspace()
                            model.tabs.show(.app)
                        }
                        Button("Review Annotations") {
                            model.showNotes()
                        }
                    } label: { Image(systemName: "plus") }
                    .menuStyle(.borderlessButton).tint(FlightDeck.muted).menuIndicator(.hidden).fixedSize()
                    ModelMenu()
                    Spacer()
                    Button { model.send() } label: {
                        if model.sending {
                            ProgressView().controlSize(.small).frame(width: 28, height: 28)
                                .accessibilityLabel("Sending")
                        } else {
                            Image(systemName: "paperplane")
                                .rotationEffect(.degrees(45))
                                .font(.system(size: 15, weight: .medium))
                                .foregroundStyle(FlightDeck.background)
                                .frame(width: 30, height: 30)
                                .background(canSend ? FlightDeck.accent : FlightDeck.muted, in: Circle())
                        }
                    }
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(!canSend || model.sending)
                    .help(bytes > 4096 ? "Shorten your message to send" : "Send message (⌘ Return)")
                    .accessibilityLabel("Send message")
                }
                .foregroundStyle(FlightDeck.muted)
            }
            .buttonStyle(.plain)
            .disabled(model.busy)
            .padding(FlightDeck.Spacing.panel)
            .background(FlightDeck.composer.opacity(0.72), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.composer))
            .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.composer)
                .strokeBorder(FlightDeck.line.opacity(composing ? 0.85 : 0.44)).allowsHitTesting(false))
            HStack {
                Label(model.review.enabled ? "Review" : "Plan", systemImage: "shield")
                if !model.annotations.isEmpty {
                    Button("Propose changes…") { model.proposing = true }
                        .buttonStyle(.plain)
                        .foregroundStyle(FlightDeck.accent)
                        .disabled(model.busy)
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
        }
        .padding(FlightDeck.Spacing.panel)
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
        if events.allSatisfy({ $0.name == "workspace.read" }) {
            return events.count == 1 ? "Read a file" : "Read files · \(events.count) calls"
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

private struct ResponseActions: View {
    let event: Event
    let session: String
    @State private var vote = 0
    private var key: String { "feedback.\(session).\(event.id)" }

    var body: some View {
        HStack(spacing: 14) {
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(event.text ?? "", forType: .string)
            } label: { Image(systemName: "square.on.square") }.help("Copy response")
            ForEach([1,-1], id: \.self) { value in
                Button {
                    vote = vote == value ? 0 : value
                    UserDefaults.standard.set(vote, forKey: key)
                } label: {
                    Image(systemName: (value == 1 ? "hand.thumbsup" : "hand.thumbsdown") + (vote == value ? ".fill" : ""))
                }
                .help(value == 1 ? "Mark helpful on this Mac" : "Mark unhelpful on this Mac")
                .accessibilityAddTraits(vote == value ? .isSelected : [])
            }
        }
        .task(id: key) { vote = UserDefaults.standard.integer(forKey: key) }
        .font(.callout).buttonStyle(.plain).foregroundStyle(FlightDeck.muted)
    }
}
