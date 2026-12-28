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

    static func append(_ event: Event, to rows: inout [Self]) {
        if event.kind == "tool", rows.last?.first.kind == "tool" {
            rows[rows.count - 1].operations.append(event)
        } else {
            rows.append(Self(first: event, operations: event.kind == "tool" ? [event] : []))
        }
    }
}

public enum WorkspaceReference {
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
        guard !value.contains(":"), !value.hasPrefix("/"), !value.contains(".."),
              !value.contains("\n"), !(value as NSString).pathExtension.isEmpty else { return nil }
        var components = URLComponents()
        components.scheme = "rexy-file"
        components.path = "/" + value
        return components.url
    }
}
