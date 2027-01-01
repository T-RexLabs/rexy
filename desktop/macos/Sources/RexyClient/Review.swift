import Foundation

public enum EditState: String, Decodable, Sendable {
    case pending, applying, applied, rejected, stale, interrupted

    public var canRevise: Bool { [.pending, .applied, .rejected, .stale].contains(self) }

    public var label: String {
        switch self {
        case .pending: "Needs approval"
        case .applying: "Applying"
        case .applied: "Applied"
        case .rejected: "Rejected"
        case .stale: "Out of date"
        case .interrupted: "Check workspace"
        }
    }
}

public struct EditSummary: Decodable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let path: String
    public let digest: String
    public let state: EditState
    public private(set) var undoOf: Int64? = nil
    public private(set) var undoEdits: [Int64]? = nil
    public let detail: String?
}

/// The UI must keep the actual diff and its decision token together, even as the list changes.
public struct ReviewedEdit: Equatable, Sendable {
    public enum Base: String, Decodable, Sendable {
        case current, filesChanged, checkoutChanged, unavailable
    }

    public let session: String
    public let edit: EditSummary
    public let diff: String
    let connection: UUID
    public let base: Base
}

public struct EditHistoryPage: Decodable, Sendable {
    public struct Entry: Decodable, Sendable {
        public let edit: EditSummary
        public let source: Int64?
    }

    public let entries: [Entry]
    public let before: Int64?
}

public enum ReviewRequest {
    /// Display lineage only for a complete revision envelope bound to this saved parent.
    public static func parent(of text: String, among edits: [Int64: EditSummary]) -> Int64? {
        guard let marker = text.range(of: "\n" + instructions + "\n\n") else { return nil }
        let header = text[..<marker.lowerBound]
        guard let id = revisionNumber(header), let edit = edits[id],
              header.contains("#\(id) · \(edit.path)\nDiff digest: \(edit.digest)\n") else { return nil }
        return id
    }

    /// Display only. The original prompt remains available for copying and review.
    public static func offlineCaption(_ text: String) -> String? {
        let prefix = ":review-css "
        guard text.hasPrefix(prefix), let end = text.range(of: "\n\n") else { return nil }
        let header = text[..<end.lowerBound].dropFirst(prefix.count)
        struct Move: Decodable {
            let path: String
            let selector: String
            let x: Int32
            let y: Int32
        }
        guard let move = try? JSONDecoder().decode(Move.self, from: Data(header.utf8)) else { return nil }
        return "Move \(move.selector) by (\(move.x), \(move.y)) CSS px in \(move.path)"
    }

    static let proposalTitle = "Propose a code change for the annotations below"
    private static let instructions = "Read the relevant source. If the target is ambiguous, ask for clarification. Otherwise stage the smallest coherent edit using the workspace edit tools with preview=true. Explain the proposed change and how to verify it."

    public static func proposal(message: String, path: String) throws -> Prompt {
        let target = path.isEmpty ? "" : "Source hint: \(path)\n"
        return try Prompt("\(proposalTitle). \(target)\n\(instructions)\n\n\(message)")
    }

    private static let preparation = "Prepare a diff for review based on your last answer. The original request below is context from an earlier turn. Keep its scope and constraints. Only propose changes. Do not apply them."

    public static func prepare(request: String, feedback: String) throws -> Prompt {
        let detail = feedback.trimmingCharacters(in: .whitespacesAndNewlines)
        let extra = detail.isEmpty ? "" : "\n\nAdditional instructions: \(detail)"
        return try Prompt("\(preparation)\n\(instructions)\n\n\(request)\(extra)")
    }

    private enum Revision: CaseIterable {
        case applied, rejected, pending, stale

        var prefix: String {
            switch self {
            case .applied: "Revise applied proposal #"
            case .rejected: "Revise rejected proposal #"
            case .pending: "Revise pending proposal #"
            case .stale: "Revise outdated proposal #"
            }
        }

        var guidance: String {
            switch self {
            case .applied:
                "The diff was applied. Read the current file, preserve intervening changes, and stage only the requested follow-up for separate approval."
            case .rejected:
                "The rejected diff was not applied. Read the current file and use the feedback below to stage a new proposal for separate approval."
            case .pending:
                "The original proposal is still pending and has not been applied. Read the current file. Stage a complete alternative from the current file for separate approval. Keep the original decision open."
            case .stale:
                "The old proposal was out of date and did not apply. Read the current file. Preserve intervening changes and stage a fresh diff for separate approval."
            }
        }
    }

