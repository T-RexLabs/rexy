import Foundation

/// A display-only forest. Break one edge per cycle without rewriting the Markdown.
struct PageOutline {
    struct Row: Identifiable {
        let id: UUID
        let depth: Int
        let label: String
        let issue: String?
        let hasChildren: Bool
    }

    private(set) var rows = [Row]()
    private(set) var parents = [UUID: UUID]()
    private(set) var branches = Set<UUID>()

    init(_ tree: PageTree, order: [UUID]? = nil) {
        let pages = tree.pages
        var issues = [UUID: String]()
        var visited = Set<UUID>()
        for (id, item) in pages {
            guard let parent = item.page?.parent else { continue }
            if pages[parent] == nil { issues[id] = "Parent unavailable" }
            else { parents[id] = parent }
        }
        for id in pages.keys where !visited.contains(id) {
            var path = [UUID]()
            var cursor: UUID? = id
            while let next = cursor, visited.insert(next).inserted {
                path.append(next)
                cursor = parents[next]
            }
            if let cursor, let start = path.firstIndex(of: cursor),
               let root = path[start...].min() {
                parents[root] = nil
                for member in path[start...] { issues[member] = "Parent cycle" }
            }
        }

        var rank = [UUID: Int]()
        for id in order ?? [] where rank[id] == nil { rank[id] = rank.count }
        let sorted = pages.keys.sorted { a, b in
            let left = rank[a] ?? Int.max
            let right = rank[b] ?? Int.max
            if left != right { return left < right }
            let order = (pages[a]?.name ?? "").localizedStandardCompare(pages[b]?.name ?? "")
            return order == .orderedSame ? a < b : order == .orderedAscending
        }
        let siblings = Dictionary(grouping: sorted) { parents[$0] }
        let duplicates = Dictionary(grouping: sorted) { pages[$0]?.name ?? "" }
        var pending = (siblings[nil] ?? []).reversed().map { ($0, 0) }
        while let (id, depth) = pending.popLast() {
            guard let page = pages[id] else { continue }
            let children = siblings[id] ?? []
            if !children.isEmpty { branches.insert(id) }
            let label = duplicates[page.name]?.count == 1 ? page.name : page.name + " · " + id.uuidString.prefix(6)
            rows.append(Row(id: id, depth: depth, label: label, issue: issues[id], hasChildren: !children.isEmpty))
            pending.append(contentsOf: children.reversed().map { ($0, depth + 1) })
        }
    }

    func ancestors(of id: UUID) -> [UUID] {
        var path = [UUID]()
        var current = id
        while let parent = parents[current] {
            path.append(parent)
            current = parent
        }
        return path.reversed()
    }

    func visible(expanding expanded: Set<UUID>) -> [Row] {
        var depth = 0
        return rows.filter { row in
            guard row.depth <= depth else { return false }
            depth = row.depth + (expanded.contains(row.id) ? 1 : 0)
            return true
        }
    }
}
