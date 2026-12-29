import Foundation
import RexyClient

/// Persist composer contents only. Browser objects, live control handles, server
/// requests and approval state must never be recreated from an unsent message.
struct ComposerDraft: Codable {
    let text: String
    let annotations: [Annotation]
    let options: ComposerOptions
    let suggestActions: Bool
    let includePrevious: Bool

    // A transient label. Never write draft text into the project index or server title.
    var sidebarTitle: String? {
        let line = text.split(whereSeparator: \.isNewline).lazy
            .map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty }
        if let label = line ?? annotations.first?.targetTitle {
            return label.count > 56 ? String(label.prefix(55)) + "…" : label
        }
        return options.plan ? "Plan" : nil
    }

    var unsent: Bool { options.plan || !text.isEmpty || !annotations.isEmpty }
}

struct DraftArchive: Codable {
    var conversations: [String: [String: ComposerDraft]] = [:]

    static func location(sessions: URL, defaults: UserDefaults) -> URL {
        let key = "desktop.draftArchive.v1"
        let name = defaults.string(forKey: key).flatMap(UUID.init(uuidString:)) ?? UUID()
        defaults.set(name.uuidString, forKey: key)
        return sessions.appendingPathComponent("Drafts", isDirectory: true)
            .appendingPathComponent(name.uuidString + ".json")
    }

    static func read(_ url: URL) throws -> Self {
        guard FileManager.default.fileExists(atPath: url.path) else { return Self() }
        return try JSONDecoder().decode(Self.self, from: Data(contentsOf: url))
    }

    func write(_ url: URL) throws {
        let manager = FileManager.default
        if conversations.values.allSatisfy(\.isEmpty) {
            if manager.fileExists(atPath: url.path) { try manager.removeItem(at: url) }
            return
        }
        try manager.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true,
                                    attributes: [.posixPermissions: 0o700])
        try JSONEncoder().encode(self).write(to: url, options: .atomic)
        try manager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }
}
