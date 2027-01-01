import SwiftUI

enum PageInsert: String, CaseIterable {
    case heading = "Heading", list = "Bulleted list", tasks = "Checklist", quote = "Quote"
    case code = "Code block", diagram = "Mermaid diagram", link = "Link page", embed = "Image or document"

    var symbol: String {
        switch self {
        case .heading: "textformat.size.larger"
        case .list: "list.bullet"
        case .tasks: "checklist"
        case .quote: "text.quote"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .diagram: "point.3.connected.trianglepath.dotted"
        case .link: "link"
        case .embed: "photo.on.rectangle"
        }
    }

    /// The command gesture applies to a blank line only. A path or code stays literal.
    static func canStart(in source: String, range: NSRange) -> Bool {
        guard range.length == 0, let point = Range(range, in: source)?.lowerBound else { return false }
        let before = source[..<point]
        guard before.isEmpty || before.last?.isNewline == true,
              point == source.endIndex || source[point].isNewline else { return false }
        var fence = PageFence()
        for line in before.split(whereSeparator: \.isNewline) { _ = fence.consumes(line) }
        return !fence.inside
    }

    func replacement(in source: String, range: NSRange, selected: String) -> PageEdit? {
        let start: String
        let end: String
        switch self {
        case .heading: start = "## "; end = ""
        case .list: start = "- "; end = ""
        case .tasks: start = "- [ ] "; end = ""
        case .quote: start = "> "; end = ""
        case .code: start = "```\n"; end = "\n```"
        case .diagram: start = "```mermaid\n"; end = "\n```"
        case .link, .embed: return nil
        }
        let value = self == .diagram && selected.isEmpty ? "flowchart LR\n    A[Start] --> B[End]" : selected
        return PageEdit.block(in: source, range: range, prefix: start, content: value, suffix: end)
    }
}

extension PageEdit {
    static func block(in source: String, range: NSRange, prefix: String, content: String, suffix: String) -> Self {
        let string = source as NSString
        let before = range.location > 0 && string.character(at: range.location - 1) != 10 ? "\n" : ""
        let after = NSMaxRange(range) < string.length && string.character(at: NSMaxRange(range)) != 10 ? "\n" : ""
        return Self(range: range, text: before + prefix + content + suffix + after,
                    selection: NSRange(location: range.location + before.utf16.count + prefix.utf16.count,
                                       length: content.utf16.count))
    }
}

struct BlockPicker: View {
    let inBase: Bool
    let choose: (PageInsert) -> Void
    @State private var query = ""
    @State private var index = 0
    @FocusState private var focused: Bool

    var body: some View {
        let choices = PageInsert.allCases.filter {
            (inBase || ($0 != .link && $0 != .embed)) && (query.isEmpty || $0.rawValue.localizedStandardContains(query))
        }
        VStack(spacing: 0) {
            SearchField(prompt: "Insert block", icon: "plus", query: $query, focused: $focused) { key in
                if key == .return {
                    if choices.indices.contains(index) { choose(choices[index]) }
                } else {
                    index = max(0, min(choices.count - 1, index + (key == .upArrow ? -1 : 1)))
                }
            }
            Hairline()
            if choices.isEmpty { Text("No matching blocks").padding() }
            VStack(spacing: 2) {
                ForEach(Array(choices.enumerated()), id: \.element) { offset, choice in
                    Button { choose(choice) } label: {
                        Label(choice.rawValue, systemImage: choice.symbol)
                            .padding(.horizontal, 10).frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .background(index == offset ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 6))
                    .accessibilityAddTraits(index == offset ? .isSelected : [])
                }
            }.padding(6)
        }
        .onChange(of: query) { index = 0 }
        .onAppear { focused = true }
        .frame(width: 290)
        .foregroundStyle(FlightDeck.text)
        .background(FlightDeck.field)
    }
}
