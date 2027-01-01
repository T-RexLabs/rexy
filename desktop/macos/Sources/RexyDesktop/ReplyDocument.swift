import RexyClient
import SwiftUI

struct ReplyAnchor: Hashable {
    let message: Int64
    let block: Int
}

@Observable
private final class ReaderSize {
    var value: CGSize?
}

/// A snapshot of formatting only. File availability, review decisions, loaded
/// images and the open session remain live in their respective views.
@MainActor
final class ReplyDocument {
    struct Heading: Identifiable {
        let id: Int
        let title: String
        let level: Int
        var label: String
        var nested = false
    }

    enum Block {
        case heading(String)
        case paragraph(String)
        case list([TranscriptProse.ListItem])
        case table([[String]])
        case image(String, URL)
        case gallery([ReplyResource])
        case code(String, String)
        case plainCode(String)
        case diagram(String)
        case dot(String, String)
        case converted(String, String, String)
        case equation(ReplyEquation)
        case choice(ReplyChoice)
        case detail(ReplyDetail)
        case plot(ReplySeries, String)
        case chartSource(ReplySeries, String)
        case checklist([ReplyChecklist.Entry])
        case resource(ReplyResource)
        case action(DesktopAction)
    }

    // Only the passage measured offscreen needs to refresh when its
    // placeholder gets an exact height. Never invalidate the entire reply.
    private var readerSizes = [Range<Int>: ReaderSize]()

    private func readerSize(_ range: Range<Int>) -> ReaderSize {
        if let size = readerSizes[range] { return size }
        let size = ReaderSize()
        readerSizes[range] = size
        return size
    }

    func readerHeight(_ range: Range<Int>, width: CGFloat) -> CGFloat? {
        guard let size = readerSize(range).value, size.width == width else { return nil }
        return size.height
    }

    func recordReaderHeight(_ height: CGFloat, range: Range<Int>, width: CGFloat) {
        readerSize(range).value = CGSize(width: width, height: height)
    }

    private(set) var blocks = [Block]()
    private(set) var headings = [Heading]()
    var usesLazySections: Bool { blocks.count >= 48 }
    var offersNavigation: Bool { headings.count >= 2 && longReply }
    private(set) var sections = [Range<Int>]()
    let longReply: Bool
    private(set) var sources = [ReplyLinks.Source]()
    private(set) var formatted = [String: AttributedString]()
    let project: URL?

    /// Collapse only adjacent images. Grouping during parsing preserves the
    /// block IDs used by the outline, reader and section links.
    private func appendPhoto(_ item: ReplyResource, remote: Bool) {
        switch blocks.last {
        case .image(let alt, let url):
            blocks[blocks.count - 1] = .gallery([ReplyResource(title: alt, url: url), item])
        case .resource(let previous) where previous.kind == .photo:
            blocks[blocks.count - 1] = .gallery([previous, item])
        case .gallery(var items) where items.count < 12:
            items.append(item)
            blocks[blocks.count - 1] = .gallery(items)
        default:
            blocks.append(remote ? .image(item.title, item.url) : .resource(item))
        }
    }

    private func appendResources(_ part: String, prepare: (String) -> Void) -> Bool {
        guard part.utf8.count <= 32_768, part.hasPrefix("[") || part.hasPrefix("![") else { return false }
        let lines = part.split(whereSeparator: \.isNewline)
        guard (1...32).contains(lines.count) else { return false }
        let resources = lines.compactMap { ReplyResource.parse($0.trimmingCharacters(in: .whitespaces), project: project) }
        guard resources.count == lines.count else { return false }
        prepare(part)
        for item in resources {
            if item.kind == .photo { appendPhoto(item, remote: false) }
            else { blocks.append(.resource(item)) }
        }
        return true
    }

