import Foundation
import RexyClient

struct ProjectFileTarget {
    let root: URL
    let path: String
    let line: Int?
    var search: ProjectSearch?

    // A result can outlive a rename, a symlink change or the current project.
    func resolve(in project: URL?) -> URL? {
        guard project == root,
              let file = WorkspaceReference.file(path, root: root),
              file.path == root.appendingPathComponent(path).path,
              WorkspaceReference.isAvailable(file) else { return nil }
        return file
    }
}

extension DesktopModel {
    func openProjectFile(_ target: ProjectFileTarget) {
        let command: DesktopCommand = target.search == nil ? .quickOpen : .findInProject
        guard command.info(self).enabled,
              let file = target.resolve(in: root) else {
            error = "This file is no longer available in the current project."
            return
        }
        if let search = target.search {
            tabs.projectSearch = search
            // A visible tab may still show the version from before a disk edit.
            if commandFile == file { tabs.fileRevision = UUID() }
        }
        revealWorkspace()
        tabs.showFile(file, lines: target.line.map { $0...$0 })
    }
}

/// A sheet-local list of names. Scanning and ranking run off the UI actor.
struct ProjectFileIndex: Sendable {
    struct Entry: Identifiable, Sendable {
        let id: String
        let name: String
        let folder: String
        let key: String

        init(_ path: String) {
            id = path
            name = (path as NSString).lastPathComponent
            folder = (path as NSString).deletingLastPathComponent
            key = path.lowercased()
        }

        func score(_ term: String) -> Int? {
            let filename = name.lowercased()
            if key == term { return 0 }
            if filename == term { return 1 }
            if filename.hasPrefix(term) { return 2 }
            if filename.contains(term) { return 3 }
            if key.contains(term) { return 4 }
            if Self.matches(term, in: filename) { return 5 }
            return Self.matches(term, in: key) ? 6 : nil
        }

        private static func matches(_ term: String, in text: String) -> Bool {
            var rest = text[...]
            for letter in term where letter != " " {
                guard let index = rest.firstIndex(of: letter) else { return false }
                rest = rest[rest.index(after: index)...]
            }
            return true
        }
    }

    struct Query: Equatable, Sendable {
        let term: String
        let line: Int?

        // Changing a line number must not reset a manually selected match.
        var lookup: String { term.isEmpty && line != nil ? ":" : term }

        init(_ text: String) {
            var value = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if value.hasPrefix("./") { value.removeFirst(2) }
            if let colon = value.lastIndex(of: ":"), let number = Int(value[value.index(after: colon)...]), number > 0 {
                line = number
                value.removeSubrange(colon...)
            } else {
                line = nil
                if value.hasSuffix(":") { value.removeLast() }
            }
            term = value
        }
    }

    let entries: [Entry]
    let partial: Bool

    static func scan(_ root: URL, limit: Int = 50_000) async throws -> Self {
        let files = try await ProjectFiles.scan(root, limit: limit)
        return Self(entries: files.paths.map(Entry.init), partial: files.partial)
    }

    struct Results: Sendable {
        let rows: [Entry]
        let count: Int
    }

    func search(_ query: Query, recent: [String]) async throws -> Results {
        var ranks = [String: Int]()
        for (index, path) in recent.enumerated() where ranks[path] == nil { ranks[path] = index }
        var matches: [(Entry, Int, Int)] = []
        for entry in entries {
            try Task.checkCancellation()
            guard let score = query.term.isEmpty ? 0 : entry.score(query.term) else { continue }
            matches.append((entry, score, ranks[entry.id] ?? Int.max))
        }
        matches.sort { a, b in
            if a.1 != b.1 { return a.1 < b.1 }
            if a.2 != b.2 { return a.2 < b.2 }
            if a.0.id.utf8.count != b.0.id.utf8.count { return a.0.id.utf8.count < b.0.id.utf8.count }
            return a.0.key < b.0.key
        }
        return Results(rows: matches.prefix(100).map(\.0), count: matches.count)
    }
}
