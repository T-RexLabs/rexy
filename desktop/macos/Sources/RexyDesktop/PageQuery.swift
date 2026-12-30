import Foundation

enum PageError: String, Error {
    case unavailable, invalid_query, stale_cursor, conflict, invalid_structure
    var message: String {
        switch self {
        case .unavailable: "Page or operation unavailable."
        case .invalid_query: "Check filter names, values and page IDs."
        case .stale_cursor: "Results changed. Start the search again."
        case .conflict: "The page changed. Read the current revision first."
        case .invalid_structure: "Check the page structure and properties."
        }
    }
}

/// The caller supplies only visible pages. Resolve ancestry before filtering
/// so a parent need not match the tags of its children.
struct PageQuery: Decodable {
    struct Tags: Decodable {
        var all: [String]?
        var any: [String]?
        var none: [String]?
    }
    var tags: Tags?
    var status: String?
    var parent: UUID?
    var under: UUID?
    var text: String?

    static func parse(_ input: String, tree: PageTree, tags: Set<String>, status: String?, under: UUID?) throws -> Self {
        var required = tags
        var result = Self(status: status, under: under)
        var words = [String]()
        var quoted = false
        var token = ""
        for char in input {
            if char == "\"" { quoted.toggle() }
            else if char.isWhitespace && !quoted {
                if !token.isEmpty { words.append(token); token = "" }
            } else { token.append(char) }
        }
        guard !quoted else { throw PageError.invalid_query }
        if !token.isEmpty { words.append(token) }
        var terms = [String]()
        for word in words {
            guard let separator = word.firstIndex(of: ":"), !word.contains("://") else {
                terms.append(word)
                continue
            }
            let value = String(word[word.index(after: separator)...])
            guard !value.isEmpty else { throw PageError.invalid_query }
            switch word[..<separator].lowercased() {
            case "tag": required.insert(value.lowercased())
            case "status" where result.status == nil || result.status?.lowercased() == value.lowercased():
                result.status = value
            case "under" where result.under == nil: result.under = try tree.resolve(value)
            case "parent" where result.parent == nil: result.parent = try tree.resolve(value)
            default: throw PageError.invalid_query
            }
        }
        result.tags = Tags(all: Array(required))
        if !terms.isEmpty { result.text = terms.joined(separator: " ") }
        return result
    }

    func apply(_ items: [LibraryItem], tree: PageTree, sort: String) throws -> [LibraryItem] {
        for id in [parent, under].compactMap({ $0 }) where tree.pages[id] == nil { throw PageError.unavailable }
        let branch = under.map { tree.branch($0).subtracting([$0]) }
        let all = Set((tags?.all ?? []).map { $0.lowercased() })
        let any = Set((tags?.any ?? []).map { $0.lowercased() })
        let none = Set((tags?.none ?? []).map { $0.lowercased() })
        guard ![all, any, none].contains(where: { $0.contains("") }),
              tags?.any?.isEmpty != true, text?.isEmpty != true else { throw PageError.invalid_query }
        let rows = items.filter { item in
            guard let page = item.page, parent == nil || page.parent == parent,
                  branch?.contains(page.id) != false, status == nil || page.status.lowercased() == status?.lowercased()
            else { return false }
            let values = Set(page.tags.map { $0.lowercased() })
            guard all.isSubset(of: values), any.isEmpty || !values.isDisjoint(with: any),
                  values.isDisjoint(with: none) else { return false }
            guard let text else { return true }
            return item.name.localizedCaseInsensitiveContains(text) || item.text.localizedCaseInsensitiveContains(text)
        }
        return rows.sorted { a, b in
            switch sort {
            case "title":
                let order = a.name.localizedStandardCompare(b.name)
                if order != .orderedSame { return order == .orderedAscending }
            case "relevance":
                if let text {
                    let left = a.name.localizedCaseInsensitiveContains(text)
                    if left != b.name.localizedCaseInsensitiveContains(text) { return left }
                }
            default:
                let left = a.modified ?? a.saved ?? .distantPast
                let right = b.modified ?? b.saved ?? .distantPast
                if left != right { return left > right }
            }
            return (a.page?.id.uuidString ?? a.id) < (b.page?.id.uuidString ?? b.id)
        }
    }
}

private extension PageTree {
    func resolve(_ value: String) throws -> UUID {
        if let id = UUID(uuidString: value), pages[id] != nil { return id }
        let hits = pages.filter { $0.value.name.lowercased() == value.lowercased() }
        guard hits.count == 1, let id = hits.first?.key else { throw PageError.invalid_query }
        return id
    }
}
