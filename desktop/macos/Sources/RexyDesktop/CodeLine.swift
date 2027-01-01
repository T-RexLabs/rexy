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
        Text(Self.colored(line, tokens: tokens)).textSelection(.enabled)
    }

    static func colored(_ line: String, tokens: [Syntax.Token]?) -> AttributedString {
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

    static func headingLevel(_ line: String) -> Int? {
        let level = line.prefix { $0 == "#" }.count
        guard (1...6).contains(level), line.dropFirst(level).first == " ",
              line.dropFirst(level + 1).contains(where: { !$0.isWhitespace }) else { return nil }
        return level
    }

    static func splitHeadings(_ value: String) -> [String] {
        guard value.contains("\n#") || value.hasPrefix("#") else { return [value] }
        let lines = value.components(separatedBy: "\n")
        var parts = [String]()
        var start = 0
        for i in lines.indices where headingLevel(lines[i]) != nil {
            if start < i { parts.append(lines[start..<i].joined(separator: "\n")) }
            parts.append(lines[i])
            start = i + 1
        }
        if start < lines.count { parts.append(lines[start...].joined(separator: "\n")) }
        return parts
    }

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
        guard row.contains("|") else { return nil }
        var body = row[...]
        if body.first == "|" { body = body.dropFirst() }
        if body.last == "|", !body.hasSuffix("\\|") { body = body.dropLast() }
        var values = [""]
        var escaped = false
        var code = false
        for char in body {
            if char == "|" && !escaped && !code {
                if values.count == 12 { return nil }
                values.append("")
            } else {
                if char == "`" && !escaped { code.toggle() }
                if char == "|" && escaped { values[values.count - 1].removeLast() }
                values[values.count - 1].append(char)
            }
            escaped = char == "\\" && !escaped
        }
        guard (2...12).contains(values.count) else { return nil }
        return values.map { $0.trimmingCharacters(in: .whitespaces) }
    }
}

struct AssistantText: View {
    @EnvironmentObject private var model: DesktopModel
    let text: String
    let fonts: FlightDeck.TypeScale.Conversation
    var operations: [Event] = []
    var hasReview = false
    var streaming = false
    var sequence: Int64 = 0
    var navigation: ReplyNavigation?

    private var selectedHeading: Int? {
        guard let target = model.messageLocation, target.sequence == sequence,
              case .reading(let block) = target.target else { return nil }
        return block
    }

    var body: some View {
        // Session activation clears the cache before SwiftUI removes old
        // rows. Do not parse outgoing replies into the next chat's cache.
        if navigation == nil || !model.loadingTranscript || model.disconnected {
            reply
        }
    }

