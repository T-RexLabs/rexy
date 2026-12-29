import SwiftUI

/// All editable parts of a message use the same text size and placeholder contrast.
struct ConversationField: View {
    let prompt: String
    @Binding var text: String
    @AppStorage("desktop.bodySize") private var bodySize = FlightDeck.TypeScale.Conversation.defaultSize

    var body: some View {
        TextField(prompt, text: $text, prompt: Text(""), axis: .vertical)
            .textFieldStyle(.plain)
            .accessibilityLabel(prompt)
            .overlay(alignment: .topLeading) {
                if text.isEmpty {
                    Text(prompt)
                        .foregroundStyle(FlightDeck.muted.opacity(0.85))
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .font(FlightDeck.TypeScale.Conversation(size: bodySize).input)
    }
}