    public static func revision(of edit: EditSummary, feedback: String) throws -> Prompt {
        guard !edit.digest.isEmpty else { throw ClientError("Reopen the saved diff first.") }
        let revision: Revision
        switch edit.state {
        case .applied: revision = .applied
        case .rejected: revision = .rejected
        case .pending: revision = .pending
        case .stale: revision = .stale
        default: throw ClientError("Check the result of the original edit before requesting a revision.")
        }
        guard !feedback.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw ClientError("Describe the revision or attach a comment on the diff.")
        }
        let target = "\(revision.prefix)\(edit.id) · \(edit.path)\nDiff digest: \(edit.digest)"
        return try Prompt("\(target)\n\(revision.guidance)\n\(instructions)\n\n\(feedback)")
    }

    /// Collapse only the exact desktop envelope. The full request remains available in chat.
    public static func caption(_ text: String, offline: Bool) -> String? {
        if offline { return offlineCaption(text) }
        let prefix = proposalTitle + ". "
        guard let marker = text.range(of: "\n" + instructions + "\n\n") else { return nil }
        let header = text[..<marker.lowerBound]
        var title = ""
        if header == preparation {
            title = "Prepare changes from the last answer\n\n"
        } else if header.hasPrefix(prefix) {
            let hint = header.dropFirst(prefix.count)
            guard hint.isEmpty || (hint.hasPrefix("Source hint: ") && hint.hasSuffix("\n")) else { return nil }
        } else if let id = revisionNumber(header) {
            title = "Revision of #\(id)\n\n"
        } else {
            return nil
        }
        let body = DesktopAction.userText(String(text[marker.upperBound...])).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty else { return nil }
        return title + summary(body, parent: revisionNumber(header))
    }

    public static func chatCaption(_ text: String) -> String? {
        let body = DesktopAction.userText(text)
        let shortened = summary(body)
        return shortened == text ? nil : shortened
    }

    private static func summary(_ text: String, parent: Int64? = nil) -> String {
        text.components(separatedBy: "\n\n").map { part in
            let lines = part.split(separator: "\n", maxSplits: 1)
            if let comment = lineComment(part, parent: parent) { return comment }
            guard let first = lines.first,
                  first.contains(" · Web <") || first.contains(" · Web region") ||
                  first.hasPrefix("Project file: ") || first.contains("Mac window ") else { return part }
            if lines.count == 2, let caption = webCaption(first),
               let change = textChange(lines[1], caption: caption) { return change }
            if lines.count == 2, lines[1].hasPrefix("Note: ") {
                return String(lines[1].dropFirst(6))
            }
            if lines.count == 1, let caption = webCaption(first) { return caption }
            return part
        }.joined(separator: "\n\n")
    }

    private static func textChange(_ details: Substring, caption: String) -> String? {
        var lines = details.split(separator: "\n", maxSplits: 2)[...]
        var target = caption.hasPrefix("Selected ") ? String(caption.dropFirst("Selected ".count)).capitalized : caption
        if let label = lines.first, label.hasPrefix("Label: ") {
            let original = label.dropFirst(7)
            if let divider = original.range(of: " · ") {
                target = SurfaceSelection.webRole(for: String(original[..<divider.lowerBound])) + original[divider.lowerBound...]
            } else {
                target = String(original)
            }
            lines = lines.dropFirst()
            let summary = caption.hasPrefix("Selected ") ? target : target + " · " + caption
            if lines.isEmpty { return summary }
            if lines.first?.hasPrefix("Note: ") == true {
                return summary + "\n" + lines.joined(separator: "\n").dropFirst("Note: ".count)
            }
        }
        let prefix = "Replacement text: "
        guard let change = lines.first, change.hasPrefix(prefix),
              let value = try? JSONDecoder().decode(String.self, from: Data(change.dropFirst(prefix.count).utf8))
        else { return nil }
        let note = lines.dropFirst().joined(separator: "\n")
        guard note.isEmpty || note.hasPrefix("Note: ") else { return nil }
        return target + " → “" + value + "”" + (note.isEmpty ? "" : "\n" + note.dropFirst(6))
    }

    private static func webCaption(_ line: Substring) -> String? {
        guard let start = line.range(of: " · Web <"),
              let end = line[start.upperBound...].range(of: "> in "),
              let frame = line[end.upperBound...].range(of: " · x, y, width, height ("),
              let close = line[frame.upperBound...].firstIndex(of: ")"),
              line.hasSuffix(" CSS px.") else { return nil }
        let role = SurfaceSelection.webRole(for: String(line[start.upperBound..<end.lowerBound]))
        var change = line[line.index(after: close)...]
        // Older saved requests included a zero offset even for a click or resize.
        let neutral = ". Proposed offset (0, 0)"
        if change.hasPrefix(neutral) { change = change.dropFirst(neutral.count) }
        if change == " CSS px." { return "Selected \(role.lowercased())" }
        let resize = ". Proposed size → "
        if change.hasPrefix(resize) { return "Resize \(role.lowercased()) to " + change.dropFirst(resize.count) }
        let move = ". Proposed offset "
        guard change.hasPrefix(move) else { return nil }
        return "Move \(role.lowercased()) by " + change.dropFirst(move.count)
    }

    private static func revisionNumber(_ header: Substring) -> Int64? {
        let fields = header.split(separator: "\n", omittingEmptySubsequences: false)
        guard fields.count == 3, let end = fields[0].range(of: " · "),
              fields[1].hasPrefix("Diff digest: ") else { return nil }
        for revision in Revision.allCases where fields[0].hasPrefix(revision.prefix) && fields[2] == revision.guidance {
            return Int64(fields[0][..<end.lowerBound].dropFirst(revision.prefix.count))
        }
        return nil
    }

    private static func lineComment(_ part: String, parent: Int64?) -> String? {
        guard part.hasPrefix("Review ") else { return nil }
        let lines = part.split(separator: "\n", maxSplits: 2, omittingEmptySubsequences: false)
        guard lines.count == 3, lines[2].hasPrefix("Note: "),
              let location = lines[0].range(of: " · ", options: .backwards) else { return nil }
        let target = lines[0][location.upperBound...]
        guard target.hasPrefix("Proposed L") || target.hasPrefix("Applied L") || target.hasPrefix("Before L") else { return nil }
        let reference = lines[0].dropFirst("Review ".count).prefix { $0 != " " }
        let prefix = reference.hasPrefix("#") && reference != parent.map({ "#\($0)" }) ? "\(reference) · " : ""
        return prefix + String(target) + " · " + lines[2].dropFirst(6)
    }

    public static func offlineOffset(_ selection: SurfaceSelection?) -> (x: Int32, y: Int32)? {
        guard let selection, selection.unit == .css, !selection.isRegion,
              selection.proposedSize == nil, selection.replacementText == nil else {
            return nil
        }
        let move = selection.sourceOffset
        guard let x = Int32(exactly: move.width), let y = Int32(exactly: move.height), x != 0 || y != 0 else {
            return nil
        }
        return (x, y)
    }

    /// The offline adapter can propose a single CSS translation, using a fresh read of the selected file.
    public static func offlineMove(message: String, path: String, selector: String, selection: SurfaceSelection) throws -> Prompt {
        guard path.lowercased().hasSuffix(".css"), !path.hasPrefix("/"), !path.split(separator: "/").contains(".."),
              selector.range(of: "^[.#]?[a-zA-Z_][a-zA-Z0-9_-]*\\z", options: .regularExpression) != nil else {
            throw ClientError("Choose a project stylesheet and enter one class, ID or tag, such as .headline.")
        }
        guard let (x, y) = offlineOffset(selection) else {
            throw ClientError("Drag an element in Annotate mode and attach the move first.")
        }
        let arguments: [String: Any] = ["path": path, "selector": selector, "x": x, "y": y]
        let bytes = try JSONSerialization.data(withJSONObject: arguments, options: [.sortedKeys, .withoutEscapingSlashes])
        return try Prompt(":review-css \(String(decoding: bytes, as: UTF8.self))\n\n\(message)")
    }
}

