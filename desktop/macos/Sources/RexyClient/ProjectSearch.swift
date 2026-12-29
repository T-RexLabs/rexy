import Foundation

/// One row per matching line. Only a short excerpt survives the file scan.
package struct ProjectSearch: Equatable, Sendable {
    package struct Hit: Identifiable, Equatable, Sendable {
        package var id: String { "\(path):\(line)" }
        package let path: String
        package let line: Int
        package let before: String
        package let match: String
        package let after: String
    }

    package struct Results: Sendable {
        package var hits: [Hit] = []
        package var partial: Bool

        package init(partial: Bool = false) {
            self.partial = partial
        }
    }

    package let text: String
    package let caseSensitive: Bool
    package var empty: Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    package init(text: String = "", caseSensitive: Bool = false) {
        self.text = text
        self.caseSensitive = caseSensitive
    }

    package func run(in root: URL, sourceOnly: Bool = false, byteLimit: Int = 32 * 1024 * 1024) async throws -> Results {
        guard !empty else { return Results() }
        let files = try await ProjectFiles.scan(root, limit: sourceOnly ? 10_000 : 50_000)
        let directory = try SearchDirectory(root)
        var remaining = byteLimit
        var results = Results(partial: files.partial)
        let limit = sourceOnly ? 30 : 100
        for path in files.paths.sorted() {
            try Task.checkCancellation()
            if sourceOnly {
                let ext = (path as NSString).pathExtension.lowercased()
                guard Syntax.languages[ext] != nil || ["vue","svelte","astro","md","mdx"].contains(ext) else { continue }
            }
            guard remaining > 0 else {
                results.partial = true
                break
            }
            let content: String
            do {
                guard let decoded = try directory.read(path, remaining: &remaining) else { continue }
                content = decoded
            } catch {
                results.partial = true
                continue
            }
            guard content.range(of: text, options: options) != nil else { continue }
            let lines = content.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
            for (index, line) in lines.enumerated() {
                try Task.checkCancellation()
                guard let hit = excerpt(line, path: path, number: index + 1) else { continue }
                if results.hits.count == limit {
                    results.partial = true
                    return results
                }
                results.hits.append(hit)
                if sourceOnly { break }
            }
        }
        return results
    }

    package func isCurrent(_ hit: Hit, in root: URL) async -> Bool {
        guard !Task.isCancelled, Workspace.projectRoot(root).path == root.path else { return false }
        var remaining = 1_048_576
        guard let content = try? SearchDirectory(root).read(hit.path, remaining: &remaining) else { return false }
        let lines = content.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        guard lines.indices.contains(hit.line - 1) else { return false }
        return excerpt(lines[hit.line - 1], path: hit.path, number: hit.line) == hit
    }

    private var options: String.CompareOptions { caseSensitive ? [.literal] : [.literal, .caseInsensitive] }

    private func excerpt(_ line: String, path: String, number: Int) -> Hit? {
        guard let found = line.range(of: text, options: options) else { return nil }
        let prefix = line[..<found.lowerBound].suffix(32)
        let suffix = line[found.upperBound...].prefix(96)
        let before = (prefix.startIndex == line.startIndex ? "" : "…") + prefix
        let after = suffix + (suffix.endIndex == line.endIndex ? "" : "…")
        return Hit(path: path, line: number, before: String(before), match: String(line[found].prefix(96)), after: String(after))
    }
}

/// Keep reads relative to the project even if a directory is replaced while searching.
private final class SearchDirectory {
    #if os(macOS)
    private let descriptor: Int32

    init(_ root: URL) throws {
        descriptor = open(root.path, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW)
        guard descriptor >= 0 else { throw CocoaError(.fileReadNoPermission) }
    }

    deinit { close(descriptor) }

    private func file(_ path: String) throws -> FileHandle {
        let fd = openat(descriptor, path, O_RDONLY | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW_ANY)
        guard fd >= 0 else { throw CocoaError(.fileReadNoPermission) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG else {
            throw CocoaError(.fileReadUnknown)
        }
        return handle
    }
    #else
    private let root: URL

    init(_ root: URL) throws { self.root = root }

    private func file(_ path: String) throws -> FileHandle {
        guard let url = WorkspaceReference.file(path, root: root),
              url.path == root.appendingPathComponent(path).path else { throw CocoaError(.fileReadNoPermission) }
        return try FileHandle(forReadingFrom: url)
    }
    #endif

    func read(_ path: String, remaining: inout Int) throws -> String? {
        guard !path.hasPrefix("/"), !path.split(separator: "/").contains("..") else {
            throw CocoaError(.fileReadNoPermission)
        }
        let handle = try file(path)
        defer { try? handle.close() }
        let size = try handle.seekToEnd()
        guard size <= 1_048_576, size <= remaining else { throw CocoaError(.fileReadTooLarge) }
        try handle.seek(toOffset: 0)
        let data = try handle.read(upToCount: Int(size)) ?? Data()
        remaining -= data.count
        guard data.count == size else { throw CocoaError(.fileReadUnknown) }
        guard !data.contains(0) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}
