import SwiftUI

/// A question supplies visible text only. It has no destination, command, or hidden value.
struct ReplyChoice: Decodable, Equatable {
    let question: String
    let options: [String]
    var multiple: Bool?

    static func parse(_ source: String) -> Self? {
        guard source.utf8.count <= 4096 else { return nil }
        let bytes = Data(source.utf8)
        guard let fields = try? JSONSerialization.jsonObject(with: bytes) as? [String: Any],
              Set(fields.keys).isSubset(of: ["question", "options", "multiple"]),
              let value = try? JSONDecoder().decode(Self.self, from: bytes),
              (2...8).contains(value.options.count), value.question.count <= 180,
              value.options.allSatisfy({ $0.count <= 90 }),
              Set(value.options.map { $0.lowercased() }).count == value.options.count else { return nil }
        for label in value.options + [value.question] {
            guard !label.isEmpty, label == label.trimmingCharacters(in: .whitespacesAndNewlines),
                  label.rangeOfCharacter(from: .controlCharacters.union(.newlines)) == nil else { return nil }
        }
        return value
    }

    func answer(_ selection: Set<Int>) -> String? {
        guard !selection.isEmpty, multiple == true || selection.count == 1,
              selection.isSubset(of: options.indices) else { return nil }
        return options.indices.filter(selection.contains).map { options[$0] }.joined(separator: ", ")
    }
}

extension DesktopModel {
    /// Use the same budget as Send, including existing attachments and retrieval context.
    @discardableResult
    func appendReplyText(_ text: String, separateBlock: Bool = false) -> Bool {
        guard !text.isEmpty else { return false }
        var proposed = draft
        if !proposed.isEmpty {
            if !proposed.hasSuffix("\n") { proposed += "\n" }
            if separateBlock && !proposed.hasSuffix("\n\n") { proposed += "\n" }
        }
        proposed += text
        guard proposed.utf8.count <= 4096, message(with: annotations, draft: proposed).utf8.count <= 4096 else {
            error = "This selection exceeds the message limit. Copy a shorter passage or shorten your draft."
            return false
        }
        draft = proposed
        focusFollowUp()
        DesktopTelemetry.interaction(.replyReuse)
        return true
    }

    func reuseSection(_ sequence: Int64, index: Int, copy: Bool) {
        guard let text = transcript.messages.first(where: { $0.sequence == sequence && $0.kind == "assistant" })?.text else { return }
        let sections = LibraryPassages(text).sections
        guard sections.indices.contains(index) else { return }
        if copy { _ = CopyCodeButton.copy(sections[index].text) }
        else { appendReplyText(sections[index].text) }
    }
}

/// One selection per message block. Identical replies can share a parsed
/// document but must never share answers.
@Observable
final class ReplySelection {
    var indices = Set<Int>()
}

struct ReplyQuestion: View {
    let choice: ReplyChoice
    let model: DesktopModel
    let state: ReplySelection
    private var selection: Set<Int> {
        get { state.indices }
        nonmutating set { state.indices = newValue }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: choice.question).font(FlightDeck.TypeScale.heading).fixedSize(horizontal: false, vertical: true)
            ForEach(choice.options.indices, id: \.self) { i in
                Button {
                    if selection.contains(i) { selection.remove(i) }
                    else if choice.multiple == true { selection.insert(i) }
                    else { selection = [i] }
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        let selected = selection.contains(i)
                        let shape = choice.multiple == true ? "square" : "circle"
                        Image(systemName: selected ? "checkmark.\(shape).fill" : shape)
                            .foregroundStyle(selected ? FlightDeck.accent : FlightDeck.muted)
                        Text(verbatim: choice.options[i]).multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }.padding(.vertical, 4).contentShape(Rectangle())
                }
                .buttonStyle(ControlStyle(size: .compact))
                .accessibilityAddTraits(selection.contains(i) ? .isSelected : [])
            }
            Hairline()
            HStack {
                Text(choice.multiple == true ? "Choose one or more" : "Choose one")
                    .foregroundStyle(FlightDeck.muted).font(FlightDeck.TypeScale.secondary)
                Spacer()
                Button("Add to message") {
                    if let answer = choice.answer(selection), model.appendReplyText(answer) { selection = [] }
                }.disabled(selection.isEmpty).buttonStyle(ControlStyle(size: .compact))
            }
        }
        .font(FlightDeck.TypeScale.interface)
        .padding(14).background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }
}

struct ReplyDetail {
    let title: String
    let text: String

    init?(_ source: String) {
        guard source.utf8.count <= 16_384, let end = source.firstIndex(where: \.isNewline) else { return nil }
        title = source[..<end].trimmingCharacters(in: .whitespaces)
        text = source[source.index(after: end)...].trimmingCharacters(in: .newlines)
        guard (1...100).contains(title.count), text.contains(where: { !$0.isWhitespace }) else { return nil }
    }
}

struct ReplyDisclosure: View {
    let detail: ReplyDetail
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { expanded.toggle() } label: {
                HStack {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right").frame(width: 14)
                    Text(verbatim: detail.title).font(FlightDeck.TypeScale.label)
                        .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                }.contentShape(Rectangle())
            }.buttonStyle(ControlStyle(size: .compact)).accessibilityValue(expanded ? "Expanded" : "Collapsed")
            if expanded {
                Text(verbatim: detail.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                Button("Copy details") { _ = CopyCodeButton.copy(detail.text) }.buttonStyle(ControlStyle(size: .compact))
            }
        }.padding(12).background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }
}
