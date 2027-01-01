import Foundation
import RexyClient

/// A review preference never schedules removal. Only independent copies outside bases qualify.
enum LibraryRetention: Int, CaseIterable {
    case keep = 0, month = 30, quarter = 90, year = 365

    var title: String {
        self == .keep ? "Keep everything" : "Review after \(rawValue) days"
    }

    func includes(_ entry: LibraryUsage.Entry, now: Date) -> Bool {
        guard self != .keep, entry.item.ownership == .saved, entry.bases.isEmpty,
              entry.canDelete, let date = entry.item.updatedAt else { return false }
        return now.timeIntervalSince(date) > Double(rawValue) * 86_400
    }
}

struct LibraryUsage: Sendable {
    struct Entry: Identifiable, Sendable {
        let item: LibraryItem
        let bytes: Int64
        let bases: [String]
        let missingChat: Bool
        let needsRecovery: Bool
        let incomplete: Bool

        var id: String { item.id }
        var canDelete: Bool { !needsRecovery && !incomplete }
    }

    let entries: [Entry]
    let other: Int64
    let incomplete: Bool
    var total: Int64 { entries.reduce(other) { $0 + $1.bytes } }

    struct Breakdown: Identifiable {
        let id: String
        let bytes: Int64
    }

    var types: [Breakdown] {
        let groups = Dictionary(grouping: entries, by: { $0.item.kind.rawValue })
        var rows = groups.map { name, items in Breakdown(id: name, bytes: items.reduce(0) { $0 + $1.bytes }) }
        if other > 0 { rows.append(Breakdown(id: "Other data", bytes: other)) }
        return rows.sorted { $0.bytes > $1.bytes }
    }

    var bases: [Breakdown] {
        var totals = [String: Int64]()
        for entry in entries {
            for name in entry.bases { totals[name, default: 0] += entry.bytes }
        }
        return totals.map { Breakdown(id: $0.key, bytes: $0.value) }.sorted { $0.bytes > $1.bytes }
    }

    static func size(_ bytes: Int64) -> String {
        if bytes < 1000 { return "\(bytes) B" }
        return ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }
}

extension LibraryStore {
    /// Count regular files in this connection's active Library. Never follow links
    /// into a project, read source files, or count base references as copies.
    func usage(saved: [LibraryItem], groups: [KnowledgeCollection], chats: Set<String>) throws -> LibraryUsage {
        try Self.lock.withLock {
            try prepare()
            let spanRoot = folder.standardizedFileURL
            var sizes = [String: Int64]()
            var incomplete = false
            guard let files = FileManager.default.enumerator(at: spanRoot,
                includingPropertiesForKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey],
                errorHandler: { _, _ in incomplete = true; return true }) else {
                throw ClientError("Cannot measure Library storage.")
            }
            for case let file as URL in files {
                try Task.checkCancellation()
                let info = try? file.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
                guard let info, info.isSymbolicLink != true else {
                    files.skipDescendants()
                    incomplete = true
                    continue
                }
                if info.isRegularFile == true, let size = info.fileSize {
                    sizes[file.standardizedFileURL.path] = Int64(size)
                }
            }

            var memberships = [String: [KnowledgeCollection]]()
            for group in groups {
                for key in group.members.keys { memberships[key, default: []].append(group) }
            }
            var entries = [LibraryUsage.Entry]()
            for item in saved {
                try Task.checkCancellation()
                guard let page = item.page, let date = item.saved else { continue }
                let digest = item.digest
                let directory = folder.appendingPathComponent(digest)
                var paths = [directory.appendingPathComponent("item.json"), pages.appendingPathComponent(page.filename)]
                if let asset = page.asset { paths.append(assets.appendingPathComponent(asset)) }
                let recovery = directory.appendingPathComponent("failed-save.json")
                let pending = sizes[recovery.standardizedFileURL.path] != nil
                if pending { paths.append(recovery) }
                let bytes = paths.compactMap { sizes.removeValue(forKey: $0.standardizedFileURL.path) }
                let names = memberships[digest, default: []].filter { $0.members[digest] == date }.map(\.name)
                entries.append(.init(item: item, bytes: bytes.reduce(0, +), bases: names,
                                     missingChat: item.availability(chats) == .missing, needsRecovery: pending,
                                     incomplete: bytes.count != paths.count))
            }
            entries.sort { $0.bytes == $1.bytes ? $0.item.name < $1.item.name : $0.bytes > $1.bytes }
            return LibraryUsage(entries: entries, other: sizes.values.reduce(0, +),
                                incomplete: incomplete || entries.contains(where: \.incomplete))
        }
    }
}
