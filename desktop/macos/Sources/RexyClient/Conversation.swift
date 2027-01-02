import Foundation

public struct ConversationRow: Identifiable, Sendable {
    public var id: Int64 { first.id }
    public let first: Event
    public private(set) var operations: [Event]

    public static func group(_ events: [Event]) -> [Self] {
        var rows: [Self] = []
        for event in events { append(event, to: &rows) }
        return rows
    }

    /// Place the user's linked decisions after a completed reply, or beside the request
    /// while it is unanswered. The server still determines which edits belong to that request.
    public static func reviewRequest(at index: Int, in rows: [Self]) -> Event? {
        guard rows.indices.contains(index) else { return nil }
        switch rows[index].first.kind {
        case "user":
            var next = index + 1
            if next < rows.count, rows[next].first.kind == "tool" { next += 1 }
            if next < rows.count, rows[next].first.kind == "assistant" { return nil }
            return rows[index].first
        case "assistant":
            var previous = index - 1
            if previous >= 0, rows[previous].first.kind == "tool" { previous -= 1 }
            guard previous >= 0, rows[previous].first.kind == "user" else { return nil }
            return rows[previous].first
        default:
            return nil
        }
    }

    static func append(_ event: Event, to rows: inout [Self]) {
        if event.kind == "tool", rows.last?.first.kind == "tool" {
            rows[rows.count - 1].operations.append(event)
        } else {
            rows.append(Self(first: event, operations: event.kind == "tool" ? [event] : []))
        }
    }
}

public enum WorkspaceReference {
    /// Recheck a previously resolved file after the contents of its folder may have changed.
    public static func isAvailable(_ file: URL) -> Bool {
        guard file.isFileURL else { return false }
        let current = URL(fileURLWithPath: file.path, isDirectory: false)
        guard current.resolvingSymlinksInPath().standardizedFileURL.path == file.standardizedFileURL.path,
              (try? current.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true else { return false }
        return FileManager.default.isReadableFile(atPath: current.path)
    }

    public static func file(_ path: String, root: URL) -> URL? {
        guard !path.isEmpty, !path.contains("://"), !path.hasPrefix("/"),
              !path.split(separator: "/").contains("..") else { return nil }
        let base = root.resolvingSymlinksInPath().standardizedFileURL
        let url = base.appendingPathComponent(path).resolvingSymlinksInPath().standardizedFileURL
        guard url.pathComponents.starts(with: base.pathComponents),
              url.pathComponents.count > base.pathComponents.count,
              (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true else { return nil }
        return url
    }

    public static func link(_ value: String) -> URL? {
        let local = ["localhost", "127.0.0.1", "[::1]"].contains { host in
            value == host || value.hasPrefix(host + ":") || value.hasPrefix(host + "/")
        }
        if let url = URL(string: local ? "http://" + value : value),
           let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
           url.host?.isEmpty == false, url.user == nil, url.password == nil {
            return url
        }
        let fields = value.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
        let file = String(fields[0])
        // Decimal values in CSS advice, such as -.065em, are not source files.
        if file.range(of: #"^[+-]?[0-9]*\.[0-9]+[a-zA-Z%]*$"#, options: .regularExpression) != nil { return nil }
        guard !file.hasPrefix("/"), !file.contains(".."), !file.contains("\n"),
              !(file as NSString).pathExtension.isEmpty else { return nil }
        var components = URLComponents()
        components.scheme = "rexy-file"
        components.path = "/" + file
        if fields.count == 2 {
            guard let line = Int(fields[1]), line > 0 else { return nil }
            components.fragment = String(line)
        }
        return components.url
    }
}
