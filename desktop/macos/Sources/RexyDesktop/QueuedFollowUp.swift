import RexyClient
import SwiftUI

struct WaitingMessages: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var editing: Workspace.WaitingMessage?

    var body: some View {
        Group {
            if model.waiting.count > 3 {
                ScrollView { messages }.frame(height: 72)
            } else {
                messages
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .foregroundStyle(FlightDeck.muted)
        .buttonStyle(.plain)
        .disabled(model.busy || model.disconnected)
        .sheet(item: $editing, onDismiss: { model.composerRequest = UUID() }) { item in
            WaitingEditor(item: item, text: item.text)
        }
    }

    private var messages: some View {
        VStack(spacing: 5) {
            ForEach(model.waiting) { item in
                HStack(spacing: FlightDeck.Spacing.small) {
                    Text(item.deferred == true ? "After this reply" : model.paused ? "On resume" : "Sending")
                        .foregroundStyle(FlightDeck.muted)
                        .lineLimit(1).fixedSize()
                    Text(verbatim: item.text).lineLimit(1).help(item.text)
                        .foregroundStyle(FlightDeck.text)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if item.deferred == true {
                        Button { editing = item } label: { Image(systemName: "pencil") }
                            .iconControl("Edit queued message")
                        Button {
                            Task {
                                do { try await model.reviseWaiting(item, text: nil) }
                                catch { model.error = error.localizedDescription }
                            }
                        } label: { Image(systemName: "xmark") }
                        .iconControl("Cancel queued message")
                    }
                }
            }
        }
    }
}

private struct WaitingEditor: View {
    let item: Workspace.WaitingMessage
    @State var text: String
    @State private var issue: String?
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Edit queued message").font(FlightDeck.TypeScale.label)
            TextField("Follow-up", text: $text, axis: .vertical)
                .lineLimit(3...8)
            if let issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            } else if !model.waiting.contains(item) {
                Text("This message has already started or changed. Copy your edits to keep them.")
                    .foregroundStyle(FlightDeck.warning)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save") {
                    Task {
                        do {
                            try await model.reviseWaiting(item, text: text)
                            dismiss()
                        } catch { issue = error.localizedDescription }
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!model.waiting.contains(item) || model.busy || model.disconnected ||
                          text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(20).frame(width: 380)
    }
}
