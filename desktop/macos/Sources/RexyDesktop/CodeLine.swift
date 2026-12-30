import RexyClient
import SwiftUI

struct CodeLine: View {
    let line: String
    let tokens: [Syntax.Token]?

    static let helper: URL = {
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/rexy-highlight")
        if !FileManager.default.isExecutableFile(atPath: bundled.path),
           let path = ProcessInfo.processInfo.environment["REXY_DESKTOP_HIGHLIGHT"], path.hasPrefix("/") {
            return URL(fileURLWithPath: path)
        }
        return bundled
    }()

    var body: some View {
        Text(colored).textSelection(.enabled)
    }

    private var colored: AttributedString {
        var result = AttributedString(line)
        guard let tokens, tokens.count <= 1024 else { return result }
        let bytes = line.utf8
        for token in tokens {
            guard token.bytes.upperBound <= bytes.count,
                  let a = AttributedString.Index(bytes.index(bytes.startIndex, offsetBy: token.bytes.lowerBound), within: result),
                  let b = AttributedString.Index(bytes.index(bytes.startIndex, offsetBy: token.bytes.upperBound), within: result)
            else { continue }
            result[a..<b].foregroundColor = Self.color(token.role)
        }
        return result
    }

    private static func color(_ role: String) -> Color {
        switch role {
        case "comment": FlightDeck.muted
        case "keyword", "tag", "operator": FlightDeck.accent
        case "string": FlightDeck.success
        case "constant", "number", "boolean": FlightDeck.warning
        case "constructor", "type", "function": FlightDeck.working
        case "property", "attribute", "module": FlightDeck.inlineCode
        case "punctuation": FlightDeck.muted
        default: FlightDeck.emphasis
        }
    }
}

// A Markdown paragraph break uses the native stack spacing. Keep hard line
// breaks inside each paragraph and leave fenced source out of this path.
enum TranscriptProse {
    static let spacing: CGFloat = 8

    static func paragraphs(_ text: String) -> [String] {
        text.replacingOccurrences(of: "\r\n", with: "\n")
            .components(separatedBy: "\n\n")
            .map { $0.trimmingCharacters(in: .newlines) }
            .filter { !$0.isEmpty }
    }

    enum Block: Equatable {
        case text(String)
        case table([[String]])
        case image(String, URL)
    }

    static func blocks(_ text: String) -> [Block] {
        paragraphs(text).flatMap { paragraph -> [Block] in
            guard paragraph.contains("!["), let images = inlineImages else { return tables(paragraph) }
            var blocks = [Block]()
            var start = paragraph.startIndex
            for match in images.matches(in: paragraph, range: NSRange(paragraph.startIndex..., in: paragraph)).prefix(32) {
                guard let range = Range(match.range, in: paragraph),
                      let label = Range(match.range(at: 1), in: paragraph),
                      let link = Range(match.range(at: 2), in: paragraph),
                      let url = URL(string: String(paragraph[link])), BrowserModel.allowed(url),
                      paragraph[..<range.lowerBound].filter({ $0 == "`" }).count.isMultiple(of: 2) else { continue }
                let before = paragraph[start..<range.lowerBound].trimmingCharacters(in: .whitespacesAndNewlines)
                if !before.isEmpty { blocks += tables(before) }
                blocks.append(.image(String(paragraph[label]), url))
                start = range.upperBound
            }
            let after = paragraph[start...].trimmingCharacters(in: .newlines)
            if !after.isEmpty { blocks += tables(after) }
            return blocks
        }
    }