    @ViewBuilder private var reply: some View {
        let document = streaming
            ? ReplyDocument(text: text, fonts: fonts, project: nil, streaming: true)
            : model.replyCache.document(text, fonts: fonts, project: model.hasProject ? model.root : nil)
        ReplyBlocks(document: document, fonts: fonts, model: model, sequence: sequence,
                    allowReview: !hasReview && model.proposalIssue == nil, navigation: navigation,
                    selectedHeading: selectedHeading)
            .equatable()
        if !document.sources.isEmpty {
            ReplySources(sources: document.sources, operations: operations)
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

    static func render(_ text: String, fonts: FlightDeck.TypeScale.Conversation, projectLinks: Bool = true, root: URL? = nil, pageLinks: Bool = false) -> AttributedString {
        var result = AttributedString()
        for (index, line) in text.components(separatedBy: "\n").enumerated() {
            if index > 0 { result += AttributedString("\n") }
            let heading = TranscriptProse.headingLevel(line)
            var body = heading.map { String(line.dropFirst($0 + 1)) } ?? line
            if body.hasPrefix("- ") || body.hasPrefix("* ") { body = "•  " + body.dropFirst(2) }
            var part = (try? AttributedString(markdown: body,
                options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(body)
            ReplyLinks.decorate(&part, root: root, projectLinks: projectLinks, pageLinks: pageLinks)
            if let heading { part.font = fonts.heading(level: heading) }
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

// Keep the table, code and link views intact. Only ordinary text needs
// to switch between lightweight layout and native selection.
extension EnvironmentValues {
    @Entry var readerPreview = false
}

struct ReaderLabel: View {
    @Environment(\.readerPreview) private var preview
    let text: Text

    var body: some View {
        if preview {
            text.textSelection(.disabled)
        } else {
            text.textSelection(.enabled)
        }
    }
}

// A draft keystroke or scroll update must not rebuild completed tables
// and diagrams. File checks and review availability still update independently.
struct ReplyBlocks: View, Equatable {
    let document: ReplyDocument
    let fonts: FlightDeck.TypeScale.Conversation
    let model: DesktopModel
    let sequence: Int64
    let allowReview: Bool
    var reading = false
    var reader: ReadingLocation?
    var restoreBlock: Int?
    var readerWidth: CGFloat = 0
    var library = false
    var openPage: ((UUID) -> Void)? = nil
    var navigation: ReplyNavigation?
    var selectedHeading: Int?

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.document === rhs.document && lhs.sequence == rhs.sequence &&
            lhs.model === rhs.model && lhs.allowReview == rhs.allowReview && lhs.reading == rhs.reading && lhs.library == rhs.library &&
            lhs.reader === rhs.reader && lhs.restoreBlock == rhs.restoreBlock &&
            lhs.readerWidth == rhs.readerWidth &&
            lhs.navigation === rhs.navigation && lhs.selectedHeading == rhs.selectedHeading
    }

    var body: some View {
        if let reader {
            // Opening at the top only needs the first scroll target. Reserve
            // the tail until positioning completes. Deep jumps need all IDs.
            let passages = document.passages(startingAt: restoreBlock)
            let openingAtTop = (restoreBlock ?? 0) == 0 && !reader.positioned
            let ranges = openingAtTop ? passages.prefix(1) : passages[...]
            let remaining = document.blocks.count - (ranges.last?.upperBound ?? 0)
            VStack(alignment: .leading, spacing: fonts.size) {
                ForEach(ranges, id: \.lowerBound) { range in
                    ReaderPassage(range: range, target: restoreBlock ?? 0, location: reader,
                                  document: document, width: readerWidth) {
                        VStack(alignment: .leading, spacing: fonts.size) {
                            ForEach(range, id: \.self) { i in
                                block(i).frame(maxWidth: .infinity, alignment: .leading)
                                    .onGeometryChange(for: Bool.self) { proxy in
                                        let frame = proxy.frame(in: .scrollView)
                                        let edge: CGFloat = i == 0 ? ReadingPane.pageInset + 1 : 1
                                        return frame.minY <= edge && frame.maxY > edge
                                    } action: { leading in
                                        if leading { reader.block = i }
                                    }
                            }
                        }
                    }
                    .padding(.top, range.lowerBound == 0 ? ReadingPane.pageInset : 0)
                    .id(range.lowerBound)
                }
            }
            .scrollTargetLayout()
            .padding(.bottom, CGFloat(remaining) * ReadingLocation.estimatedBlockHeight)
        } else if reading {
            VStack(alignment: .leading, spacing: fonts.size) {
                ForEach(document.blocks.indices, id: \.self) { i in
                    block(i).frame(maxWidth: .infinity, alignment: .leading)
                        .id(i)
                }
            }
            .scrollTargetLayout()
        } else if let navigation, document.longReply, let chat = model.activeChat {
            let spacing = max(10, fonts.size * 0.8)
            if document.usesLazySections {
                LazyVStack(alignment: .leading, spacing: 0) { sections(navigation, chat, spacing) }
            } else {
                VStack(alignment: .leading, spacing: 0) { sections(navigation, chat, spacing) }
            }
        } else {
            VStack(alignment: .leading, spacing: max(10, fonts.size * 0.8)) {
                ForEach(document.blocks.indices, id: \.self) { i in
                    if case .heading = document.blocks[i] {
                        block(i).id(ReplyAnchor(message: sequence, block: i))
                    } else {
                        block(i)
                    }
                }
            }
        }
    }

    private func sections(_ navigation: ReplyNavigation, _ chat: SidebarChat, _ spacing: CGFloat) -> some View {
        let ranges = document.usesLazySections ? document.passages(startingAt: nil) : document.sections
        return ForEach(ranges, id: \.lowerBound) { range in
            let anchor = ReplyAnchor(message: sequence, block: range.lowerBound)
            VStack(alignment: .leading, spacing: spacing) {
                ForEach(range, id: \.self) { i in block(i) }
            }
            .padding(.bottom, range.upperBound == document.blocks.count ? 0 : spacing)
            .id(anchor)
            .modifier(TrackSection(navigation: navigation, chat: chat, document: document, anchor: anchor))
        }
    }

    @ViewBuilder
    private func saveVisual(_ language: String, _ source: String, name: String, index: Int) -> some View {
        if !library && sequence > 0 {
            Button("Save to Library…") {
                model.saveReply(sequence, kind: .document, part: index, name: name,
                                source: "```" + language + "\n" + source + "```")
            }
        }
    }

    private func previewOrigin(_ index: Int) -> PreviewOrigin? {
        guard !library, sequence > 0, let chat = model.activeChat else { return nil }
        let source = LibraryOrigin(chat: chat, project: model.projectName, title: model.title, standalone: !model.hasProject)
        return PreviewOrigin(source: source, anchor: ReplyAnchor(message: sequence, block: index))
    }

    private var addToDraft: ((String) -> Void)? {
        guard !library, sequence > 0 else { return nil }
        return { _ = model.appendReplyText($0, separateBlock: true) }
    }

    private func inspection(_ index: Int) -> ReplyInspection? {
        guard !library, sequence > 0 else { return nil }
        return model.replyCache.inspection(at: ReplyAnchor(message: sequence, block: index))
    }

    @ViewBuilder
    private func block(_ i: Int) -> some View {
        switch document.blocks[i] {
        case .heading(let value):
            HStack(alignment: .top, spacing: 6) {
                paragraph(value).accessibilityAddTraits(.isHeader)
                if !library, sequence > 0, let index = document.headings.firstIndex(where: { $0.id == i }) {
                    Spacer(minLength: 0)
                    TranscriptActions(width: 24, height: 20, deferred: navigation != nil) {
                        Menu {
                            Button("Copy section") { model.reuseSection(sequence, index: index, copy: true) }
                            Button("Add section to message") { model.reuseSection(sequence, index: index, copy: false) }
                            Button("Save section to Library…") { model.saveReply(sequence, kind: .section, part: index) }
                        } label: {
                            Image(systemName: "ellipsis").frame(width: 24, height: 20).contentShape(Rectangle())
                        }
                        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().tint(FlightDeck.muted)
                        .accessibilityLabel("Section actions for \(document.headings[index].label)").help("Section actions")
                    }
                }
            }
                .overlay(alignment: .leading) {
                    if selectedHeading == i {
                        Capsule().fill(FlightDeck.accent).frame(width: 3).offset(x: -9)
                    }
                }
                .padding(.top, i == 0 ? 0 : fonts.size)
        case .paragraph(let value): paragraph(value)
        case .table(let rows):
            ReplyTable(rows: rows, bodySize: fonts.size, cell: { paragraph($0) },
                       save: library || sequence <= 0 ? nil : { text in
                           model.saveReply(sequence, kind: .document, part: i, name: "Table", source: text)
                       },
                       add: addToDraft,
                       formatted: document.formatted, shared: inspection(i), complete: library || sequence > 0)
        case .image(let alt, let url):
            if library { Label(alt.isEmpty ? "External image" : alt, systemImage: "photo") }
            else { ReplyImage(url: url, alt: alt).id(url).environment(\.previewOrigin, previewOrigin(i)) }
        case .gallery(let items):
            if library { Text("Images · \(items.count)") }
            else { ReplyGallery(items: items, project: document.project, shared: inspection(i)).id(items.map(\.url)).environment(\.previewOrigin, previewOrigin(i)) }
        case .dot(let source, let graph):
            ReplyDiagram(source: source, graph: graph, shared: inspection(i)).id(source).font(fonts.code)
                .environment(\.previewOrigin, previewOrigin(i))
        case .converted(let tag, let source, let graph):
            ReplyDiagram(source: source, graph: graph, format: tag, shared: inspection(i)).id(source).font(fonts.code)
                .environment(\.previewOrigin, previewOrigin(i))
        case .equation(let equation):
            EquationView(equation: equation, size: fonts.size)
        case .choice(let choice):
            if library {
                Text(verbatim: ([choice.question] + choice.options).joined(separator: "\n"))
            } else {
                let anchor = ReplyAnchor(message: sequence, block: i)
                ReplyQuestion(choice: choice, model: model, state: model.replyCache.selection(at: anchor))
            }
        case .detail(let detail):
            ReplyDisclosure(detail: detail).id(detail.text)
        case .plot(let series, let source):
            ReplyPlot(series: series, source: source, shared: inspection(i), add: addToDraft).id(source)
                .contextMenu { saveVisual("chart", source, name: series.title, index: i) }
        case .chartSource(let series, let source):
            ReplyPlot(series: series, source: source, showSource: true, shared: inspection(i), add: addToDraft).id(source)
                .contextMenu { saveVisual("json", source, name: series.title, index: i) }
        case .checklist(let entries):
            let anchor = ReplyAnchor(message: sequence, block: i)
            ReplyChecklist(entries: entries, formatted: document.formatted,
                           shared: library || sequence <= 0 ? nil : model.replyCache.selection(at: anchor)).id(entries.map(\.label))
        case .resource(let resource):
            ReplyPreview(item: resource, project: document.project, shared: inspection(i)).id(resource.url).environment(\.previewOrigin, previewOrigin(i))
        case .diagram(let source):
            let index = document.blocks.prefix(i).filter { if case .diagram = $0 { return true }; return false }.count
            ReplyDiagram(source: source, shared: inspection(i), diagramIndex: index).id(source).font(fonts.code)
                .environment(\.previewOrigin, previewOrigin(i))
        case .plainCode(let source): Text(verbatim: source).font(fonts.code)
        case .code(let language, let source):
            FencedCode(language: language, source: source).font(fonts.code)
                .contextMenu {
                    if !library && sequence > 0 {
                        Button("Save code to Library…") {
                            model.saveReply(sequence, kind: .code, part: i,
                                            name: language.isEmpty ? "Code" : language + " code", source: source)
                        }
                    }
                }
        case .action(let action):
            if reading {
                Text(verbatim: action.title).foregroundStyle(FlightDeck.muted)
            } else if action != .review || allowReview {
                Button { model.execute(action) } label: {
                    Label(action.title, systemImage: "arrow.up.forward.app")
                        .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                }
                .font(FlightDeck.TypeScale.interface)
                .buttonStyle(.bordered).help("Run this proposed workspace action")
            }
        case .list(let items):
            let markerSize = items.map(\.marker.count).max() ?? 1
            VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
                ForEach(items.indices, id: \.self) { index in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(verbatim: items[index].marker)
                            .foregroundStyle(FlightDeck.muted)
                            .monospacedDigit()
                            .frame(width: CGFloat(markerSize) * fonts.size * 0.65, alignment: .trailing)
                        paragraph(items[index].text)
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityElement(children: .contain)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func paragraph(_ value: String) -> some View {
        let rendered = document.formatted[value] ?? AttributedString(value)
        if rendered.runs.contains(where: { $0.link?.scheme == "rexy-file" }) {
            ReplyParagraph(rendered: rendered, project: document.project).textSelection(.enabled)
        } else if rendered.runs.contains(where: { $0.link != nil }) {
            Text(rendered)
                .textSelection(.enabled)
                .tint(FlightDeck.inlineCode)
                .environment(\.openURL, OpenURLAction { url in
                    if library, url.scheme == "rexy-page", let id = UUID(uuidString: url.lastPathComponent) {
                        openPage?(id)
                        return .handled
                    }
                    model.follow(url)
                    return .handled
                })
        } else if reader != nil || navigation != nil {
            ReaderLabel(text: Text(rendered))
        } else {
            Text(rendered)
        }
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

struct CopyCodeButton: View {
    let source: String
    @State private var copied = false

    @MainActor
    static func copy(_ source: String, to board: NSPasteboard = .general) -> Bool {
        board.clearContents()
        return board.setString(source, forType: .string)
    }

    var body: some View {
        Button {
            copied = Self.copy(source)
        } label: {
            Text("Copy code").hidden().overlay {
                Text(copied ? "Copied" : "Copy code")
            }
        }
        .fixedSize()
        .accessibilityLabel(copied ? "Copied" : "Copy code")
        .buttonStyle(ControlStyle(size: .compact))
        .help("Copy code")
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(1.5))
            if !Task.isCancelled { copied = false }
        }
    }
}

struct FencedCode: View {
    let language: String
    let source: String
    var showsHeader = true
    @State private var syntax: Syntax?

    // The final newline puts the closing fence on its own line. Keep it
    // in the original source for copying and syntax highlighting.
    static func displayLines(_ source: String) -> [String] {
        var lines = source.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).map(String.init)
        if lines.last == "" { lines.removeLast() }
        return lines
    }

    static let linesPerPart = 64

    // Keep the original line indices for the highlighter. Limit the size
    // of each selectable text layout when a reply contains an entire file.
    static func rendered(_ lines: ArraySlice<String>, syntax: Syntax?, diff: Bool = false) -> AttributedString {
        if diff {
            var result = AttributedString()
            for index in lines.indices {
                let line = lines[index]
                var part = AttributedString((index == lines.startIndex ? "" : "\n") + line)
                if line.hasPrefix("+") { part.foregroundColor = FlightDeck.success }
                else if line.hasPrefix("-") { part.foregroundColor = FlightDeck.error }
                else if line.hasPrefix("@@") { part.foregroundColor = FlightDeck.inlineCode }
                result.append(part)
            }
            return result
        }
        guard let syntax else { return AttributedString(lines.joined(separator: "\n")) }
        var result = AttributedString()
        for index in lines.indices {
            if index != lines.startIndex { result.append(AttributedString("\n")) }
            result.append(CodeLine.colored(lines[index], tokens: syntax.lines[index]))
        }
        return result
    }

    var body: some View {
        let ext = ["javascript": "js", "typescript": "ts", "python": "py",
                   "rust": "rs", "shell": "sh"][language] ?? language
        let lines = Self.displayLines(source)
        let diff = ext == "diff" || ext == "patch"
        VStack(alignment: .leading, spacing: 4) {
            if showsHeader {
                HStack {
                    Text(diff ? "Diff · Preview only" : Syntax.languages[ext] ?? language).lineLimit(1)
                    Spacer()
                    CopyCodeButton(source: source)
                }
                .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                Divider()
            }
            ForEach(Array(stride(from: 0, to: lines.count, by: Self.linesPerPart)), id: \.self) { start in
                Text(Self.rendered(lines[start...].prefix(Self.linesPerPart), syntax: syntax, diff: diff))
                    .lineSpacing(4)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(10)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
        .task(id: [ext, source]) {
            syntax = nil
            guard !diff else { return }
            let parsed = await Syntax.parse(source, extension: ext, binary: CodeLine.helper)
            if !Task.isCancelled { syntax = parsed }
        }
    }
}
