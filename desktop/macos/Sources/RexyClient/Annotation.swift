import Foundation

/// Only explicitly attached snapshots enter the prompt. Tab identity stays local.
public struct Annotation: Identifiable, Sendable {
    public let id = UUID()
    public let tabID: UUID
    public let surfaceID: UUID?
    public let selection: SurfaceSelection?
    public let context: String
    public var note = ""

    public init(tabID: UUID, surfaceID: UUID, selection: SurfaceSelection, origin: URL?) {
        self.tabID = tabID
        self.surfaceID = surfaceID
        self.selection = selection
        // Never include routes, credentials, query parameters, titles, or page text.
        if let origin, let host = origin.host, let scheme = origin.scheme,
           ["http", "https"].contains(scheme) {
            let port = origin.port.map { ":\($0)" } ?? ""
            context = "\(scheme)://\(host)\(port) · \(selection.summary)"
        } else {
            context = selection.summary
        }
    }

    public init(tabID: UUID, surfaceID: UUID, selection: SurfaceSelection, bundleID: String?) {
        self.tabID = tabID
        self.surfaceID = surfaceID
        self.selection = selection
        // Never attach a window title, screen origin, image, accessible name or value.
        if let bundleID, bundleID.range(of: "^[a-zA-Z0-9._-]{1,160}\\z", options: .regularExpression) != nil {
            context = "\(bundleID) · \(selection.summary)"
        } else {
            context = selection.summary
        }
    }

    public init(tabID: UUID, control: String) {
        self.tabID = tabID
        surfaceID = nil
        selection = nil
        context = control
    }

    public var label: String { selection?.tag ?? "Mac control" }
    public var text: String { note.isEmpty ? context : "\(context)\nNote: \(note)" }

    public static func message(_ draft: String, with annotations: [Annotation]) -> String {
        var message = draft
        for annotation in annotations {
            let text = annotation.text
            if text.isEmpty { continue }
            if !message.isEmpty { message += "\n\n" }
            message += text
        }
        return message
    }
}
