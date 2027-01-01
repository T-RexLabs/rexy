import Foundation
import RexyClient

/// Resolve relationships only inside the supplied membership snapshot.
struct PageTree {
    private(set) var pages = [UUID: LibraryItem]()
    private var children = [UUID: [UUID]]()
    private var outgoing = [UUID: Set<UUID>]()
    private var incoming = [UUID: Set<UUID>]()
    private(set) var broken = [UUID: Set<String>]()
    private(set) var issues = Set<String>()

    init(_ items: [LibraryItem]) {
        for item in items {
            guard let page = item.page else { continue }
            if pages.updateValue(item, forKey: page.id) != nil { issues.insert("Duplicate page ID") }
            if let parent = page.parent { children[parent, default: []].append(page.id) }
        }
        var checked = Set<UUID>()
        for (id, item) in pages {
            var path = Set<UUID>()
            var current: UUID? = id
            while let next = current, !checked.contains(next) {
                guard path.insert(next).inserted else { issues.insert("Parent cycle"); break }
                guard let page = pages[next]?.page else { issues.insert("Parent outside this base"); break }
                current = page.parent
            }
            checked.formUnion(path)
            guard item.kind != .code, item.kind != .diagram, item.text.contains("](") else { continue }
            for link in Self.references(in: item.text) {
                guard let target = UUID(uuidString: String(link.prefix(36))), let page = pages[target]?.page,
                      link.hasSuffix(".md") || page.asset == link else {
                    broken[id, default: []].insert(link)
                    issues.insert("Broken page link")
                    continue
                }
                outgoing[id, default: []].insert(target)
                incoming[target, default: []].insert(id)
            }
        }
    }

    /// Do not turn sample links in fenced code into graph edges or health warnings.
    private static func references(in text: String) -> [String] {
        var links = [String]()
        var fence = PageFence()
        for line in text.split(whereSeparator: \.isNewline) {
            if !fence.consumes(line), line.contains("](") {
                for match in line.matches(of: #/\]\((?:\.\/)?([a-fA-F0-9-]{36}\.md)(?:#[^)]*)?\)/#) {
                    links.append(String(match.1))
                }
                if let image = line.wholeMatch(of: #/!\[.*\]\(assets\/([a-fA-F0-9-]{36}\.(?:png|jpeg|webp|gif))\)/#) {
                    links.append(String(image.1))
                }
            }
        }
        return links
    }

    private func sorted(_ ids: some Sequence<UUID>) -> [LibraryItem] {
        ids.compactMap { pages[$0] }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    func subpages(_ id: UUID) -> [LibraryItem] { sorted(children[id] ?? []) }
    func links(_ id: UUID) -> [LibraryItem] { sorted(outgoing[id] ?? []) }
    func backlinks(_ id: UUID) -> [LibraryItem] { sorted(incoming[id] ?? []) }

    func ancestors(_ id: UUID) -> [LibraryItem] {
        var path = [LibraryItem]()
        var visited: Set<UUID> = [id]
        var cursor = id
        while let parent = pages[cursor]?.page?.parent, visited.insert(parent).inserted, let item = pages[parent] {
            path.append(item)
            cursor = parent
        }
        return path.reversed()
    }

    func validateMove(_ id: UUID, to parent: UUID) throws {
        var visited: Set<UUID> = [id]
        var cursor: UUID? = parent
        while let key = cursor {
            guard visited.insert(key).inserted else { throw ClientError("A page cannot be its own ancestor.") }
            guard let page = pages[key]?.page else { throw ClientError("Parent page unavailable.") }
            cursor = page.parent
        }
    }

    func branch(_ id: UUID) -> Set<UUID> {
        guard pages[id] != nil else { return [] }
        var ids = Set<UUID>()
        var queue = [id]
        while let key = queue.popLast() {
            if ids.insert(key).inserted { queue += children[key] ?? [] }
        }
        return ids
    }

    func sources(_ id: UUID, descendants: Bool) -> Set<String> {
        let ids = descendants ? branch(id) : [id]
        return Set(ids.compactMap { pages[$0] }.filter { $0.kind != .image && !$0.text.isEmpty }.map(\.digest))
    }
}
