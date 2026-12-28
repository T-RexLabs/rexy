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
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    Button { model.layout = model.layout == .chat ? .split : .chat } label: {
                        Image(systemName: "sidebar.right")
                    }
                    .buttonStyle(.plain)
                    .help("Toggle workspace")
                }
                .padding(.horizontal, 18)
                .frame(height: 52)
                Divider()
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
                        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 10))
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
            RexyMark().fill(style: FillStyle(eoFill: true)).frame(width: 52, height: 48)
                .foregroundStyle(FlightDeck.accent)
            Text("Rexy Desktop").font(.title.bold())
            Text("Open a folder to start a conversation. Try a local page in the browser alongside it.")
                .multilineTextAlignment(.center)
                .foregroundStyle(FlightDeck.muted)
            Button("Open Project Offline…") { model.chooseProject(offline: true) }
                .buttonStyle(.borderedProminent)
                .foregroundStyle(FlightDeck.background)
            Button("Use Configured Provider…") { model.chooseProject(offline: false) }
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
                LazyVStack(alignment: .leading, spacing: 20) {
                    if model.transcript.messages.isEmpty {
                        Text(model.offline ? "Send hello to test the local server." : "Ask Rexy about this project.")
                            .foregroundStyle(FlightDeck.muted)
                    }
                    ForEach(model.transcript.messages) { event in
                        message(event)
                    }
                    if let draft = model.transcript.draft {
                        Text(draft).foregroundStyle(FlightDeck.muted)
                    }
                    Color.clear.frame(height: 1).id("end")
                }
                .padding(20)
                .font(.system(size: 15))
                .textSelection(.enabled)
            }
            .onChange(of: model.transcript.messages.last?.sequence) {
                reader.scrollTo("end", anchor: .bottom)
            }
        }
    }

    @ViewBuilder
    private func message(_ event: Event) -> some View {
        switch event.kind {
        case "user":
            Text(event.text ?? "")
                .padding(13)
                .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 15))
                .padding(.leading, 32)
                .frame(maxWidth: .infinity, alignment: .trailing)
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
                    .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 8))
                }
                .buttonStyle(.plain)
            }
        case "assistant":
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    RexyMark().fill(style: FillStyle(eoFill: true)).frame(width: 24, height: 22)
                    Text("Rexy")
                }
                .font(.headline)
                .foregroundStyle(FlightDeck.accent)
                Text(event.text ?? "")
            }
        case "tool":
            Label(event.name ?? "Tool", systemImage: "wrench")
                .foregroundStyle(FlightDeck.working)
        default:
            Text(event.detail ?? event.reason ?? "Session paused")
                .foregroundStyle(FlightDeck.warning)
        }
    }

    private var composer: some View {
        VStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 10) {
                if !model.annotations.isEmpty {
                    ScrollView(.horizontal) {
                        HStack(spacing: 6) {
                            ForEach(Array(model.annotations.enumerated()), id: \.element.id) { index, pin in
                                HStack(spacing: 6) {
                                    Button {
                                        model.editor = pin
                                    } label: {
                                        Text("\(index + 1) · \(pin.note.isEmpty ? pin.label : pin.note)")
                                            .lineLimit(1).frame(maxWidth: 170)
                                    }
                                    .help(pin.text)
                                    Button { model.remove(pin) } label: { Image(systemName: "xmark") }
                                        .help("Remove annotation")
                                }
                                .foregroundStyle(FlightDeck.accent)
                                .padding(7)
                                .background(FlightDeck.accent.opacity(0.1), in: RoundedRectangle(cornerRadius: 7))
                            }
                        }
                    }
                    .scrollIndicators(.hidden)
                    .fixedSize(horizontal: false, vertical: true)
                }
                TextField("Ask Rexy or describe a change…", text: $model.draft, axis: .vertical)
                    .focused($composing)
                    .onChange(of: model.composerRequest) { composing = true }
                    .lineLimit(2...7)
                    .textFieldStyle(.plain)
                    .font(.system(size: 15))
                HStack {
                    Menu {
                        Button("New Browser Tab") { model.newBrowser() }
                        Button("Inspect Mac Control") {
                            model.revealWorkspace()
                            model.tabs.show(.app)
                        }
                        Button("Review Annotations") {
                            model.revealWorkspace()
                            model.tabs.show(.changes)
                        }
                    } label: { Image(systemName: "plus") }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    Label(model.offline ? "Offline" : "Configured provider", systemImage: "cpu")
                    Spacer()
                    Button { model.send() } label: {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: 28))
                            .foregroundStyle(FlightDeck.accent)
                    }
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(!model.canSend)
                    .help("Send message (⌘ Return)")
                }
                .foregroundStyle(FlightDeck.muted)
            }
            .buttonStyle(.plain)
            .disabled(model.sending || model.review.deciding)
            .padding(14)
            .background(FlightDeck.composer, in: RoundedRectangle(cornerRadius: 16))
            HStack {
                Label(model.review.enabled ? "Review" : "Plan", systemImage: "shield")
                if !model.annotations.isEmpty {
                    Button("Propose changes…") { model.proposing = true }
                        .buttonStyle(.plain)
                        .foregroundStyle(FlightDeck.accent)
                        .disabled(model.sending || model.review.deciding)
                }
                Spacer()
                Text("\(model.message.utf8.count) / 4096 bytes")
                    .foregroundStyle(model.message.utf8.count > 4096 ? FlightDeck.warning : FlightDeck.muted)
            }
            .font(.caption)
            .foregroundStyle(FlightDeck.muted)
        }
        .padding(16)
    }
}

private struct RexyMark: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        let outline = [(9,2),(22,2),(22,4),(25,4),(25,13),(21,13),(21,11),(19,11),
                       (19,13),(16,13),(16,11),(14,11),(14,15),(23,15),(23,17),(12,17),
                       (12,20),(8,20),(8,23),(3,23),(3,20),(1,20),(1,9),(4,9),(4,6),(9,6)]
        path.addLines(outline.map { CGPoint(x: $0.0, y: $0.1) })
        path.closeSubpath()
        path.addRect(CGRect(x: 12, y: 5, width: 3, height: 3))
        path.addRect(CGRect(x: 21, y: 6, width: 2, height: 2))
        return path.applying(CGAffineTransform(scaleX: rect.width / 26, y: rect.height / 24))
    }
}
