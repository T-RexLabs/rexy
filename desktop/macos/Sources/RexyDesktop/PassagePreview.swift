import SwiftUI

/// A selection belongs to exactly one visible part. Never substitute the
/// whole page when selection is empty or the document changes.
struct PassagePreview: View {
    @Environment(\.previewOrigin) private var origin
    let name: String
    let text: String
    var cells = false
    var added: () -> Void
    @State private var range = NSRange(location: 0, length: 0)

    static func excerpt(_ text: String, range: NSRange) -> String {
        guard range.length > 0, range.location != NSNotFound,
              let selected = Range(range, in: text) else { return "" }
        return String(text[selected])
    }

    var body: some View {
        let selection = Self.excerpt(text, range: range)
        let empty = selection.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        PassageText(text: text, cells: cells, range: $range)
        if origin != nil {
            HStack(spacing: 6) {
                Button {
                    range = empty ? NSRange(location: 0, length: text.utf16.count) : NSRange(location: 0, length: 0)
                } label: { Text(empty ? "Select all" : "Clear") }
                    .buttonStyle(ControlStyle(size: .compact))
                if !empty {
                    Text("\(selection.count) characters").lineLimit(1).foregroundStyle(FlightDeck.muted)
                        .layoutPriority(-1)
                }
                Spacer(minLength: 0)
                PreviewActions(name: name, selection: .passage(selection), added: added)
                    .disabled(empty)
            }
            .font(FlightDeck.TypeScale.secondary)
        }
    }
}

private struct PassageText: NSViewRepresentable {
    let text: String
    let cells: Bool
    @Binding var range: NSRange

    func makeCoordinator() -> Coordinator { Coordinator(range: $range) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        guard let view = scroll.documentView as? NSTextView else { return scroll }
        scroll.drawsBackground = false
        view.drawsBackground = false
        view.isEditable = false
        view.isSelectable = true
        view.isRichText = false
        view.usesFindBar = true
        view.font = cells ? .monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular) : .systemFont(ofSize: FlightDeck.TypeScale.Conversation.defaultSize)
        view.textColor = NSColor(FlightDeck.text)
        view.textContainerInset = NSSize(width: 4, height: 6)
        view.string = text
        view.delegate = context.coordinator
        view.setAccessibilityLabel(cells ? "Stored cell values" : "Document text")
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView, view.selectedRange() != range else { return }
        view.setSelectedRange(range)
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        let range: Binding<NSRange>
        init(range: Binding<NSRange>) { self.range = range }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard let view = notification.object as? NSTextView else { return }
            let selection = view.selectedRange()
            if range.wrappedValue != selection { range.wrappedValue = selection }
        }
    }
}
