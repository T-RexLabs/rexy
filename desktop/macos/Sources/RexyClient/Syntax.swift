import Foundation

/// Tree-sitter reports UTF-8 byte offsets, including line endings. Keep the original text for copying.
public struct Syntax: Sendable {
    public struct Token: Sendable {
        public let bytes: Range<Int>
        public let role: String
    }
    public let lines: [Int: [Token]]

    public static let languages = [
        "js": "JavaScript", "jsx": "JSX", "mjs": "JavaScript", "cjs": "JavaScript",
        "ts": "TypeScript", "tsx": "TSX", "mts": "TypeScript", "cts": "TypeScript",
        "rs": "Rust", "swift": "Swift", "css": "CSS", "html": "HTML", "htm": "HTML",
        "json": "JSON", "py": "Python", "pyi": "Python", "go": "Go", "sh": "Shell", "bash": "Bash"
    ]

    public static func parse(_ text: String, extension ext: String, binary: URL) async -> Syntax? {
        guard languages[ext] != nil, text.utf8.count <= 1_048_576, !text.isEmpty,
              let output = try? await Helper.run(binary, arguments: [ext], environment: [:],
                                                 input: Data(text.utf8), timeout: 5, failure: "Syntax unavailable"),
              !Task.isCancelled else { return nil }
        return Syntax(text, output: output)
    }

    init?(_ text: String, output: Data) {
        let bytes = Array(text.utf8)
        var row = 0, start = 0, cursor = 0
        var tokens: [Int: [Token]] = [:]
        for record in output.split(separator: 10) {
            let fields = String(decoding: record, as: UTF8.self).split(separator: " ")
            guard fields.count == 3, let first = Int(fields[0]), let end = Int(fields[1]),
                  first >= cursor, end >= first, end <= bytes.count else { return nil }
            let role = String(fields[2])
            while cursor < end {
                let left = max(first, cursor)
                while cursor < end && bytes[cursor] != 10 { cursor += 1 }
                if left < cursor {
                    tokens[row, default: []].append(Token(bytes: (left - start)..<(cursor - start), role: role))
                }
                if cursor < end {
                    cursor += 1
                    start = cursor
                    row += 1
                }
            }
        }
        lines = tokens
    }
}

public extension Syntax {
    /// Keep a one-byte placeholder for each diff marker. Separate old and new sides so
    /// a deletion (such as an opening quote) cannot change the colors in the new code.
    static func parseDiff(_ diff: UnifiedDiff, extension ext: String, binary: URL) async -> Syntax? {
        guard languages[ext] != nil else { return nil }
        var old = "", new = ""
        for line in diff.lines {
            if Task.isCancelled { return nil }
            if line.old != nil { old += " " + line.text.dropFirst() }
            if line.new != nil { new += " " + line.text.dropFirst() }
            old += "\n"
            new += "\n"
            guard old.utf8.count <= 1_048_576, new.utf8.count <= 1_048_576 else { return nil }
        }
        let current = await parse(new, extension: ext, binary: binary)
        guard !Task.isCancelled else { return nil }
        let previous = diff.deletions > 0 ? await parse(old, extension: ext, binary: binary) : nil
        var rows = [Int: [Token]]()
        for line in diff.lines {
            if line.new != nil { rows[line.id] = current?.lines[line.id] }
            else if line.old != nil { rows[line.id] = previous?.lines[line.id] }
        }
        return Syntax(lines: rows)
    }

    private init(lines: [Int: [Token]]) { self.lines = lines }
}
