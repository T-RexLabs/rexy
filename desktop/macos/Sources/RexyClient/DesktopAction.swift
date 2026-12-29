import Foundation

/// A proposal has no authority. The desktop resolves its target when the operator clicks it.
public enum DesktopAction: Equatable, Sendable {
    case web(URL), file(String), select(String), find(String), move(Int, Int), review, refresh

    public static let instructions = """

    Desktop actions are proposals. To suggest one, use a fenced rexy block with one line:
    web http://localhost:3000 | file relative/path | select h1 | find literal text | move 0 12 | review | refresh
    Choose just one command per block. Never claim it ran. The operator must click it. Review only opens a proposal dialog.
    """

    public static func userText(_ text: String) -> String {
        let suffix = "\n" + instructions
        return text.hasSuffix(suffix) ? String(text.dropLast(suffix.count)) : text
    }

    /// Do not turn a captured origin, a file excerpt or our examples into a navigation suggestion.
    public static func requestedPage(in text: String) -> URL? {
        pageRequest(in: text)?.url
    }

    public static func pageRequest(in text: String) -> (url: URL, selector: String?)? {
        let prose = userText(text).components(separatedBy: "\n\n").first ?? ""
        guard !prose.contains(" · Web "), !prose.hasPrefix("Project file: "), !prose.hasPrefix("Attached file: "),
              !prose.hasPrefix("Review #"), !prose.contains("```") else { return nil }
        let punctuation = CharacterSet(charactersIn: ".,!?;()<>\"‘’“”`")
        var page: URL?
        for word in prose.split(whereSeparator: \.isWhitespace) {
            let value = String(word).trimmingCharacters(in: punctuation)
            if let url = WorkspaceReference.link(value), url.scheme == "http" || url.scheme == "https" {
                if let page { return (page, nil) }
                page = url
            }
        }
        guard let page else { return nil }
        return (page, explicitSelector(in: prose))
    }

    // Only offer a local shortcut for a single explicit selector. Never
    // guess a selector from a description like "select the main link".
    private static func explicitSelector(in prose: String) -> String? {
        let words = prose.split(whereSeparator: \.isWhitespace)
        let lower = words.map { $0.lowercased() }
        guard let verb = lower.firstIndex(of: "select"), lower.lastIndex(of: "select") == verb,
              !lower[..<verb].contains(where: { ["no", "not", "never", "don't", "don’t"].contains($0) }),
              verb == 0 || lower[verb - 1] == "and" || lower[verb - 1] == "please" ||
                lower[verb - 1].hasSuffix(".") else { return nil }
        var tail = words.dropFirst(verb + 1)
        if tail.first?.lowercased() == "the" { tail = tail.dropFirst() }
        guard let word = tail.first else { return nil }
        let value = word.hasSuffix(".") ? String(word.dropLast()) : String(word)
        let selector = value.trimmingCharacters(in: CharacterSet(charactersIn: "“”\"'\u{60}"))
        guard selector.range(of: #"^(?:[.#][A-Za-z_-][\w-]*|h[1-6])$"#, options: .regularExpression) != nil,
              case .select(let valid) = DesktopAction("select " + selector) else { return nil }
        return valid
    }

    public init?(_ command: String) {
        let line = command.trimmingCharacters(in: .whitespacesAndNewlines)
        guard line.utf8.count <= 512, line.rangeOfCharacter(from: .controlCharacters) == nil else { return nil }
        let fields = line.split(separator: " ", maxSplits: 1)
        let arg = fields.count == 2 ? String(fields[1]) : ""
        switch fields.first {
        case "web":
            guard let url = WorkspaceReference.link(arg), ["http","https"].contains(url.scheme ?? "") else { return nil }
            self = .web(url)
        case "file":
            guard !arg.isEmpty, !arg.contains(":"), !arg.hasPrefix("/"), !arg.split(separator: "/").contains("..") else { return nil }
            self = .file(arg)
        case "find" where !arg.isEmpty: self = .find(arg)
        case "select":
            guard arg.range(of: "^[#.a-zA-Z][a-zA-Z0-9._#-]{0,80}$", options: .regularExpression) != nil else { return nil }
            self = .select(arg)
        case "move":
            let values = arg.split(separator: " ")
            guard values.count == 2, let x = Int(values[0]), let y = Int(values[1]),
                  (-2000...2000).contains(x), (-2000...2000).contains(y) else { return nil }
            self = .move(x,y)
        case "review" where arg.isEmpty: self = .review
        case "refresh" where arg.isEmpty: self = .refresh
        default: return nil
        }
    }

    public var title: String {
        switch self {
        case .web(let url): "Open " + url.absoluteString
        case .file(let path): "Show " + path
        case .find(let text): "Find source for “" + text + "”"
        case .select(let selector): "Select " + selector + " in current page"
        case .move(let x, let y): "Preview move (\(x), \(y)) on selected target"
        case .review: "Prepare review request…"
        case .refresh: "Reload current page"
        }
    }

    public struct Match: Identifiable, Sendable {
        public let id: String
        public let line: Int
    }

    public static func sources(containing text: String, in root: URL) async -> [Match] {
        // Foundation enumerates the real /private/var path even for a /var URL on macOS.
        let root = root.resolvingSymlinksInPath().standardizedFileURL
        let base = root.pathComponents
        let keys: [URLResourceKey] = [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey, .fileSizeKey]
        guard !text.isEmpty, let files = FileManager.default.enumerator(at: root, includingPropertiesForKeys: keys,
                options: [.skipsHiddenFiles, .skipsPackageDescendants]) else { return [] }
        var result: [Match] = []
        var remaining = 32 * 1024 * 1024
        for case let url as URL in files.prefix(10000) {
            if Task.isCancelled || result.count == 30 || remaining <= 0 { break }
            guard let info = try? url.resourceValues(forKeys: Set(keys)), info.isSymbolicLink == false else { continue }
            if info.isDirectory == true {
                if ["node_modules","target","build","vendor","dist"].contains(url.lastPathComponent) { files.skipDescendants() }
                continue
            }
            guard info.isRegularFile == true, let size = info.fileSize, size < 1_048_576,
                  Syntax.languages[url.pathExtension.lowercased()] != nil ||
                    ["vue","svelte","astro","md","mdx"].contains(url.pathExtension.lowercased()) else { continue }
            let canonical = url.resolvingSymlinksInPath().standardizedFileURL
            let components = canonical.pathComponents
            guard components.starts(with: base), components.count > base.count else { continue }
            remaining -= size
            guard let content = try? String(contentsOf: canonical, encoding: .utf8),
                  let range = content.range(of: text, options: [.literal,.caseInsensitive]) else { continue }
            let line = content[..<range.lowerBound].utf8.lazy.filter { $0 == 10 }.count + 1
            result.append(Match(id: components.dropFirst(base.count).joined(separator: "/"), line: line))
        }
        return result
    }
}
