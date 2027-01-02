import AppKit

/// TextKit selections use UTF-16 offsets. Keep each command a single undoable replacement.
struct PageEdit {
    let range: NSRange
    let text: String
    let selection: NSRange

    init(range: NSRange, text: String) {
        self.range = range
        self.text = text
        self.selection = NSRange(location: range.location + text.utf16.count, length: 0)
    }

    init(range: NSRange, text: String, selection: NSRange) {
        self.range = range
        self.text = text
        self.selection = selection
    }

    static func wrap(_ source: NSString, _ range: NSRange, with mark: String) -> Self {
        let width = mark.utf16.count
        let value = source.substring(with: range)
        func surrounded(by marker: String) -> Bool {
            let count = marker.utf16.count
            guard range.location >= count, NSMaxRange(range) + count <= source.length else { return false }
            let left = NSRange(location: range.location - count, length: count)
            let right = NSRange(location: NSMaxRange(range), length: count)
            return source.substring(with: left) == marker && source.substring(with: right) == marker
        }

        // Italic on a bold selection should keep the existing bold markers.
        let boldOnly = mark == "*" && surrounded(by: "**") && !surrounded(by: "***")
        if !boldOnly && surrounded(by: mark) {
            let outer = NSRange(location: range.location - width, length: range.length + width * 2)
            return Self(range: outer, text: value, selection: NSRange(location: outer.location, length: range.length))
        }
        let inner = NSRange(location: range.location + width, length: range.length)
        return Self(range: range, text: mark + value + mark, selection: inner)
    }

    /// Convert whole paragraphs without changing the line separators or fenced examples.
    static func heading(_ source: String, _ range: NSRange, level: Int) -> Self? {
        guard (0...6).contains(level), Range(range, in: source) != nil else { return nil }
        let string = source as NSString
        var lines = string.lineRange(for: range)
        let raw = string.substring(with: lines)
        if let newline = raw.last, newline.isNewline { lines.length -= String(newline).utf16.count }
        guard let span = Range(lines, in: source) else { return nil }
        var fence = PageFence()
        for line in source[..<span.lowerBound].split(whereSeparator: \.isNewline) { _ = fence.consumes(line) }
        let mark = level == 0 ? "" : String(repeating: "#", count: level) + " "
        var result = ""
        var caret = range.location
        var cursor = span.lowerBound
        repeat {
            let line = source[cursor..<span.upperBound].prefix(while: { !$0.isNewline })
            if fence.consumes(line) || (range.length > 0 && line.allSatisfy(\.isWhitespace)) {
                result += line
            } else {
                let previous = line.prefixMatch(of: #/#{1,6} +/#)?.output.count ?? 0
                result += mark + line.dropFirst(previous)
                if range.length == 0 {
                    caret = max(lines.location, range.location - previous) + mark.utf16.count
                }
            }
            cursor = line.endIndex
            if cursor < span.upperBound {
                result.append(source[cursor])
                cursor = source.index(after: cursor)
            }
        } while cursor < span.upperBound
        guard result != source[span] else { return nil }
        let selection = range.length == 0 ? NSRange(location: caret, length: 0)
            : NSRange(location: lines.location, length: result.utf16.count)
        return Self(range: lines, text: result, selection: selection)
    }

    static func prefix(_ source: NSString, _ range: NSRange, with mark: String) -> Self {
        var lines = source.lineRange(for: range)
        let raw = source.substring(with: lines)
        if let newline = raw.last, newline.isNewline { lines.length -= String(newline).utf16.count }
        let parts = source.substring(with: lines).components(separatedBy: "\n")
        let remove = parts.allSatisfy { $0.hasPrefix(mark) }
        let text = parts.map { remove ? String($0.dropFirst(mark.count)) : mark + $0 }.joined(separator: "\n")
        if range.length == 0 {
            let offset = max(lines.location, range.location + (remove ? -1 : 1) * mark.utf16.count)
            return Self(range: lines, text: text, selection: NSRange(location: offset, length: 0))
        }
        return Self(range: lines, text: text, selection: NSRange(location: lines.location, length: text.utf16.count))
    }
}

struct PageLinkChoice: Identifiable {
    let id: UUID
    let name: String
    let detail: String
    let filename: String

    static func matches(in scope: LibraryScope, excluding current: UUID, query: String) -> [Self] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return scope.outline.rows.compactMap { row in
            guard row.id != current, let item = scope.tree.pages[row.id], let page = item.page,
                  term.isEmpty || row.label.localizedStandardContains(term) else { return nil }
            let parent = scope.outline.parents[row.id].flatMap { scope.tree.pages[$0]?.name }
            let detail = parent ?? scope.group.name
            return Self(id: row.id, name: item.name, detail: row.label == item.name ? detail :
                        detail + " · " + page.id.uuidString.prefix(6), filename: page.filename)
        }
    }

    /// Health selects the filename inside an existing link. Keep its label and fragment.
    func replacement(in text: String, range: NSRange, label: String) -> String {
        if let span = Range(range, in: text), label.hasSuffix(".md"),
           UUID(uuidString: String(label.dropLast(3))) != nil,
           text[..<span.lowerBound].hasSuffix("](") || text[..<span.lowerBound].hasSuffix("](./"),
           text[span.upperBound...].hasPrefix(")") || text[span.upperBound...].hasPrefix("#") {
            return filename
        }
        return markdown(label: label)
    }

    func markdown(label: String) -> String {
        LibraryItem.markdownLink(label: label.isEmpty ? name : label, filename: filename)
    }
}
