import Foundation

/// One membership snapshot drives search, breadcrumbs, links and Ask.
/// A saved copy can belong to several bases. Its chat origin grants no membership.
final class LibraryScope {
    let group: KnowledgeCollection
    let members: [LibraryItem]
    let tree: PageTree
    lazy var outline = PageOutline(tree, order: group.pageOrder)
    let available: Set<String>

    init(_ group: KnowledgeCollection, items: [LibraryItem]) {
        self.group = group
        members = items.filter(group.contains)
        tree = PageTree(members)
        available = Set(members.filter { $0.kind != .image && !$0.text.isEmpty }.map(\.digest))
    }
}

struct LibraryFilters: Equatable {
    var query = ""
    var project: String?
    var kind: LibraryItem.Kind?
    var filter: UUID?
    var tags = Set<String>()
    var under: UUID?
    var status: String?
    var ownership: LibraryOwnership?
    var source: LibrarySource?
    var availability: LibraryAvailability?
    var created = LibraryPeriod.any
    var modified = LibraryPeriod.any
    var sort = LibrarySort.recent

    func results(_ items: [LibraryItem], scope: LibraryScope?, adding: Bool, chats: Set<String> = [], now: Date = Date()) throws -> [LibraryItem] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidates: [LibraryItem]
        if let scope, !adding {
            // Local references never become model filters. Resolve ancestors before narrowing rows.
            let reference = term.hasPrefix("rexy-item#")
            let parsed = try PageQuery.parse(reference ? "" : term, tree: scope.tree,
                                             tags: tags, status: status, under: under)
            let members = reference ? scope.members.filter { $0.matches(term) } : scope.members
            candidates = try parsed.apply(members, tree: scope.tree, sort: sort == .title ? "title" : "updated")
        } else {
            candidates = items.filter { item in
                if adding && scope?.group.contains(item) != false { return false }
                return item.matches(term)
            }
        }
        let createdRange = created.interval(now)
        let modifiedRange = modified.interval(now)
        let rows = candidates.filter { item in
            guard project == nil || project == item.projectKey, kind == nil || kind == item.kind,
                  ownership == nil || ownership == item.ownership,
                  source == nil || source == item.sourceKind,
                  availability == nil || availability == item.availability(chats),
                  createdRange.contains(item.createdAt), modifiedRange.contains(item.updatedAt) else { return false }
            if scope == nil || adding {
                if let status, item.page?.status.lowercased() != status.lowercased() { return false }
                if !tags.isEmpty && !tags.isSubset(of: Set(item.page?.tags.map { $0.lowercased() } ?? [])) { return false }
            }
            return true
        }
        if scope != nil, !adding, sort == .title || sort == .recent { return rows }
        switch sort {
        case .size: return rows.sorted { $0.text.utf8.count > $1.text.utf8.count }
        case .created: return rows.sorted { ($0.createdAt ?? .distantPast) > ($1.createdAt ?? .distantPast) }
        case .recent: return rows.sorted {
            ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast)
        }
        case .title: return rows.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        }
    }
}

struct LibraryResults {
    let id = UUID()
    let rows: [LibraryItem]
    let invalid: Bool
    let visible: Set<String>
    private let keys: [String]

    func selected(_ selection: Set<String>) -> [LibraryItem] {
        guard !selection.isEmpty else { return [] }
        return rows.indices.compactMap { selection.contains(keys[$0]) ? rows[$0] : nil }
    }

    init(_ rows: [LibraryItem], scope: LibraryScope?, invalid: Bool = false) {
        self.rows = rows
        self.invalid = invalid
        keys = rows.map(\.digest)
        visible = scope?.available.intersection(keys) ?? []
    }
}

/// Keep expensive projections out of scroll and model update callbacks.
/// Replace the snapshot on any local edit, membership change or disk refresh.
@MainActor
final class LibraryCatalog {
    let saved: [LibraryItem]
    let groups: [KnowledgeCollection]
    let items: [LibraryItem]
    let chats: Set<String>
    lazy var projects = LibraryProject.choices(items)
    lazy var projectLabels = Dictionary(uniqueKeysWithValues: projects.map { ($0.id, $0.label) })
    private var scopes = [UUID: LibraryScope]()
    private var last: (filters: LibraryFilters, base: UUID?, adding: Bool, result: LibraryResults)?

    init(saved: [LibraryItem] = [], linked: [LibraryItem] = [], groups: [KnowledgeCollection] = [], chats: Set<String> = []) {
        self.saved = saved
        self.groups = groups
        items = Self.merged(saved: saved, linked: linked)
        self.chats = chats
    }

    nonisolated static func merged(saved: [LibraryItem], linked: [LibraryItem]) -> [LibraryItem] {
        var ids = Set(saved.map(\.id))
        return saved + linked.filter { ids.insert($0.id).inserted }
    }

    func scope(_ id: UUID?) -> LibraryScope? {
        guard let id else { return nil }
        if let scope = scopes[id] { return scope }
        guard let group = groups.first(where: { $0.id == id }) else { return nil }
        let scope = LibraryScope(group, items: saved)
        scopes[id] = scope
        return scope
    }

    func results(_ location: LibraryLocation) -> LibraryResults {
        let filters = location.filters
        let id = location.base ?? filters.filter
        if let last, last.filters == filters, last.base == id, last.adding == location.adding { return last.result }
        let scope = scope(id)
        guard id == nil || scope != nil else { return LibraryResults([], scope: nil, invalid: true) }
        let rows = try? filters.results(items, scope: scope, adding: location.adding, chats: chats)
        let result = LibraryResults(rows ?? [], scope: location.adding ? nil : scope, invalid: rows == nil)
        last = (filters, id, location.adding, result)
        return result
    }
}
