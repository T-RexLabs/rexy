import SwiftUI
import RexyClient

/// Range selection uses the order on screen, including pinned conversations.
struct SidebarSelection {
    private(set) var anchor: SidebarChat?
    private(set) var ids: Set<String> = []

    func applies(to url: URL, connection: String) -> Bool {
        anchor?.url == url && anchor?.connection == connection
    }

    mutating func extend(to target: SidebarChat, active: SidebarChat?, order: [String], toggle: Bool) {
        if !applies(to: target.url, connection: target.connection) {
            anchor = active
            if !applies(to: target.url, connection: target.connection) { anchor = nil }
            ids = []
        }
        if let anchor, !order.contains(anchor.id) { self.anchor = nil }
        guard let last = order.firstIndex(of: target.id) else { return }
        let first = anchor.flatMap { order.firstIndex(of: $0.id) } ?? last
        if toggle {
            if ids.isEmpty, let anchor { ids.insert(anchor.id) }
            ids.formIntersection(order)
            ids.formSymmetricDifference([target.id])
            anchor = target
        } else {
            if anchor == nil { anchor = target }
            ids = Set(order[min(first, last)...max(first, last)])
        }
        if ids.isEmpty { anchor = nil }
    }
}
