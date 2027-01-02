import SwiftUI
import RexyClient

/// A drag carries no text or paths. Resolve it only against the base it came from.
struct OutlineDrag {
    let base: UUID
    let page: UUID
    let revision: String
}

/// Keep geometry out of view state so scrolling does not invalidate the outline.
final class OutlineTargets {
    var header = CGRect.zero
    var viewport = CGRect.zero
    var rows = [UUID: CGRect]()

    func target(at point: CGPoint, moving source: UUID) -> OutlineMove? {
        if header.contains(point) { return .parent(nil) }
        guard viewport.contains(point),
              let row = rows.first(where: { $0.value.contains(point) }), row.key != source else { return nil }
        return .parent(row.key)
    }
}

enum OutlineMove: Equatable {
    case parent(UUID?)
    case sibling(Int)
}

extension LibraryStore {
    /// Parentage travels with the page. Sibling order belongs to the individual base.
    func arrange(_ drag: OutlineDrag, move: OutlineMove, in scope: LibraryScope) throws -> LibraryChangeResult {
        try Self.lock.withLock {
            var groups = try collections()
            guard drag.base == scope.group.id, let index = groups.firstIndex(of: scope.group),
                  let item = scope.tree.pages[drag.page], var page = item.page,
                  page.revision == drag.revision, entry(item.digest)?.page == page else {
                throw ClientError("The page or base changed. Refresh Library before moving it.")
            }
            switch move {
            case .parent(let parent):
                guard item.kind != .image else { throw ClientError("Only text pages can change parent.") }
                guard parent != page.parent else { return LibraryChangeResult(groups: groups) }
                if let parent {
                    guard let target = scope.tree.pages[parent], target.kind != .image,
                          entry(target.digest)?.page == target.page else {
                        throw ClientError("Choose a current page in this base.")
                    }
                    try scope.tree.validateMove(drag.page, to: parent)
                }
                guard groups.filter({ $0.contains(item) }).count == 1 else {
                    throw ClientError("This page is shared. Change its parent in Properties to update every base.")
                }
                page.parent = parent
                let saved = try update(item, title: item.name, text: item.text, properties: page)
                return LibraryChangeResult(saved: [saved], groups: groups)
            case .sibling(let direction):
                guard let other = scope.outline.sibling(of: drag.page, direction: direction) else {
                    throw ClientError("There is no page in that direction.")
                }
                var order = scope.outline.rows.map(\.id)
                guard let a = order.firstIndex(of: drag.page), let b = order.firstIndex(of: other) else {
                    throw ClientError("Refresh Library before moving pages.")
                }
                order.swapAt(a, b)
                groups[index].pageOrder = order
                try writeCollections(groups)
                return LibraryChangeResult(groups: groups)
            }
        }
    }
}

extension PageOutline {
    func sibling(of id: UUID, direction: Int) -> UUID? {
        guard direction == -1 || direction == 1, var index = rows.firstIndex(where: { $0.id == id }) else { return nil }
        let depth = rows[index].depth
        index += direction
        while rows.indices.contains(index), rows[index].depth > depth { index += direction }
        guard rows.indices.contains(index), rows[index].depth == depth else { return nil }
        return rows[index].id
    }
}
