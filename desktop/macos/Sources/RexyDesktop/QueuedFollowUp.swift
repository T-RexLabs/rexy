import RexyClient
import SwiftUI

struct WaitingMessages: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var editing: Workspace.WaitingMessage?

    var body: some View {
        VStack(spacing: 5) {
            ForEach(model.waiting) { item in
                HStack(spacing: 8) {
                    Text(item.deferred == true ? "After this reply" : "Sending")
                        .foregroundStyle(FlightDeck.accent)
                    Text(verbatim: item.text).lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if item.deferred == true {
                        Button { editing = item } label: { Image(systemName: "pencil") }
                            .accessibilityLabel("Edit queued message")
                        Button {
                            Task {
                                do { try await model.reviseWaiting(item, text: nil) }
                                catch { model.error = error.localizedDescription }
                            }
                        } label: { Image(systemName: "xmark") }
                        .accessibilityLabel("Cancel queued message")
                    }
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .foregroundStyle(FlightDeck.muted)
        .buttonStyle(.plain)
        .disabled(model.busy || model.disconnected)
        .sheet(item: $editing) { item in
            WaitingEditor(item: item, text: item.text)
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
