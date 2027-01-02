import Darwin
import Foundation
import RexyClient

/// Import one literal credential. Never evaluate shell syntax or honor endpoint overrides.
enum ProviderKeyFile {
    static func read(_ url: URL, for provider: Provider) throws -> String {
        let limit = 64 * 1024
        let unreadable = ClientError("Choose a regular UTF-8 .env file of at most 64 KiB.")
        guard provider != .chatgpt, url.isFileURL, url.lastPathComponent == ".env" else { throw unreadable }
        // Check the open descriptor. A URL may cache metadata across file replacement.
        let fd = open(url.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { throw unreadable }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? handle.close() }
        var metadata = stat()
        guard fstat(fd, &metadata) == 0, metadata.st_mode & S_IFMT == S_IFREG,
              let data = try? handle.read(upToCount: limit + 1), data.count <= limit,
              let source = String(data: data, encoding: .utf8) else { throw unreadable }

        let name = provider.rawValue.uppercased() + "_API_KEY"
        let invalid = ClientError("Expected one literal \(name) value in .env. You can also paste the key.")
        var key: String?
        for line in source.split(whereSeparator: \.isNewline) {
            var assignment = line.trimmingCharacters(in: .whitespaces)
            if assignment.hasPrefix("export ") { assignment.removeFirst(7) }
            guard let equals = assignment.firstIndex(of: "="),
                  assignment[..<equals].trimmingCharacters(in: .whitespaces) == name else { continue }
            var value = assignment[assignment.index(after: equals)...].trimmingCharacters(in: .whitespaces)
            if let quote = value.first, quote == "\"" || quote == "'" {
                guard value.count > 1, value.last == quote else { throw invalid }
                value = String(value.dropFirst().dropLast())
            }
            guard key == nil, !value.isEmpty, value.utf8.count <= 4096,
                  value.utf8.allSatisfy({ (33...126).contains($0) }),
                  !value.contains(where: { "'\"`$\\#".contains($0) }) else { throw invalid }
            key = value
        }
        guard let key else { throw invalid }
        return key
    }
}
