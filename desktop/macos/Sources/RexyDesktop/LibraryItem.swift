import CryptoKit
import Foundation
import RexyClient

/// The origin is a locator, never a path that authorizes a file read.
struct LibraryItem: Identifiable, Codable, Sendable {
    enum Kind: String, Codable, CaseIterable {
        case image = "Images", document = "Documents", diagram = "Diagrams"
        case reply = "Replies", section = "Sections", code = "Code"

        var symbol: String {
            switch self {
            case .image: "photo"
            case .document: "doc.text"
            case .diagram: "point.3.connected.trianglepath.dotted"
            case .reply: "text.bubble"
            case .section: "text.alignleft"
            case .code: "chevron.left.forwardslash.chevron.right"
            }
        }
    }

    let origin: String
    let sequence: Int64
    let part: Int
    let kind: Kind
    var project: String
    let conversation: String
    var name: String
    var text: String
    var saved: Date?
    var modified: Date?
    var page: PageProperties?
    // Private binding only. The portable Markdown never contains the project path.
    var projectID: String?
    var projectHint: String?
    var linkedAt: Date?
    var isNote: Bool { origin.hasPrefix("local-note/") }

    static func note(_ name: String, text: String = "") -> Self {
        Self(origin: "local-note/" + UUID().uuidString, sequence: 0, part: 0,
             kind: .document, project: "No project", conversation: "Library", name: name, text: text)
    }

    static func imported(_ file: FileSnapshot) throws -> Self {
        guard file.kind != "ZIP" else { throw ClientError("Extract the files you want to add first.") }
        let image = file.fixed?.image != nil
        let text: String
        if image { text = "" }
        else if file.options.first?.title == "All text" { text = file.options[0].text }
        else {
            text = file.options.map(\.text).joined(separator: file.kind == "Text" ? "" : "\n")
        }
        guard text.utf8.count <= FileSnapshot.textLimit else { throw ClientError("Choose up to 1 MiB of text.") }
        return LibraryItem(origin: "import/" + UUID().uuidString, sequence: 0, part: 0,
                           kind: image ? .image : .document, project: "No project", conversation: "Imported",
                           name: String(file.name.prefix(100)), text: text)
    }

    var reference: String { "\(origin)/\(sequence)" }
    var id: String { "\(reference)/\(kind.rawValue)/\(part)" }
    private static let hex = Array("0123456789abcdef".utf8)
    var digest: String {
        var bytes = [UInt8]()
        bytes.reserveCapacity(64)
        for byte in SHA256.hash(data: Data(id.utf8)) {
            bytes.append(Self.hex[Int(byte >> 4)])
            bytes.append(Self.hex[Int(byte & 15)])
        }
        return String(decoding: bytes, as: UTF8.self)
    }
    var locator: String { "rexy-item#" + digest }

    var diagram: String? {
        guard kind == .diagram, let start = text.firstIndex(of: "\n"), text.hasSuffix("```") else { return nil }
        let source = String(text[text.index(after: start)...].dropLast(3))
        let tag = String(text[..<start].dropFirst(3)).lowercased()
        switch tag {
        case "dot", "graphviz": return DotEdges.drawing(source)
        case "d2", "plantuml", "puml": return AlternateDiagram.drawing(tag, source)
        default: return source
        }
    }

    func matches(_ query: String) -> Bool {
        if query.hasPrefix("rexy-item#") { return query == locator }
        return query.isEmpty || [name, text, project, conversation, reference].contains {
            $0.localizedStandardContains(query)
        }
    }

    func snapshot(image: String?) throws -> FileSnapshot {
        if kind == .image {
            guard let image else { throw ClientError("This image is unavailable.") }
            var pin = Annotation(tabID: UUID(), image: image, label: name)
            pin.note = text
            return FileSnapshot(name, kind: "Image", fixed: pin)
        }
        // Reuse only what was shared. Never reinterpret an old project path as a new file grant.
        return try FileSnapshot(name, kind: "Text", parts: [DocumentPart("Full text", text)])
    }
}

struct LibraryOrigin: Sendable {
    let chat: SidebarChat
    let project: String
    let title: String
    var activity: Date?
    var standalone = false

