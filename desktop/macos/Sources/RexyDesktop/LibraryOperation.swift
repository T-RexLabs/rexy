import CryptoKit
import Foundation

typealias PageResult = [String: Any]

/// Reject unknown, null and irrelevant fields. In particular a misspelled
/// filter must never turn a constrained request into a list of all pages.
struct LibraryOperation: Decodable {
    let version: Int
    let operation: String
    let base, page, parent: UUID?
    let filter: PageQuery?
    let properties, tags: [String]?
    let text, revision, section, cursor, sort, direction: String?
    let limit, offset, length, depth: Int?
    let title, body, status, description, expected_revision: String?

    private static let fields: [String: Set<String>] = [
        "discover": [], "list": ["filter"], "query": ["filter"], "tags": ["filter"],
        "links": ["page", "direction"], "outline": ["page", "depth"],
        "find": ["text", "filter"], "retrieve": ["text", "filter"],
        "read": ["page", "revision", "offset", "length", "section"],
        "save": ["title", "body", "parent", "tags", "status", "description"],
        "edit": ["page", "expected_revision", "body"],
        "metadata": ["page", "expected_revision", "tags", "status", "description", "title"],
        "move": ["page", "expected_revision", "parent"]
    ]

    static func parse(_ raw: String, write: Bool) throws -> Self {
        let data = Data(raw.utf8)
        guard data.count <= 32768, let input = try JSONSerialization.jsonObject(with: data) as? PageResult,
              let request = try? JSONDecoder().decode(Self.self, from: data), request.version == 1,
              var keys = fields[request.operation], (1...100).contains(request.limit ?? 20),
              ["updated", "title", "relevance"].contains(request.sort ?? "updated"),
              Set(request.properties ?? []).isSubset(of: ["parent", "tags", "status", "description"])
        else { throw PageError.invalid_query }
        let op = request.operation
        guard write == ["save", "edit", "move", "metadata"].contains(op) else { throw PageError.unavailable }
        if op != "discover" {
            guard request.base != nil else { throw PageError.invalid_query }
            keys.insert("base")
            if !write && op != "read" { keys.formUnion(["limit", "cursor", "properties", "sort"]) }
        }
        if op == "move", input["parent"] == nil { throw PageError.invalid_query }
        keys.formUnion(["version", "operation"])
        guard input.allSatisfy({ keys.contains($0.key) && (!($0.value is NSNull) || $0.key == "parent") })
        else { throw PageError.invalid_query }
        if let filter = input["filter"] as? PageResult {
            guard filter.allSatisfy({ ["tags", "status", "text", "parent", "under"].contains($0.key) && !($0.value is NSNull) })
            else { throw PageError.invalid_query }
            if let tags = filter["tags"] as? PageResult {
                guard !tags.isEmpty, tags.allSatisfy({ ["all", "any", "none"].contains($0.key) && !($0.value is NSNull) })
                else { throw PageError.invalid_query }
            }
        }
        return request
    }

    func summary(_ item: LibraryItem, tree: PageTree) -> PageResult {
        guard let page = item.page else { return [:] }
        var result: PageResult = ["id": page.id.uuidString, "title": item.name, "revision": page.revision]
        for field in properties ?? [] {
            switch field {
            case "tags": result[field] = page.tags
            case "status": result[field] = page.status
            case "description": result[field] = page.description
            case "parent":
                if let parent = page.parent, tree.pages[parent] != nil { result[field] = parent.uuidString }
            default: break
            }
        }
        return result
    }

    func search(_ group: KnowledgeCollection, tree: PageTree, raw: String, semantic: Bool) throws -> PageResult {
        let order = sort ?? "updated"
        var scope = Array(tree.pages.values)
        if ["links", "outline", "read"].contains(operation) {
            guard let page, let item = tree.pages[page] else { throw PageError.unavailable }
            if operation == "read" { return try read(item, tree: tree) }
            if operation == "links" {
                guard direction == "in" || direction == "out" else { throw PageError.invalid_query }
                scope = direction == "in" ? tree.backlinks(page) : tree.links(page)
            } else {
                let levels = depth ?? 1
                guard (1...32).contains(levels) else { throw PageError.invalid_query }
                scope = scope.filter { candidate in
                    guard let id = candidate.page?.id else { return false }
                    return tree.ancestors(id).suffix(levels).contains { $0.page?.id == page }
                }
            }
        }
        let matches = try (filter ?? PageQuery()).apply(scope, tree: tree, sort: order)
        let rows: [PageResult]
        switch operation {
        case "tags":
            var counts = [String: Int]()
            for item in matches {
                for tag in Set(item.page?.tags.map { $0.lowercased() } ?? []) { counts[tag, default: 0] += 1 }
            }
            rows = counts.keys.sorted().map { ["tag": $0, "count": counts[$0] ?? 0] }
        case "find", "retrieve":
            rows = try passages(matches, tree: tree, group: group, semantic: semantic)
        default:
            rows = matches.map { summary($0, tree: tree) }
        }
        return try paginate(rows, tree: tree, raw: raw)
    }