public struct DiffLine: Identifiable, Sendable {
    public enum Style: Sendable { case context, added, removed, file, hunk }
    public let id: Int
    public let text: String
    public let style: Style
    public let old: Int?
    public let new: Int?
}

public struct UnifiedDiff: Sendable {
    public let lines: [DiffLine]
    public let additions: Int
    public let deletions: Int
    public let hunks: [Int]

    public init(_ diff: String) {
        var result: [DiffLine] = []
        var added = 0, removed = 0
        var headers = [Int]()
        var old = 0, new = 0, left = 0, right = 0
        for line in diff.utf8.split(separator: 10, omittingEmptySubsequences: false) {
            let text = String(decoding: line, as: UTF8.self)
            let style: DiffLine.Style
            var previous: Int?
            var next: Int?
            if text.hasPrefix("@@ ") {
                let fields = text.split(separator: " ")
                if fields.count >= 4 {
                    (old, left) = Self.range(fields[1])
                    (new, right) = Self.range(fields[2])
                }
                style = .hunk
                headers.append(result.count)
            } else if left > 0 && text.hasPrefix("-") {
                previous = old
                old += 1
                left -= 1
                style = .removed
                removed += 1
            } else if right > 0 && text.hasPrefix("+") {
                next = new
                new += 1
                right -= 1
                style = .added
                added += 1
            } else if text.hasPrefix("--- ") || text.hasPrefix("+++ ") {
                style = .file
            } else {
                if text.hasPrefix(" "), left > 0, right > 0 {
                    previous = old
                    next = new
                    old += 1
                    new += 1
                    left -= 1
                    right -= 1
                }
                style = .context
            }
            result.append(DiffLine(id: result.count, text: text, style: style, old: previous, new: next))
        }
        lines = result
        additions = added
        deletions = removed
        hunks = headers
    }

    private static func range(_ field: Substring) -> (Int, Int) {
        let parts = field.dropFirst().split(separator: ",")
        guard let start = parts.first.flatMap({ Int($0) }), (0...Int(Int32.max)).contains(start) else {
            return (0, 0)
        }
        return (start, parts.count > 1 ? Int(parts[1]) ?? 0 : 1)
    }
}
