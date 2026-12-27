import SwiftUI
import RexyClient

struct ConversationView: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        VStack(spacing: 0) {
            if model.connecting {
                ProgressView("Opening workspace…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.sessionID == nil {
                welcome
            } else {
                Text(model.title)
                    .font(.headline)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding()
                Divider()
                transcript
                composer
            }
        }
        .background(FlightDeck.background)
    }

    private var welcome: some View {
        VStack(spacing: 16) {
            Image(systemName: "command.square.fill")
                .font(.system(size: 48))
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
        case "assistant":
            VStack(alignment: .leading, spacing: 8) {
                Label("Rexy", systemImage: "command.square.fill")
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
                if let attachment = model.attachment {
                    HStack {
                        Text(attachment).font(.caption.monospaced()).textSelection(.enabled)
                        Spacer()
                        Button { model.attachment = nil } label: {
                            Image(systemName: "xmark.circle")
                        }.help("Remove annotation")
                    }
                    .foregroundStyle(FlightDeck.accent)
                }
                TextField("Ask Rexy or describe a change…", text: $model.draft, axis: .vertical)
                    .lineLimit(2...7)
                    .textFieldStyle(.plain)
                    .font(.system(size: 15))
                HStack {
                    Label(model.offline ? "Offline" : "Configured provider", systemImage: "cpu")
                    Spacer()
                    Button { model.send() } label: {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: 28))
                            .foregroundStyle(FlightDeck.accent)
                    }
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(model.message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .help("Send message (⌘ Return)")
                }
                .foregroundStyle(FlightDeck.muted)
            }
            .buttonStyle(.plain)
            .disabled(model.sending)
            .padding(14)
            .background(FlightDeck.composer, in: RoundedRectangle(cornerRadius: 16))
            HStack {
                Label("Plan", systemImage: "shield")
                Spacer()
                Text("\(model.message.utf8.count) / 4096 bytes")
            }
            .font(.caption)
            .foregroundStyle(FlightDeck.muted)
        }
        .padding(16)
    }
}
