import Foundation
import Observation

/// All conversations use one list. No tab keeps a copy it can write back after a clear.
@MainActor
@Observable
final class RecentSites {
    static let shared = RecentSites(defaults: .standard)
    private let defaults: UserDefaults
    private(set) var origins: [String]
    private(set) var generation = UUID()

    init(defaults: UserDefaults) {
        self.defaults = defaults
        origins = defaults.stringArray(forKey: "desktop.origins") ?? []
    }

    static func origin(_ url: URL) -> String? {
        guard BrowserModel.allowed(url),
              var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return nil }
        parts.query = nil
        parts.fragment = nil
        parts.path = ""
        return parts.string
    }

    func clear() {
        generation = UUID()
        origins = []
        defaults.removeObject(forKey: "desktop.origins")
    }

    func record(_ url: URL, startedIn generation: UUID) {
        guard generation == self.generation,
              defaults.object(forKey: "desktop.originsEnabled") as? Bool != false,
              let origin = Self.origin(url) else { return }
        origins = Array(([origin] + origins.filter { $0 != origin }).prefix(12))
        defaults.set(origins, forKey: "desktop.origins")
    }
}
