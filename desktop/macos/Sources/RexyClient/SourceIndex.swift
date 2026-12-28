import Foundation

public struct SourceIndex: Sendable {
    public struct Symbol: Identifiable, Sendable {
        public let id: Int
        public let name: String
    }
    public let symbols: [Symbol]

    public init(_ lines: [String]) {
        let declarations = try? NSRegularExpression(
            pattern: #"^\s*(?:(?:pub|public|private|internal|open|export|default|final|static|async|mutating|override)\s+)*(?:func|fn|class|struct|protocol|enum|trait|def|function|const|interface|type|actor|extension)\s+([A-Za-z_$][\w$]*)"#)
        var entries: [Symbol] = []
        for (i, text) in lines.enumerated() where !text.isEmpty && text.utf8.count < 8192 {
            if entries.count >= 300 || Task.isCancelled { break }
            let range = NSRange(text.startIndex..., in: text)
            if let match = declarations?.firstMatch(in: text, range: range), let name = Range(match.range(at: 1), in: text) {
                entries.append(Symbol(id: i + 1, name: String(text[name])))
            }
        }
        symbols = entries
    }

    public static func matches(_ text: String, in lines: [String]) async -> [Int] {
        guard !text.isEmpty else { return [] }
        var result: [Int] = []
        for i in lines.indices {
            if Task.isCancelled { return [] }
            if lines[i].localizedCaseInsensitiveContains(text) { result.append(i + 1) }
        }
        return result
    }
}

public struct DiffPair: Identifiable, Sendable {
    public let before: DiffLine?
    public let after: DiffLine?
    public var id: Int { before?.id ?? after?.id ?? -1 }

    public static func align(_ lines: [DiffLine]) -> [Self] {
        var pairs: [Self] = []
        var deleted = [DiffLine]()
        var added = [DiffLine]()
        func flush() {
            for i in 0..<max(deleted.count, added.count) {
                pairs.append(Self(before: i < deleted.count ? deleted[i] : nil, after: i < added.count ? added[i] : nil))
            }
            added.removeAll(keepingCapacity: true)
            deleted.removeAll(keepingCapacity: true)
        }
        for line in lines {
            switch line.style {
            case .removed:
                if !added.isEmpty { flush() }
                deleted.append(line)
            case .added: added.append(line)
            default:
                flush()
                pairs.append(Self(before: line, after: line))
            }
        }
        flush()
        return pairs
    }
}