    init(text: String, fonts: FlightDeck.TypeScale.Conversation, project: URL?, streaming: Bool = false, pageLinks: Bool = false) {
        self.project = project
        longReply = !streaming && text.utf8.count >= 900
        let sections = text.components(separatedBy: "```")
        var seen = Set<URL>()
        func prepare(_ value: String) {
            if formatted[value] != nil { return }
            let part = AssistantText.render(value, fonts: fonts, projectLinks: project != nil, root: project, pageLinks: pageLinks)
            formatted[value] = part
            guard !streaming else { return }
            for run in part.runs {
                guard let url = run.link, BrowserModel.allowed(url), seen.insert(url).inserted else { continue }
                sources.append(.init(url: url, title: String(part[run.range].characters)))
            }
        }
        for i in sections.indices {
            let section = sections[i]
            if i.isMultiple(of: 2) {
                for block in TranscriptProse.blocks(section) {
                    switch block {
                    case .text(let value):
                        // A Markdown heading can directly precede text without a blank line.
                        for part in TranscriptProse.splitHeadings(value) {
                            if let level = TranscriptProse.headingLevel(part) {
                                prepare(part)
                                let title = formatted[part].map { String($0.characters) } ?? part
                                headings.append(Heading(id: blocks.count, title: title, level: level, label: title))
                                blocks.append(.heading(part))
                            } else if !streaming, part.hasPrefix("$$"), part.hasSuffix("$$"), part.count > 4,
                                      let formula = ReplyEquation(String(part.dropFirst(2).dropLast(2)), size: fonts.size) {
                                blocks.append(.equation(formula))
                            } else if !streaming && !pageLinks, let entries = ReplyChecklist.Entry.parse(part) {
                                for entry in entries { prepare(entry.label) }
                                blocks.append(.checklist(entries))
                            } else if !streaming && !pageLinks && appendResources(part, prepare: prepare) {
                                continue
                            } else if let items = TranscriptProse.list(part) {
                                for item in items { prepare(item.text) }
                                blocks.append(.list(items))
                            } else {
                                prepare(part)
                                blocks.append(.paragraph(part))
                            }
                        }
                    case .table(let rows):
                        for row in rows { for cell in row { prepare(cell) } }
                        blocks.append(.table(rows))
                    case .image(let alt, let url):
                        if streaming || pageLinks { blocks.append(.image(alt, url)) }
                        else { appendPhoto(ReplyResource(title: alt, url: url), remote: true) }
                    }
                }
            } else if let end = section.firstIndex(where: \.isNewline) {
                let language = String(section[..<end]).lowercased()
                let source = String(section[section.index(after: end)...])
                let tag = language.trimmingCharacters(in: .whitespaces)
                let closed = i + 1 < sections.count
                if tag == "mermaid", closed {
                    blocks.append(.diagram(source))
                } else if closed, tag == "dot" || tag == "graphviz", let graph = DotEdges.drawing(source) {
                    blocks.append(.dot(source, graph))
                } else if closed, !streaming, tag == "math" || tag == "latex",
                          let formula = ReplyEquation(source, size: fonts.size) {
                    blocks.append(.equation(formula))
                } else if closed, let graph = AlternateDiagram.drawing(tag, source) {
                    blocks.append(.converted(tag, source, graph))
                } else if closed, !streaming, !pageLinks, tag == "choice", let choice = ReplyChoice.parse(source) {
                    blocks.append(.choice(choice))
                } else if closed, !streaming, tag == "details", let detail = ReplyDetail(source) {
                    blocks.append(.detail(detail))
                } else if tag == "chart", closed, let series = ReplySeries.parse(source) {
                    blocks.append(.plot(series, source))
                } else if tag == "json", closed, !streaming, !pageLinks, let series = ReplySeries.parse(source) {
                    // A provider can return the chart payload as a JSON example.
                    // Keep the source visible until the reader chooses Chart.
                    blocks.append(.chartSource(series, source))
                } else if streaming {
                    if language != "rexy" { blocks.append(.plainCode(source)) }
                } else if closed, !pageLinks, language == "rexy", let action = DesktopAction(source) {
                    blocks.append(.action(action))
                } else {
                    blocks.append(.code(language, source))
                }
            } else {
                blocks.append(.plainCode(section))
            }
        }
        // Short replies can still open in the reader, which uses the same labels.
        if !streaming && (longReply || !headings.isEmpty) { indexSections() }
    }

    // Bound the work to reveal a passage, even in a long section without
    // subheadings. A saved block must itself be a scroll target on first layout.
    func passages(startingAt saved: Int?) -> [Range<Int>] {
        let ranges = sections.isEmpty ? [blocks.indices] : sections
        return ranges.flatMap { range -> [Range<Int>] in
            var start = range.lowerBound
            var parts = [Range<Int>]()
            while start < range.upperBound {
                var end = min(start + 4, range.upperBound)
                // A table lays out all its cells. Avoid mounting two grids
                // together or coupling them to a code block during a gesture.
                for i in start..<end {
                    if case .table = blocks[i] {
                        end = i == start ? i + 1 : i
                        break
                    }
                }
                if let saved, start < saved, saved < end { end = saved }
                parts.append(start..<end)
                start = end
            }
            return parts
        }
    }

    private func indexSections() {
        let counts = Dictionary(grouping: headings, by: \.title).mapValues(\.count)
        var occurrences = [String: Int]()
        let level = headings.map(\.level).min()
        for i in headings.indices {
            let heading = headings[i]
            if counts[heading.title, default: 0] > 1 {
                occurrences[heading.title, default: 0] += 1
                headings[i].label = "\(heading.title) (\(occurrences[heading.title, default: 0]))"
            }
            headings[i].nested = heading.level > (level ?? 1)
        }
        let starts = [0] + headings.map(\.id).filter { $0 > 0 }
        sections = zip(starts, starts.dropFirst() + [blocks.count]).map { $0..<$1 }
    }
}

@MainActor
final class ReplyCache {
    private let entries = NSCache<NSString, ReplyDocument>()
    private var project: URL?
    private var size: Double?

    init() {
        entries.countLimit = 96
        entries.totalCostLimit = 1_048_576
    }

    private var inspections = [ReplyAnchor: ReplyInspection]()

    func inspection(at anchor: ReplyAnchor) -> ReplyInspection {
        if let state = inspections[anchor] { return state }
        let state = ReplyInspection()
        inspections[anchor] = state
        return state
    }

    private var selections = [ReplyAnchor: ReplySelection]()

    func selection(at anchor: ReplyAnchor) -> ReplySelection {
        if let state = selections[anchor] { return state }
        let state = ReplySelection()
        selections[anchor] = state
        return state
    }

    func reset() {
        inspections.removeAll()
        selections.removeAll()
        entries.removeAllObjects()
    }

    func document(_ text: String, fonts: FlightDeck.TypeScale.Conversation, project: URL?) -> ReplyDocument {
        if self.project != project || size != fonts.size {
            if self.project != project { reset() }
            else { entries.removeAllObjects() }
            self.project = project
            size = fonts.size
        }
        if let document = entries.object(forKey: text as NSString) { return document }
        let preparation = DesktopTelemetry.begin(.render)
        let document = ReplyDocument(text: text, fonts: fonts, project: project)
        preparation?.end([.blocks: document.blocks.count, .headings: document.headings.count])
        entries.setObject(document, forKey: text as NSString, cost: text.utf8.count)
        return document
    }
}