    private static let inlineImages = try? NSRegularExpression(
        pattern: #"!\[([^\]\n]*)\]\((https?://[^\s)]+)(?:\s+"[^"]*")?\)"#)

    private static func tables(_ paragraph: String) -> [Block] {
        guard paragraph.contains("|"), paragraph.contains("---") else { return [.text(paragraph)] }
        let lines = paragraph.components(separatedBy: "\n")
        var result: [Block] = []
        var start = 0
        var index = 0
        while index + 2 < lines.count {
            guard let header = cells(lines[index]), let rule = cells(lines[index + 1]),
                  header.count == rule.count,
                  rule.allSatisfy({ $0.range(of: #"^:?-{3,}:?$"#, options: .regularExpression) != nil }),
                  let first = cells(lines[index + 2]), first.count == header.count else {
                index += 1
                continue
            }
            if start < index { result.append(.text(lines[start..<index].joined(separator: "\n"))) }
            var rows = [header, first]
            index += 3
            while index < lines.count, let row = cells(lines[index]), row.count == header.count {
                rows.append(row)
                index += 1
            }
            result.append(.table(rows))
            start = index
        }
        if start < lines.count { result.append(.text(lines[start...].joined(separator: "\n"))) }
        return result
    }

    struct ListItem: Equatable {
        let marker: String
        let text: String
    }

    /// Keep mixed prose, indented code and continuation lines intact.
    static func list(_ text: String) -> [ListItem]? {
        let lines = text.components(separatedBy: "\n")
        guard lines.count > 1 else { return nil }
        var result: [ListItem] = []
        for line in lines {
            guard let space = line.firstIndex(of: " "), space != line.startIndex else { return nil }
            let prefix = line[..<space]
            let marker: String
            if prefix == "-" || prefix == "*" {
                marker = "•"
            } else if (2...4).contains(prefix.count), prefix.last == ".",
                      prefix.dropLast().allSatisfy({ $0.isASCII && $0.isNumber }) {
                marker = String(prefix)
            } else { return nil }
            let item = String(line[line.index(after: space)...])
            guard !item.isEmpty else { return nil }
            result.append(ListItem(marker: marker, text: item))
        }
        return result
    }

    private static func cells(_ line: String) -> [String]? {
        let row = line.trimmingCharacters(in: .whitespaces)
        guard row.hasPrefix("|"), row.hasSuffix("|"), !row.contains("\\|") else { return nil }
        let values = row.dropFirst().dropLast().split(separator: "|", omittingEmptySubsequences: false)
        guard (2...12).contains(values.count) else { return nil }
        return values.map { $0.trimmingCharacters(in: .whitespaces) }
    }
}

struct AssistantText: View {
    @EnvironmentObject private var model: DesktopModel
    let text: String
    let fonts: FlightDeck.TypeScale.Conversation
    var hasReview = false
    var streaming = false

    var body: some View {
        let sections = text.components(separatedBy: "```")
        ForEach(sections.indices, id: \.self) { i in
            if i.isMultiple(of: 2) {
                let blocks = TranscriptProse.blocks(sections[i])
                ForEach(blocks.indices, id: \.self) { index in
                    switch blocks[index] {
                    case .text(let value): prose(value)
                    case .table(let rows): table(rows)
                    case .image(let alt, let url):
                        ReplyImage(url: url, alt: alt).id(url)
                    }
                }
            } else if let end = sections[i].firstIndex(of: "\n") {
                let language = String(sections[i][..<end]).lowercased()
                let source = String(sections[i][sections[i].index(after: end)...])
                if streaming {
                    // Partial actions must never be executable. Highlight code only when complete.
                    if language != "rexy" { Text(verbatim: source).font(fonts.code) }
                } else if language == "mermaid", i + 1 < sections.count, let chart = Flowchart(source) {
                    ReplyDiagram(chart: chart, source: source)
                } else if language == "rexy", let action = DesktopAction(source) {
                    // The linked decision or Prepare changes below the reply handles an
                    // already submitted request. Never ask for a new attachment there.
                    if action != .review || (!hasReview && model.proposalIssue == nil) {
                        Button { model.execute(action) } label: {
                            Label(action.title, systemImage: "arrow.up.forward.app")
                                .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                        }
                        .font(FlightDeck.TypeScale.interface)
                        .buttonStyle(.bordered).help("Run this proposed workspace action")
                    }
                } else { FencedCode(language: language, source: source).font(fonts.code) }
            } else {
                Text(verbatim: sections[i]).font(fonts.code)
            }
        }
        if !streaming && text.contains("http") {
            ReplySources(sections: sections)
        }
    }

    @ViewBuilder
    private func prose(_ value: String) -> some View {
        if let items = TranscriptProse.list(value) {
            // Grid merges the entire list into a single accessibility label on macOS.
            let markerSize = items.map(\.marker.count).max() ?? 1
            VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
                ForEach(items.indices, id: \.self) { i in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(verbatim: items[i].marker)
                            .foregroundStyle(FlightDeck.muted)
                            .monospacedDigit()
                            .frame(width: CGFloat(markerSize) * fonts.size * 0.65, alignment: .trailing)
                        paragraph(items[i].text)
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityElement(children: .contain)
                    }
                }
            }
        } else { paragraph(value) }
    }

    private func paragraph(_ value: String) -> some View {
        let project = !streaming && model.hasProject ? model.root : nil
        let rendered = Self.render(value, fonts: fonts, projectLinks: project != nil, root: project)
        return ReplyParagraph(rendered: rendered, project: project)
    }

    private func table(_ rows: [[String]]) -> some View {
        ViewThatFits(in: .horizontal) {
            grid(rows)
            ScrollView(.horizontal) { grid(rows) }
        }
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }

    private func grid(_ rows: [[String]]) -> some View {
        Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
            ForEach(rows.indices, id: \.self) { row in
                if row > 0 { Hairline().gridCellUnsizedAxes(.horizontal) }
                GridRow {
                    ForEach(rows[row].indices, id: \.self) { column in
                        paragraph(rows[row][column])
                            .fontWeight(row == 0 ? .semibold : .regular)
                            .frame(maxWidth: 245, alignment: .leading)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.horizontal, 10).padding(.vertical, 7)
                    }
                }
            }
        }
    }

