import AppKit
import CryptoKit
import RexyClient

extension SidebarChat {
    // IDs may repeat across projects and connections. Keep both out of the visible locator.
    var reference: String {
        let identity = url.path + "\0" + connection + "\0" + id
        let key = SHA256.hash(data: Data(identity.utf8)).prefix(12)
        return "rexy#" + key.map { String(format: "%02x", $0) }.joined()
    }
}

struct SessionReference: Equatable {
    let chat: String
    let event: Int64?

    init?(_ query: String) {
        guard let token = query.split(whereSeparator: \.isWhitespace).first,
              token.hasPrefix("rexy#") else { return nil }
        let parts = token.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false)
        guard parts[0].count == 29, parts[0].dropFirst(5).allSatisfy(\.isHexDigit) else { return nil }
        chat = parts[0].lowercased()
        if parts.count == 2 {
            guard let sequence = Int64(parts[1]), sequence > 0 else { return nil }
            event = sequence
        } else {
            event = nil
        }
    }
}

extension DesktopModel {
    private var diagnosticStatus: String {
        if disconnected { return "Disconnected" }
        if localDraft { return "Local draft" }
        if stopping { return "Pausing" }
        if paused { return "Paused" }
        if sending { return "Sending" }
        if generating { return "Working" }
        if providerFailure != nil { return "Provider error" }
        return review.pending > 0 ? "Awaiting review" : "Ready"
    }

    // Only copy allowlisted facts. Never use account labels, message text, tool output or errors.
    func sessionContext(event: Int64? = nil) -> String? {
        guard !connecting, let chat = activeChat else { return nil }
        func line(_ value: String) -> String {
            value.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        }
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "development"
        let model = catalog?.choices.current.components(separatedBy: " (ChatGPT: ").first
        let mode = hasProject && !localDraft ? review.access.title : "No file access"
        var fields = [
            chat.reference + (event.map { "/\($0)" } ?? ""),
            "Rexy Desktop \(version) (macOS)",
            "Workspace: " + (hasProject ? line(chat.url.lastPathComponent) : "No project"),
            "Session: " + line(chat.id),
            "Provider: " + (provider?.name ?? (offline ? "Offline" : "Configured")),
            "Model: " + line(model ?? (offline ? "Offline" : "Unknown")),
            "File access: " + mode,
            "Status: " + diagnosticStatus,
            "Pending proposals: \(review.pending)",
            "Last event: \(transcript.cursor)"
        ]
        if let event { fields.append("Message event: \(event)") }
        if options.plan { fields.append("Next message: Plan once") }
        if let tokenLimit { fields.append("Context window: \(tokenLimit) tokens") }
        return fields.joined(separator: "\n")
    }

    func copyContext(event: Int64? = nil, to clipboard: NSPasteboard = .general) {
        guard let text = sessionContext(event: event) else { return }
        clipboard.clearContents()
        guard clipboard.setString(text, forType: .string) else {
            error = "Couldn’t copy the session context."
            return
        }
        copiedContext = UUID()
    }
}
