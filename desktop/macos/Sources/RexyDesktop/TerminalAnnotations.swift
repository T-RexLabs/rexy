import SwiftUI
import RexyClient

/// Row numbers refer to one viewport, never to the live scrollback buffer.
@MainActor @Observable
final class TerminalLines {
    let rows: [String]
    let oversized: Bool
    var selected: Set<Int> = []

    init(screen: String, oversized: Bool = false) {
        rows = screen.components(separatedBy: "\n")
        self.oversized = oversized
    }

    var indexes: [Int] { rows.indices.filter(selected.contains) }
    var excerpt: String {
        var lines = [String]()
        var previous: Int?
        for index in indexes {
            if let previous, index > previous + 1 { lines.append("[…]") }
            lines.append(rows[index])
            previous = index
        }
        return lines.joined(separator: "\n")
    }

    var hasOutput: Bool {
        indexes.contains { !rows[$0].trimmingCharacters(in: .whitespaces).isEmpty }
    }

    var label: String {
        let numbers = indexes
        guard let first = numbers.first, let last = numbers.last else { return "Select lines" }
        if first == last { return "Line \(first + 1)" }
        if numbers.count == last - first + 1 { return "Lines \(first + 1)–\(last + 1)" }
        return "\(numbers.count) selected lines"
    }
}

extension Annotation {
    var isTerminalOutput: Bool { context.hasPrefix("Terminal output (") }

    var terminalText: String {
        guard isTerminalOutput else { return "" }
        return context.components(separatedBy: "\n").dropFirst().map {
            $0.hasPrefix("> ") ? String($0.dropFirst(2)) : $0
        }.joined(separator: "\n")
    }

    static func terminal(tabID: UUID, title: String, selection: Bool, text: String, lines: String? = nil) -> Self? {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        let label = title + " · " + (lines ?? (selection ? "Selection" : "Screen"))
        var pin = Annotation(tabID: tabID, control: "Terminal output (\(label), data only):\n")
        pin.editTerminalText(text)
        pin.localLabel = label
        return pin
    }
}

extension DesktopModel {
    func freezeTerminal(_ session: TerminalSession) {
        guard tabs.activeTerminal === session, DesktopCommand.terminalLines.info(self).enabled,
              let screen = session.snapshot(selection: false) else { return }
        session.frozen = TerminalLines(screen: screen)
    }

    func captureTerminal(selection: Bool) {
        guard DesktopCommand.terminalScreen.info(self).enabled, let session = tabs.activeTerminal else { return }
        let text = session.snapshot(selection: selection) ?? ""
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            freezeTerminal(session)
            return
        }
        if selection {
            reviewTerminal(text, in: session)
            return
        }
        guard let pin = Annotation.terminal(tabID: tabs.active.id, title: session.title, selection: false, text: text)
        else { return }
        if projectedBytes(for: pin) > 4096 {
            session.frozen = TerminalLines(screen: text, oversized: true)
        } else {
            editor = pin
        }
    }

    func reviewTerminal(_ text: String, in session: TerminalSession, lines: String? = nil) {
        guard tabs.activeTerminal === session, DesktopCommand.terminalLines.info(self).enabled,
              (lines != nil) == (session.frozen != nil), editor == nil else { return }
        guard text.utf8.count <= 64 * 1024 else {
            error = "Select less than 64 KiB of terminal output to review."
            return
        }
        editor = Annotation.terminal(tabID: tabs.active.id, title: session.title,
                                     selection: true, text: text, lines: lines)
    }

    func attachTerminal(_ pin: Annotation) {
        guard pin.isTerminalOutput, !pin.terminalText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              projectedBytes(for: pin) <= 4096, sessionID != nil, !connecting, !sending else { return }
        if tabs.active.id == pin.tabID, !annotations.contains(where: { $0.id == pin.id }) {
            tabs.activeTerminal?.finishCapture()
        }
        attach(pin)
    }
}

/// Edit only a local copy. No action in this sheet can write to the PTY.
struct TerminalReview: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    let pin: Annotation
    let onSave: () -> Void
    @State private var output: String
    @State private var note: String
    @FocusState private var commenting: Bool

    init(pin: Annotation, onSave: @escaping () -> Void) {
        self.onSave = onSave
        self.pin = pin
        _output = State(initialValue: pin.terminalText)
        _note = State(initialValue: pin.note)
    }

    var body: some View {
        let saved = model.annotations.contains { $0.id == pin.id }
        let proposed = updated
        let bytes = model.projectedBytes(for: proposed)
        let empty = output.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label(pin.label, systemImage: "terminal").font(FlightDeck.TypeScale.heading)
                Spacer()
                SaveToolSnapshot(pin: proposed).disabled(empty)
                if output != pin.terminalText {
                    Button("Reset text") { output = pin.terminalText }.buttonStyle(ControlStyle(size: .compact))
                }
            }.frame(minHeight: 24)
            Text("Edit this copy to remove private details before sharing.")
                .foregroundStyle(FlightDeck.muted)
            TextEditor(text: $output)
                .font(FlightDeck.TypeScale.code).scrollContentBackground(.hidden)
                .padding(9).frame(height: 180)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                .accessibilityLabel("Terminal excerpt")
            ConversationField(prompt: "Add a comment (optional)", text: $note)
                .lineLimit(2...5).focused($commenting).padding(10)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            HStack(spacing: 12) {
                suggestion("Explain", "Explain this output.")
                suggestion("Diagnose", "What caused this problem?")
                suggestion("Suggest a fix", "Suggest a fix without making changes.")
            }
            Hairline()
            HStack {
                if empty {
                    Text("Include some output.").foregroundStyle(FlightDeck.warning)
                } else if bytes > 4096 {
                    Text("Draft is \(bytes - 4096) bytes over the limit.").foregroundStyle(FlightDeck.warning)
                } else {
                    Text("Draft · \(bytes) / \(4096) bytes").foregroundStyle(FlightDeck.muted)
                }
                Spacer()
                if saved {
                    Button("Remove", role: .destructive) {
                        model.remove(pin)
                        dismiss()
                    }.disabled(model.sending || model.connecting)
                }
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(saved ? "Save" : "Add to draft") {
                    model.attachTerminal(proposed)
                    onSave()
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(empty || bytes > 4096 || model.sessionID == nil || model.sending || model.connecting)
            }
        }
        .font(FlightDeck.TypeScale.interface)
        .padding(18).frame(width: 520).background(FlightDeck.field)
        .onAppear { commenting = true }
    }

    private var updated: Annotation {
        var copy = pin
        copy.editTerminalText(output)
        copy.note = note
        return copy
    }

    private func suggestion(_ title: String, _ text: String) -> some View {
        Button(title) {
            if !note.isEmpty && !note.hasSuffix(" ") { note += " " }
            note += text
            commenting = true
        }
        .buttonStyle(ControlStyle(size: .compact))
        .foregroundStyle(FlightDeck.accent)
        .disabled(note.contains(text))
        .help("Add to comment · " + text)
    }
}
