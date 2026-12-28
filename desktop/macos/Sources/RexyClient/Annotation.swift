import Foundation

/// Only explicitly attached snapshots enter the prompt. Tab identity stays local.
public struct Annotation: Identifiable, Sendable {
    public let id = UUID()
    public let tabID: UUID
    public let surfaceID: UUID?
    public let selection: SurfaceSelection?
    public let context: String
    public var note = ""
    public var localLabel: String?
    public private(set) var image: String?
    public private(set) var file: URL?
    public private(set) var lines: ClosedRange<Int>?
    public var includeLabel = false

    public init(tabID: UUID, file: URL, path: String, lines: ClosedRange<Int>? = nil, excerpt: String? = nil) {
        self.tabID = tabID
        self.file = file
        self.lines = lines
        selection = nil
        surfaceID = nil
        let range = lines.map { " · L\($0.lowerBound)–\($0.upperBound)" } ?? ""
        localLabel = file.lastPathComponent + range
        context = "Project file: " + path + range + (excerpt.map { "\n" + $0 } ?? "")
    }

    public init(tabID: UUID, image: String, label: String) {
        self.tabID = tabID
        self.image = image
        selection = nil
        surfaceID = nil
        localLabel = label
        context = "Attached image"
    }

    public init(tabID: UUID, surfaceID: UUID, selection: SurfaceSelection, origin: URL?) {
        self.tabID = tabID
        self.surfaceID = surfaceID
        self.selection = selection
        localLabel = selection.localLabel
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
        localLabel = selection.localLabel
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

    public var label: String {
        guard let selection else { return localLabel ?? "Mac control" }
        if selection.isRegion { return "Region · \(Int(selection.sourceFrame.width)) × \(Int(selection.sourceFrame.height))" }
        let role = selection.tag.hasPrefix("AX") ? String(selection.tag.dropFirst(2)) : selection.tag
        return role + (localLabel.map { " · " + $0 } ?? "")
    }
    public var text: String {
        let target = includeLabel && selection != nil ? context + "\nLabel: " + label : context
        return note.isEmpty ? target : "\(target)\nNote: \(note)"
    }

    public static func message(_ draft: String, with annotations: [Annotation]) -> String {
        var message = draft
        var number = 0
        for annotation in annotations {
            var text = annotation.text
            if annotation.image != nil {
                number += 1
                text = "[Image #\(number)]" + (annotation.note.isEmpty ? "" : " " + annotation.note)
            }
            if text.isEmpty { continue }
            if !message.isEmpty { message += "\n\n" }
            message += text
        }
        return message
    }
}