    static func checkLinks(in paragraph: AttributedString, available: Set<URL>) -> AttributedString {
        var result = paragraph
        for run in paragraph.runs {
            guard let link = run.link, link.scheme == "rexy-file", !available.contains(link) else { continue }
            result[run.range].link = nil
            result[run.range].underlineStyle = nil
        }
        return result
    }

    static func sourceLinks(in paragraph: AttributedString) -> [URL] {
        var seen = Set<URL>()
        return paragraph.runs.compactMap { run in
            guard let url = run.link, url.scheme == "rexy-file", seen.insert(url).inserted else { return nil }
            return url
        }
    }

    static func render(_ text: String, fonts: FlightDeck.TypeScale.Conversation, projectLinks: Bool = true, root: URL? = nil) -> AttributedString {
        var result = AttributedString()
        for (index, line) in text.components(separatedBy: "\n").enumerated() {
            if index > 0 { result += AttributedString("\n") }
            let heading = line.prefix { $0 == "#" }.count
            let isHeading = (1...6).contains(heading) && line.dropFirst(heading).first == " "
            var body = isHeading ? String(line.dropFirst(heading + 1)) : line
            if body.hasPrefix("- ") || body.hasPrefix("* ") { body = "•  " + body.dropFirst(2) }
            var part = (try? AttributedString(markdown: body,
                options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(body)
            ReplyLinks.decorate(&part, root: root, projectLinks: projectLinks)
            if isHeading { part.font = fonts.heading(level: heading) }
            for run in part.runs where run.inlinePresentationIntent?.contains(.code) == true {
                let value = String(part[run.range].characters)
                part[run.range].font = fonts.code
                part[run.range].foregroundColor = FlightDeck.inlineCode
                part[run.range].backgroundColor = FlightDeck.field
                // A citation and the quoted line can share a single inline code span.
                let citation = value.range(of: #"^[^:\n]+:[1-9][0-9]*(?=\s+[—–-]\s+)"#, options: .regularExpression)
                let target = citation.map { String(value[$0]) } ?? value
                guard run.link == nil, let link = ReplyLinks.route(target, root: root, projectLinks: projectLinks) else { continue }
                let start = run.range.lowerBound
                let end = part.characters.index(start, offsetBy: target.count)
                part[start..<end].link = link
                part[start..<end].underlineStyle = .single
            }
            result += part
        }
        return result
    }
}

/// Only decorate project references that resolve to readable files. Recheck on open.
private struct ReplyParagraph: View {
    @EnvironmentObject private var model: DesktopModel
    let rendered: AttributedString
    let project: URL?
    @State private var available = Set<URL>()

    private struct Lookup: Equatable {
        let project: URL?
        let revision: UUID
        let links: [URL]
    }

    var body: some View {
        let links = AssistantText.sourceLinks(in: rendered)
        let lookup = Lookup(project: project, revision: model.diskRevision, links: links)
        Text(AssistantText.checkLinks(in: rendered, available: available))
            .tint(FlightDeck.inlineCode)
            .task(id: lookup) {
                guard let project, !links.isEmpty else {
                    if !available.isEmpty { available = [] }
                    return
                }
                let valid = await Task.detached {
                    Set(links.filter { WorkspaceReference.file(String($0.path.dropFirst()), root: project) != nil })
                }.value
                if !Task.isCancelled { available = valid }
            }
            .accessibilityActions {
                ForEach(links.filter(available.contains), id: \.self) { link in
                    let line = link.fragment.map { ":\($0)" } ?? ""
                    Button("Open \(link.path.dropFirst())\(line)") { model.follow(link) }
                }
            }
            .environment(\.openURL, OpenURLAction { url in
                model.follow(url)
                return .handled
            })
    }
}

struct FencedCode: View {
    let language: String
    let source: String
    @State private var syntax: Syntax?

    // The final newline puts the closing fence on its own line. Keep it
    // in the original source for copying and syntax highlighting.
    static func displayLines(_ source: String) -> [String] {
        var lines = source.components(separatedBy: "\n")
        if lines.last == "" { lines.removeLast() }
        return lines
    }

    var body: some View {
        let ext = ["javascript": "js", "typescript": "ts", "python": "py",
                   "rust": "rs", "shell": "sh"][language] ?? language
        let lines = Self.displayLines(source)
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(Syntax.languages[ext] ?? language).lineLimit(1)
                Spacer()
                Button("Copy code") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(source, forType: .string)
                }.buttonStyle(.plain)
            }
            .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
            Divider()
            ForEach(lines.indices, id: \.self) { i in
                CodeLine(line: lines[i], tokens: syntax?.lines[i])
            }
        }
        .padding(10)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
        .task(id: [ext, source]) {
            syntax = nil
            let parsed = await Syntax.parse(source, extension: ext, binary: CodeLine.helper)
            if !Task.isCancelled { syntax = parsed }
        }
    }
}
