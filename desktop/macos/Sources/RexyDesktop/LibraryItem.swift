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
    let project: String
    let conversation: String
    var name: String
    let text: String
    var saved: Date?

    var reference: String { "\(origin)/\(sequence)" }
    var id: String { "\(reference)/\(kind.rawValue)/\(part)" }
    var digest: String { SHA256.hash(data: Data(id.utf8)).map { String(format: "%02x", $0) }.joined() }
    var locator: String { "rexy-item#" + digest }

    var diagram: String? {
        guard kind == .diagram, let start = text.firstIndex(of: "\n"), text.hasSuffix("```") else { return nil }
        return String(text[text.index(after: start)...].dropLast(3))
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
            return FileSnapshot(name, kind: "Image", fixed: Annotation(tabID: UUID(), image: image, label: name))
        }
        // Reuse only what was shared. Never reinterpret an old project path as a new file grant.
        return try FileSnapshot(name, kind: "Text", parts: [DocumentPart("Full text", text)])
    }
}

struct LibraryOrigin {
    let chat: SidebarChat
    let project: String
    let title: String
    var activity: Date?

    func item(_ sequence: Int64, _ kind: LibraryItem.Kind, _ name: String,
              _ text: String, part: Int = 0) -> LibraryItem {
        LibraryItem(origin: chat.reference, sequence: sequence, part: part, kind: kind, project: project,
                    conversation: title, name: String(name.prefix(100)), text: text)
    }

    func linked(_ event: Event, previous: [EarlierChat]) -> [LibraryItem] {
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
    let folder: URL

    init(sessions: URL, connection: String) {
        let scope = SHA256.hash(data: Data(connection.utf8)).map { String(format: "%02x", $0) }.joined()
        folder = sessions.appendingPathComponent("Library").appendingPathComponent(scope)
    }

    private func directory(_ item: LibraryItem) -> URL { folder.appendingPathComponent(item.digest) }

    func entry(_ digest: String) -> LibraryItem? {
        guard digest.count == 64, digest.allSatisfy(\.isHexDigit) else { return nil }
        let url = folder.appendingPathComponent(digest)
        let metadata = url.appendingPathComponent("item.json")
        guard (try? url.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              (try? metadata.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              let data = try? Data(contentsOf: metadata),
              let item = try? JSONDecoder().decode(LibraryItem.self, from: data),
              item.saved != nil, item.digest == url.lastPathComponent else { return nil }
        return item
    }

    func entries() throws -> (items: [LibraryItem], incomplete: Bool) {
        let files = FileManager.default
        guard files.fileExists(atPath: folder.path) else { return ([], false) }
        let urls = try files.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.isSymbolicLinkKey],
                                                options: .skipsHiddenFiles)
        var incomplete = false
        let items = urls.compactMap { url -> LibraryItem? in
            guard url.lastPathComponent.count == 64, url.lastPathComponent.allSatisfy(\.isHexDigit) else { return nil }
            guard let item = entry(url.lastPathComponent) else {
                incomplete = true
                return nil
            }
            return item
        }.sorted { ($0.saved ?? .distantPast) > ($1.saved ?? .distantPast) }
        return (items, incomplete)
    }

    func save(_ item: LibraryItem, image: String?) throws -> LibraryItem {
        let files = FileManager.default
        let destination = directory(item)
        guard !files.fileExists(atPath: destination.path) else { throw ClientError("Already saved in Library.") }
        let staging = folder.appendingPathComponent("." + UUID().uuidString)
        try files.createDirectory(at: staging, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? files.removeItem(at: staging) }
        var copy = item
        copy.saved = Date()
        if item.kind == .image {
            guard let image else { throw ClientError("The original image is unavailable.") }
            try Data(image.utf8).write(to: staging.appendingPathComponent("image"))
        }
        try JSONEncoder().encode(copy).write(to: staging.appendingPathComponent("item.json"))
        try files.moveItem(at: staging, to: destination)
        return copy
    }

    func image(_ item: LibraryItem) throws -> String {
        let url = directory(item).appendingPathComponent("image")
        guard try url.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink == false else {
            throw ClientError("This image is unavailable.")
        }
        return try String(contentsOf: url, encoding: .utf8)
    }

    func delete(_ item: LibraryItem) throws {
        guard item.saved != nil else { throw ClientError("Linked items belong to their original conversation.") }
        let key = item.digest
        guard entry(key)?.saved == item.saved else { throw ClientError("This saved copy has changed.") }
        var groups = try collections()
        if groups.contains(where: { $0.members[key] != nil }) {
            for i in groups.indices { groups[i].members[key] = nil }
            try writeCollections(groups)
        }
        try FileManager.default.removeItem(at: directory(item))
    }
}
