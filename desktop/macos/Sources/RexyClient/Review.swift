import Foundation

public enum EditState: String, Decodable, Sendable {
    case pending, applying, applied, rejected, stale, interrupted

    public var label: String {
        switch self {
        case .pending: "Needs approval"
        case .applying: "Applying"
        case .applied: "Applied"
        case .rejected: "Rejected"
        case .stale: "File changed"
        case .interrupted: "Check workspace"
        }
    }
}

public struct EditSummary: Decodable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let path: String
    public let digest: String
    public let state: EditState
    public let detail: String?
}

/// The UI must keep the actual diff and its decision token together, even as the list changes.
public struct ReviewedEdit: Sendable {
    public let session: String
    public let edit: EditSummary
    public let diff: String
    let connection: UUID
}

public enum ReviewRequest {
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

    public static func proposal(message: String, path: String) throws -> Prompt {
        let target = path.isEmpty ? "" : "Source hint: \(path)\n"
        return try Prompt("""
        Propose a code change for the annotations below. \(target)
        Read the relevant source. If the target is ambiguous, ask for clarification. Otherwise stage the smallest coherent edit using the workspace edit tools with preview=true. Explain the proposed change and how to verify it.

        \(message)
        """)
    }

    /// The offline adapter can propose a single CSS translation, using a fresh read of the selected file.
    public static func offlineMove(message: String, path: String, selector: String, selection: SurfaceSelection) throws -> Prompt {
        guard path.lowercased().hasSuffix(".css"), !path.hasPrefix("/"), !path.split(separator: "/").contains(".."),
              selector.range(of: "^[.#]?[a-zA-Z_][a-zA-Z0-9_-]*\\z", options: .regularExpression) != nil else {
            throw ClientError("Choose a project stylesheet and enter one class, ID or tag, such as .headline.")
        }
        guard selection.unit == .css else {
            throw ClientError("Use a configured provider to propose native Mac app changes.")
        }
        guard selection.proposedSize == nil else {
            throw ClientError("Use a configured provider for resizing. The offline example supports moves only.")
        }
        let move = selection.sourceOffset
        guard !selection.isRegion, let x = Int32(exactly: move.width), let y = Int32(exactly: move.height),
              x != 0 || y != 0 else {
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