    var projectID: String {
        if standalone { return LibraryProject.none }
        let bytes = SHA256.hash(data: Data(chat.url.standardizedFileURL.path.utf8))
        return Data(bytes).base64EncodedString()
    }

    func item(_ sequence: Int64, _ kind: LibraryItem.Kind, _ name: String,
              _ text: String, part: Int = 0) -> LibraryItem {
        LibraryItem(origin: chat.reference, sequence: sequence, part: part, kind: kind, project: project,
                    conversation: title, name: String(name.prefix(100)), text: text, projectID: projectID,
                    projectHint: standalone ? nil : chat.url.deletingLastPathComponent().lastPathComponent)
    }

    func linked(_ event: Event, previous: [EarlierChat]) -> [LibraryItem] {
        let date = event.atMs.map { Date(timeIntervalSince1970: Double($0) / 1000) }
        return extract(event, previous: previous).map { source in
            var item = source
            item.linkedAt = date
            return item
        }
    }

    private func extract(_ event: Event, previous: [EarlierChat]) -> [LibraryItem] {
        guard let raw = event.text else { return [] }
        if event.kind == "assistant" {
            guard raw.contains("```"), raw.localizedCaseInsensitiveContains("mermaid") else { return [] }
            return LibraryPassages(raw).diagrams.enumerated().map { index, diagram in
                item(event.sequence, .diagram, diagram.name, diagram.text, part: index)
            }
        }
        guard event.kind == "user" else { return [] }
        let visible = EarlierChat.visibleText(raw, prior: previous)
        var result = SharedExcerpt.parse(visible, sequence: event.sequence).enumerated().map { index, file in
            item(event.sequence, .document, file.name, file.text, part: index)
        }
        if let count = event.imageCount, (1...8).contains(count) {
            for index in 0..<count {
                result.append(item(event.sequence, .image, "Image \(index + 1) · \(title)", "", part: index))
            }
        }
        return result
    }
}

/// Preserve source Markdown, including tables and code. Headings inside fences are literal.
struct LibraryPassages {
    struct Passage {
        let name: String
        let text: String
    }
    var sections = [Passage]()
    var diagrams = [Passage]()

    init(_ raw: String) {
        let lines = raw.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var fence: Int?
        var heading: Int?
        func section(_ start: Int, _ end: Int) -> Passage {
            let name = lines[start].drop(while: { $0 == "#" || $0 == " " })
            let text = lines[start..<end].joined(separator: "\n").trimmingCharacters(in: .newlines)
            return Passage(name: String(name), text: text)
        }
        for (index, line) in lines.enumerated() {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if let start = fence {
                if trimmed == "```" {
                    if lines[start].dropFirst(3).trimmingCharacters(in: .whitespaces).lowercased() == "mermaid" {
                        let label = heading.map { String(lines[$0].drop(while: { $0 == "#" || $0 == " " })) }
                        let source = lines[(start + 1)..<index].joined(separator: "\n")
                        diagrams.append(Passage(name: label ?? "Mermaid diagram", text: "```mermaid\n" + source + "\n```"))
                    }
                    fence = nil
                }
            } else if line.hasPrefix("```") {
                fence = index
            } else if TranscriptProse.headingLevel(line) != nil {
                if let heading { sections.append(section(heading, index)) }
                heading = index
            }
        }
        if let heading { sections.append(section(heading, lines.count)) }
    }
}

/// Only explicit saves get independent storage. Linked entries come from visible server history.
struct LibraryStore: Sendable {
    let legacy: URL
    var folder: URL { legacy.appendingPathComponent("Portable") }
    var pages: URL { folder.appendingPathComponent("Pages") }
    var assets: URL { pages.appendingPathComponent("assets") }
    static let lock = NSRecursiveLock()

    init(sessions: URL, connection: String) {
        let scope = SHA256.hash(data: Data(connection.utf8)).map { String(format: "%02x", $0) }.joined()
        legacy = sessions.appendingPathComponent("Library").appendingPathComponent(scope)
    }

