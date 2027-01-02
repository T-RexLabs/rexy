import Foundation

/// Shared scope for browsing filenames and searching project text.
package struct ProjectFiles: Sendable {
    package let paths: [String]
    package let partial: Bool
    private static let ignored: Set<String> = ["node_modules", "target", "build", "vendor", "dist", "DerivedData"]

    package static func scan(_ root: URL, limit: Int = 50_000) async throws -> Self {
        guard root.isFileURL, Workspace.projectRoot(root).path == root.path else {
            throw CocoaError(.fileReadNoPermission)
        }
        let keys: Set<URLResourceKey> = [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey]
        var partial = false
        guard let walker = FileManager.default.enumerator(at: root, includingPropertiesForKeys: Array(keys),
            options: [.skipsHiddenFiles, .skipsPackageDescendants], errorHandler: { _, _ in
                partial = true
                return true
            }) else { throw CocoaError(.fileReadNoPermission) }
        var paths: [String] = []
        var count = 0
        while let file = walker.nextObject() as? URL {
            try Task.checkCancellation()
            count += 1
            if count > limit { partial = true; break }
            guard let info = try? file.resourceValues(forKeys: keys) else {
                partial = true
                walker.skipDescendants()
                continue
            }
            if info.isSymbolicLink == true { continue }
            if info.isDirectory == true {
                if ignored.contains(file.lastPathComponent) { walker.skipDescendants() }
            } else if info.isRegularFile == true {
                // Foundation can enumerate /var as /private/var. Use the walker's
                // depth for the relative path and resolve it again before opening.
                paths.append(file.pathComponents.suffix(walker.level).joined(separator: "/"))
            }
        }
        return Self(paths: paths, partial: partial)
    }
}
