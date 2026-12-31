#if DEBUG
import Foundation

struct TraceConfiguration {
    static let destinationKey = "desktop.otel.endpoint"
    static let enabledKey = "desktop.otel.enabled"
    static let destinationVariable = "REXY_DESKTOP_OTEL_ENDPOINT"
    static let enabledVariable = "REXY_DESKTOP_OTEL_ENABLED"

    let destination: String
    let enabled: Bool
    let usesEnvironmentDestination: Bool
    let usesEnvironmentSwitch: Bool
    var endpoint: URL? { Self.resolve(destination) }

    init(defaults: UserDefaults = .standard, environment: [String: String] = ProcessInfo.processInfo.environment) {
        let address = environment[Self.destinationVariable]
        let flag = environment[Self.enabledVariable]
        usesEnvironmentDestination = address != nil
        usesEnvironmentSwitch = flag != nil
        destination = address ?? defaults.string(forKey: Self.destinationKey) ?? ""
        if let flag {
            enabled = flag.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "true"
        } else {
            enabled = defaults.object(forKey: Self.enabledKey) as? Bool ?? false
        }
    }

    static func resolve(_ value: String) -> URL? {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard var parts = URLComponents(string: trimmed, encodingInvalidCharacters: false),
              let host = parts.host, !host.isEmpty,
              parts.user == nil, parts.password == nil, parts.query == nil, parts.fragment == nil,
              let scheme = parts.scheme?.lowercased(),
              scheme == "https" || (scheme == "http" && ["127.0.0.1", "localhost", "[::1]"].contains(host.lowercased())),
              parts.port.map({ (1...65535).contains($0) }) ?? true else { return nil }
        if parts.path.isEmpty || parts.path == "/" { parts.path = "/v1/traces" }
        return parts.url
    }
}

struct TraceRecord: Sendable {
    let operation: DesktopOperation
    var trace = UUID()
    var id = UUID()
    var parent: UUID?
    let duration: UInt64
    var counts: [DesktopCount: Int] = [:]
    let end = UInt64(Date().timeIntervalSince1970 * 1_000_000_000)

    // OTLP/HTTP JSON uses hex IDs and decimal strings for 64-bit integers.
    var json: [String: Any] {
        var span: [String: Any] = [
            "traceId": Self.hex(trace), "spanId": String(Self.hex(id).prefix(16)),
            "name": operation.rawValue, "kind": 1, "flags": 1,
            "startTimeUnixNano": String(end - duration), "endTimeUnixNano": String(end),
            "attributes": counts.map { key, count in
                ["key": "rexy.\(key.rawValue)", "value": ["intValue": String(count)]] as [String: Any]
            }
        ]
        if let parent { span["parentSpanId"] = String(Self.hex(parent).prefix(16)) }
        return span
    }

    private static func hex(_ uuid: UUID) -> String {
        uuid.uuidString.replacingOccurrences(of: "-", with: "").lowercased()
    }
}

private final class CollectorDelegate: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

final class TraceExporter: Sendable {
    private let endpoint: URL
    private let session: URLSession

    init(endpoint: URL) {
        self.endpoint = endpoint
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        config.timeoutIntervalForResource = 3
        session = URLSession(configuration: config, delegate: CollectorDelegate(), delegateQueue: nil)
    }

    func cancel() { session.invalidateAndCancel() }

    static func payload(_ records: [TraceRecord]) throws -> Data {
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "dev"
        let resource = [
            ["key": "service.name", "value": ["stringValue": "rexy-desktop"]],
            ["key": "service.version", "value": ["stringValue": version]]
        ]
        let scope: [String: Any] = ["scope": ["name": "rexy.desktop.ui"], "spans": records.map(\.json)]
        let batch: [String: Any] = ["resource": ["attributes": resource], "scopeSpans": [scope]]
        return try JSONSerialization.data(withJSONObject: ["resourceSpans": [batch]])
    }

    nonisolated func send(_ records: [TraceRecord]) async -> Int? {
        guard !Task.isCancelled, let body = try? Self.payload(records) else { return nil }
        var request = URLRequest(url: endpoint)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = body
        // Discard the response without buffering an arbitrary body or retrying.
        guard let (bytes, response) = try? await session.bytes(for: request) else { return nil }
        bytes.task.cancel()
        return (response as? HTTPURLResponse)?.statusCode
    }
}
#endif