    func directory(_ item: LibraryItem) -> URL { folder.appendingPathComponent(item.digest) }

    func entry(_ digest: String) -> LibraryItem? {
        try? Self.lock.withLock {
            try prepare()
            return try readItem(digest, from: folder)
        }
    }

    func entries() throws -> (items: [LibraryItem], incomplete: Bool) {
        try Self.lock.withLock {
            try prepare()
            var items = [LibraryItem]()
            var incomplete = false
            for key in try keys(in: folder) {
                try Task.checkCancellation()
                if let item = try? readItem(key, from: folder) { items.append(item) }
                else { incomplete = true }
            }
            return (items.sorted { ($0.saved ?? .distantPast) > ($1.saved ?? .distantPast) }, incomplete)
        }
    }

    func save(_ item: LibraryItem, image: String?, source: MarkdownPage? = nil) throws -> LibraryItem {
        try Self.lock.withLock {
            try prepare()
            var copy = item
            copy.saved = Date()
            return try insert(copy, image: image, source: source, in: folder)
        }
    }

    func importFile(_ file: FileSnapshot) throws -> LibraryItem {
        var item = try LibraryItem.imported(file)
        if file.kind == "Text", ["md", "markdown"].contains((item.name as NSString).pathExtension.lowercased()) {
            let source = try MarkdownPage(Data(item.text.utf8))
            try source.read(into: &item, importing: true)
            return try save(item, image: nil, source: source)
        }
        return try save(item, image: file.fixed?.image)
    }

    func image(_ item: LibraryItem) throws -> String {
        guard let asset = item.page?.asset, let current = entry(item.digest),
              current.saved == item.saved, current.page?.asset == asset else {
            throw ClientError("This image is unavailable.")
        }
        return try imageDataURL(asset, in: assets)
    }

    // Membership pins the creation date. Revisions track edits without detaching the copy.
    func update(_ item: LibraryItem, title: String, text: String, properties: PageProperties? = nil) throws -> LibraryItem {
        let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, name.count <= 100, !name.contains(where: \.isNewline),
              (item.kind != .image || (properties == nil && text == item.text)), text.utf8.count <= FileSnapshot.textLimit else {
            throw ClientError("Use a title of 1–100 characters and up to 1 MiB of text.")
        }
        guard let page = item.page else { throw ClientError("Missing page identity.") }
        Self.lock.lock()
        defer { Self.lock.unlock() }
        let url = pages.appendingPathComponent(page.filename)
        var coordinationError: NSError?
        var result: Result<LibraryItem, Error>?
        NSFileCoordinator().coordinate(writingItemAt: url, options: .forReplacing, error: &coordinationError) { target in
            result = Result {
                guard let current = entry(item.digest), current.saved == item.saved,
                      current.page == page, current.name == item.name,
                      current.text.utf8.elementsEqual(item.text.utf8) else {
                    throw ClientError("This page changed outside the editor. Compare the latest version before saving.")
                }
                var updated = item
                updated.name = name
                updated.text = text
                updated.modified = Date()
                if let properties {
                    guard properties.id == page.id, properties.asset == page.asset else {
                        throw ClientError("Cannot change a page identity.")
                    }
                    if properties.parent != page.parent, let parent = properties.parent {
                        try PageTree(try entries().items).validateMove(page.id, to: parent)
                    }
                    updated.page = properties
                }
                let old = try MarkdownPage(Self.read(target))
                guard old.revision == page.revision else { throw ClientError("This page changed. Refresh Library.") }
                let bytes = try old.encoded(updated)
                try MarkdownPage(bytes).read(into: &updated)
                try bytes.write(to: target, options: .atomic)
                return updated
            }
        }
        if let coordinationError { throw coordinationError }
        guard let result else { throw ClientError("Unable to save the Library document.") }
        return try result.get()
    }

    func delete(_ item: LibraryItem) throws {
        guard item.saved != nil else { throw ClientError("Linked items belong to their original conversation.") }
        let change = LibraryChange(action: .delete, items: [item], source: nil, groups: try collections())
        let result = try apply(change)
        if let message = result.failures.first { throw ClientError(message) }
    }
}
