import Foundation

/// Only explicitly attached snapshots enter the prompt. Tab identity stays local.
public struct Annotation: Identifiable, Codable, Sendable {
    public struct ReviewLine: Equatable, Codable, Sendable {
        public let proposal: Int64
        public let digest: String
        public let lineID: Int
        public let before: Bool

        public func belongs(to edit: EditSummary) -> Bool {
            proposal == edit.id && digest == edit.digest
        }
    }

    public private(set) var reviewLine: ReviewLine?
    public private(set) var id = UUID()
    public let tabID: UUID
    public private(set) var surfaceID: UUID?
    public private(set) var pageID: UUID?
    public private(set) var selection: SurfaceSelection?
    private var webOrigin: String?
    public private(set) var context: String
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
        let range = lines.map { $0.lowerBound == $0.upperBound ? " · L\($0.lowerBound)" : " · L\($0.lowerBound)–\($0.upperBound)" } ?? ""
        localLabel = file.lastPathComponent + range
        context = "Project file: " + path + range + (excerpt.map { "\n" + $0 } ?? "")
    }

    /// Keep the attachment in place, including its comment, when the user
    /// chooses to send just the project path instead of a captured excerpt.
    public func fileReference(in root: URL) -> Self? {
        guard let file, lines != nil, file.pathComponents.starts(with: root.pathComponents) else { return nil }
        let path = file.pathComponents.dropFirst(root.pathComponents.count).joined(separator: "/")
        guard !path.isEmpty else { return nil }
        var copy = self
        copy.lines = nil
        copy.localLabel = file.lastPathComponent
        copy.context = "Project file: " + path
        return copy
    }

    public init(tabID: UUID, image: String, label: String) {
        self.tabID = tabID
        self.image = image
        selection = nil
        surfaceID = nil
        localLabel = label
        context = "Attached image"
    }

    public init(tabID: UUID, surfaceID: UUID, selection: SurfaceSelection, origin: URL?, pageID: UUID? = nil) {
        self.tabID = tabID
        self.surfaceID = surfaceID
        self.pageID = pageID
        self.selection = selection
        localLabel = selection.localLabel
        webOrigin = origin.flatMap(Self.originPrefix)
        context = (webOrigin ?? "") + selection.summary
    }

    // Never include routes, credentials, query parameters, titles, or page text.
    private static func originPrefix(_ url: URL) -> String? {
        guard let scheme = url.scheme, ["http", "https"].contains(scheme),
              let host = url.host, !host.isEmpty else { return nil }
        let port = url.port.map { ":\($0)" } ?? ""
        return "\(scheme)://\(host)\(port) · "
    }

    /// Losing a live handle leaves the entire outgoing snapshot intact.
    public mutating func detachWebTarget() {
        if selection?.unit == .css { surfaceID = nil }
    }

    public func matchesSite(_ url: URL) -> Bool {
        guard let webOrigin, selection?.unit == .css else { return false }
        return webOrigin == Self.originPrefix(url)
    }

    /// Keep the draft slot and comment, but take geometry and page identity from the confirmed pick.
    public func reselected(on page: URL, tabID: UUID, surfaceID: UUID, pageID: UUID,
                           target: SurfaceSelection) -> Self? {
        guard matchesSite(page), let value = selection?.applyingChanges(to: target) else { return nil }
        var next = Annotation(tabID: tabID, surfaceID: surfaceID, selection: value, origin: page, pageID: pageID)
        next.id = id
        next.note = note
        next.includeLabel = includeLabel && next.localLabel == localLabel
        return next
    }

    /// Keep the note, identity and label consent when the same element moves again.
    public mutating func updatePlacement(_ value: SurfaceSelection) {
        guard let selection, let id = selection.webTargetID, value.webTargetID == id,
              selection.tag == value.tag, selection.localLabel == value.localLabel,
              selection.editableText == value.editableText else { return }
        context = (webOrigin ?? "") + value.summary
        self.selection = value
    }

    /// An Accessibility-only observation has no captured surface or proposed move.
    public init(tabID: UUID, surfaceID: UUID?, selection: SurfaceSelection, bundleID: String?) {
        self.tabID = tabID
        self.surfaceID = surfaceID
        self.selection = selection
        localLabel = selection.localLabel
        let description = selection.summary(includeProposal: surfaceID != nil)
        // Never attach a window title, screen origin, image, accessible name or value.
        if let bundleID, bundleID.range(of: "^[a-zA-Z0-9._-]{1,160}\\z", options: .regularExpression) != nil {
            context = "\(bundleID) · \(description)"
        } else {
            context = description
        }
    }

    public init(tabID: UUID, control: String) {
        self.tabID = tabID
        surfaceID = nil
        selection = nil
        context = control
    }

    public init(tabID: UUID, edit: EditSummary, line: DiffLine, location: String, excerpt: String) {
        let label = "#\(edit.id) · \(edit.path)"
        self.init(tabID: tabID, control: "Review \(label) · \(edit.digest) · \(location)\n\(excerpt)")
        reviewLine = ReviewLine(proposal: edit.id, digest: edit.digest, lineID: line.id,
                                before: location.hasPrefix("Before "))
        localLabel = "\(label) · \(location)"
    }

    /// Keep a user-selected excerpt, but drop the ability to resolve its path
    /// or review ID against a different repository.
    public func leavingProject() -> Self {
        guard file != nil || reviewLine != nil else { return self }
        var copy = self
        copy.context = "From previous project: " + context
        copy.localLabel = "Previous project · " + label
        copy.file = nil
        copy.lines = nil
        copy.reviewLine = nil
        return copy
    }

    /// Local display only. Sending the original label still requires opt-in.
    public var targetTitle: String {
        guard let selection, selection.unit == .css else { return label }
        return selection.webTitle
    }

    public var label: String {
        guard let selection else { return localLabel ?? "Mac control" }
        if selection.isRegion { return "Region · " + selection.sourceDimensions(separator: " × ") }
        let role = selection.tag.hasPrefix("AX") ? String(selection.tag.dropFirst(2))
            .replacingOccurrences(of: "([a-z])([A-Z])", with: "$1 $2", options: .regularExpression) : selection.tag
        return role + (localLabel.map { " · " + $0 } ?? "")
    }
    /// Keep terminal output quoted as data, including each line added during review.
    public mutating func editTerminalText(_ text: String) {
        guard context.hasPrefix("Terminal output ("), let end = context.firstIndex(of: "\n") else { return }
        let normalized = text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let quoted = normalized.components(separatedBy: "\n").map { "> " + $0 }.joined(separator: "\n")
        context = String(context[..<end]) + "\n" + quoted
    }

    /// Change the draft excerpt in place without touching its original file or note.
    public mutating func editFileText(_ value: String) {
        guard context.hasPrefix("Attached file: "), let name = localLabel,
              context.hasSuffix("\n[End of attachment]") else { return }
        let title = name.hasSuffix(" · Edited") ? name : name + " · Edited"
        localLabel = title
        context = "Attached file: \(title)\n\(value)\n[End of attachment]"
    }

    public var text: String {
        var target = includeLabel && selection != nil ? context + "\nLabel: " + label : context
        if let text = selection?.replacementText,
           let quoted = try? JSONEncoder().encode(text) {
            target += "\nReplacement text: " + String(decoding: quoted, as: UTF8.self)
        }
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
