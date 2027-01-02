import Foundation
import RexyClient

/// A packaged client and its helpers are replaced as one unit.
struct DesktopInstallation {
    static let current = DesktopInstallation(
        bundle: Bundle.main.bundleURL,
        info: Bundle.main.infoDictionary ?? [:],
        environment: ProcessInfo.processInfo.environment
    )

    let description: String
    let highlighter: URL
    private let binary: URL?
    private let bundled: Bool

    init(bundle: URL, info: [String: Any], environment: [String: String]) {
        let version = info["CFBundleShortVersionString"] as? String ?? "development"
        let build = info["CFBundleVersion"] as? String
        description = "Rexy Desktop " + version + (build.map { " (build \($0))" } ?? "")
        let helpers = bundle.appendingPathComponent("Contents/Helpers")
        bundled = bundle.pathExtension.lowercased() == "app" || info["CFBundlePackageType"] as? String == "APPL"
        func override(_ key: String) -> URL? {
            guard let path = environment[key], path.hasPrefix("/") else { return nil }
            return URL(fileURLWithPath: path)
        }
        let highlight = helpers.appendingPathComponent("rexy-highlight")
        highlighter = bundled ? highlight : override("REXY_DESKTOP_HIGHLIGHT") ?? highlight
        binary = bundled ? helpers.appendingPathComponent("rexy-server") : override("REXY_DESKTOP_SERVER")
    }

    func server() throws -> URL {
        guard let binary else {
            throw ClientError("Build the app bundle or set REXY_DESKTOP_SERVER to the matching executable.")
        }
        guard bundled else { return binary }
        let helpers = binary.deletingLastPathComponent()
        for name in ["rexy-server", "rexy-task-checker", "rexy-lua-runner"] {
            let path = helpers.appendingPathComponent(name).path
            let files = FileManager.default
            guard files.isExecutableFile(atPath: path),
                  (try? files.attributesOfItem(atPath: path)[.type]) as? FileAttributeType == .typeRegular else {
                throw ClientError("Rexy’s \(name) helper is missing or damaged. Quit and replace Rexy.app with a fresh copy. Keep your Desktop data.")
            }
        }
        return binary
    }
}
