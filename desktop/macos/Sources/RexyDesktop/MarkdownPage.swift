import CryptoKit
import Foundation
import RexyClient
import Yams

struct PageProperties: Codable, Equatable, Sendable {
    var id = UUID()
    var parent: UUID?
    var tags = [String]()
    var status = ""
    var description = ""
    var revision = ""
    var asset: String?

    var filename: String { id.uuidString.lowercased() + ".md" }
    var imageLink: String { asset.map { "![Image](assets/\($0))\n\n" } ?? "" }
}

/// Keep YAML out of the searchable body. Edit the existing mapping so other editors' fields survive.
struct MarkdownPage {
    var fields: Node = [:]
    var body: String
    let revision: String
    let original: Data

    init(_ data: Data) throws {
        guard let source = String(data: data, encoding: .utf8) else {
            throw ClientError("Use UTF-8 for Markdown pages.")
        }
        original = data
        revision = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        body = source
        guard source.hasPrefix("---"), source.prefix(while: { !$0.isNewline }) == "---",
              let first = source.firstIndex(where: \.isNewline) else { return }
        var rest = source[source.index(after: first)...]
        var yaml = ""
        while !rest.isEmpty {
            let line = rest.prefix(while: { !$0.isNewline })
            guard line.utf8.count <= 32_768 else { break }
            rest = rest.dropFirst(line.count)
            if !rest.isEmpty { rest = rest.dropFirst() }
            if line == "---" || line == "..." {
                // Bound the tree before composition. Anchors could expand a small header exponentially.
                guard yaml.filter({ "[{".contains($0) }).count <= 128,
                      yaml.split(separator: "\n").count <= 512,
                      !yaml.contains(#/(?m)(?:^|:\s*|-\s+|[\[,]\s*)[\*&][\w-]+/#),
                      let root = try? compose(yaml: yaml), let mapping = root.mapping,
                      Set(mapping.keys.compactMap(\.string)).count == mapping.count else {
                    throw ClientError("Invalid or duplicate frontmatter fields. Check the YAML header.")
                }
                fields = root
                body = String(rest)
                return
            }
            yaml += line + "\n"
            guard yaml.utf8.count <= 32_768 else { break }
        }
        throw ClientError("Missing or oversized YAML header. Check the closing --- line.")
    }

    private func scalar(_ key: String) throws -> String? {
        guard let node = fields[key] else { return nil }
        guard let value = node.string else { throw ClientError("Invalid \(key) in page header.") }
        return value
    }

    private func uuid(_ key: String) throws -> UUID? {
        guard let raw = try scalar(key) else { return nil }
        guard let id = UUID(uuidString: raw) else { throw ClientError("Invalid \(key) UUID in page header.") }
        return id
    }

    func read(into item: inout LibraryItem, importing: Bool = false) throws {
        var page = PageProperties()
        if let id = try uuid("id") { page.id = id }
        else if !importing { throw ClientError("Page ID is missing.") }
        if let expected = item.page, expected.id != page.id {
            throw ClientError("Page ID changed or duplicated. Restore the original ID.")
        }
        page.parent = try uuid("parent")
        page.description = try scalar("description") ?? ""
        page.status = try scalar("status") ?? ""
        if let tags = fields["tags"] {
            guard let list = tags.sequence else { throw ClientError("Use a list for tags.") }
            page.tags = try list.map {
                guard let tag = $0.string, !tag.isEmpty else { throw ClientError("Invalid tag.") }
                return tag
            }
        }
        if let title = try scalar("title") {
            guard !title.isEmpty, !title.contains(where: \.isNewline) else { throw ClientError("Invalid page title.") }
            item.name = title
        } else if !importing { throw ClientError("Page title is missing.") }
        if let kind = try scalar("rexy_kind"), kind != item.kind.rawValue {
            throw ClientError("The page type changed. Restore the original rexy_kind.")
        }
        if let updated = try scalar("updated") {
            item.modified = ISO8601DateFormatter().date(from: updated)
        }
        page.asset = try scalar("asset")
        if let asset = page.asset {
            guard ["png", "jpeg", "webp", "gif"].contains(where: { asset == page.id.uuidString.lowercased() + "." + $0 }),
                  body.hasPrefix(page.imageLink) else { throw ClientError("Invalid image reference.") }
        }
        guard (item.kind == .image) == (page.asset != nil), page.asset == item.page?.asset || importing else {
            throw ClientError("Image reference changed.")
        }
        item.text = String(body.dropFirst(page.imageLink.count))
        guard item.text.utf8.count <= FileSnapshot.textLimit else { throw ClientError("Page exceeds 1 MiB.") }
        page.revision = revision
        item.page = page
    }

    func encoded(_ item: LibraryItem) throws -> Data {
        guard let page = item.page else { throw ClientError("Missing page identity.") }
        // Node ignores nil assignments. Mapping removes the key when moving to the root.
        guard var yaml = fields.mapping else { throw ClientError("Invalid page header.") }
        func value(_ string: String) -> Node { Node(string, .implicit, .doubleQuoted) }
        let clock = ISO8601DateFormatter()
        yaml["id"] = value(page.id.uuidString.lowercased())
        yaml["title"] = value(item.name)
        yaml["rexy_kind"] = value(item.kind.rawValue)
        yaml["parent"] = page.parent.map { value($0.uuidString.lowercased()) }
        yaml["description"] = value(page.description)
        yaml["status"] = value(page.status)
        yaml["tags"] = Node(page.tags.map(value))
        yaml["asset"] = page.asset.map(value)
        if yaml["created"] == nil { yaml["created"] = value(clock.string(from: item.saved ?? Date())) }
        yaml["updated"] = value(clock.string(from: item.modified ?? item.saved ?? Date()))
        let header = try serialize(node: .mapping(yaml), width: -1, allowUnicode: true)
        return Data(("---\n" + header + "---\n" + page.imageLink + item.text).utf8)
    }
}

extension LibraryItem {
    var pageLink: String? {
        guard let page else { return nil }
        return Self.markdownLink(label: name, filename: page.filename)
    }

    static func markdownLink(label name: String, filename: String) -> String {
        let label = name.replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "[", with: "\\[").replacingOccurrences(of: "]", with: "\\]")
        return "[\(label)](\(filename))"
    }
}