    private func paginate(_ rows: [PageResult], tree: PageTree, raw: String) throws -> PageResult {
        var input = try JSONSerialization.jsonObject(with: Data(raw.utf8)) as? PageResult ?? [:]
        input.removeValue(forKey: "cursor")
        input["scope"] = tree.pages.values.compactMap { $0.page?.revision }.sorted()
        let fingerprint = SHA256.hash(data: try JSONSerialization.data(withJSONObject: input, options: .sortedKeys))
        func token(_ index: Int) -> String {
            Data(SHA256.hash(data: Data(fingerprint) + Data(String(index).utf8))).base64EncodedString()
        }
        var start = 0
        if let cursor {
            guard let index = rows.indices.first(where: { token($0) == cursor }) else { throw PageError.stale_cursor }
            start = index
        }
        var batch = [PageResult]()
        var remaining = 24000
        for row in rows.dropFirst(start).prefix(limit ?? 20) {
            remaining -= try JSONSerialization.data(withJSONObject: row).count + 1
            if remaining < 0 { break }
            batch.append(row)
        }
        guard !batch.isEmpty || rows.isEmpty else { throw PageError.invalid_structure }
        var result: PageResult = ["items": batch]
        let end = start + batch.count
        if end < rows.count { result["next_cursor"] = token(end) }
        return result
    }

    private func passages(_ pages: [LibraryItem], tree: PageTree, group: KnowledgeCollection, semantic: Bool) throws -> [PageResult] {
        guard let text, !text.isEmpty, text.utf8.count <= 4096 else { throw PageError.invalid_query }
        func hit(_ item: LibraryItem, _ range: Range<String.Index>) -> PageResult {
            var value = summary(item, tree: tree)
            value["offset"] = item.text[..<range.lowerBound].utf8.count
            value["length"] = item.text[range].utf8.count
            value["text"] = String(item.text[range])
            return value
        }
        if operation == "find" {
            return pages.compactMap { item in
                guard let range = item.text.range(of: text, options: [.literal, .caseInsensitive]) else { return nil }
                let start = item.text.index(range.lowerBound, offsetBy: -100, limitedBy: item.text.startIndex) ?? item.text.startIndex
                let end = item.text.index(range.upperBound, offsetBy: 200, limitedBy: item.text.endIndex) ?? item.text.endIndex
                return hit(item, start..<end)
            }
        }
        guard pages.reduce(0, { $0 + $1.text.utf8.count }) <= 4 << 20 else { throw PageError.invalid_query }
        let vectors = semantic ? WordVectors.english() : nil
        let index = try KnowledgeIndex(pages: pages, group: group, vectors: vectors)
        return index.rank(text, vectors: vectors).compactMap { rank in
            let passage = index.passages[rank.position]
            guard let range = passage.item.text.range(of: passage.excerpt, options: .literal) else { return nil }
            return hit(passage.item, range)
        }
    }

    private func read(_ item: LibraryItem, tree: PageTree) throws -> PageResult {
        guard let revision, revision == item.page?.revision else { throw PageError.conflict }
        let body = item.text
        var start = offset ?? 0
        var end = body.utf8.count
        if let section {
            guard offset == nil, length == nil else { throw PageError.invalid_query }
            let headings = body.matches(of: #/(?m)^ {0,3}(#{1,6})[ \t]+([^\r\n]+)/#)
            let hits = headings.filter { $0.2.trimmingCharacters(in: .whitespaces) == section }
            guard hits.count == 1, let match = hits.first else { throw PageError.invalid_query }
            start = body[..<match.range.lowerBound].utf8.count
            if let next = headings.first(where: { $0.range.lowerBound > match.range.lowerBound && $0.1.count <= match.1.count }) {
                end = body[..<next.range.lowerBound].utf8.count
            }
        }
        guard (0...end).contains(start), (1...4096).contains(length ?? 4096) else { throw PageError.invalid_query }
        let bytes = Data(body.utf8)
        var stop = min(end, start + (length ?? 4096))
        if length == nil {
            while stop > start && stop < end && bytes[stop] & 0xC0 == 0x80 { stop -= 1 }
        }
        guard let passage = String(data: bytes[start..<stop], encoding: .utf8) else { throw PageError.invalid_query }
        var value = summary(item, tree: tree)
        value["offset"] = start
        value["length"] = stop - start
        value["text"] = passage
        if stop < end { value["next_offset"] = stop }
        return value
    }
}
