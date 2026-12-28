import RexyClient
import SwiftUI

struct CodeLine: View {
    let line: String
    let tokens: [Syntax.Token]?

    static let helper: URL = {
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/rexy-highlight")
        if !FileManager.default.isExecutableFile(atPath: bundled.path),
           let path = ProcessInfo.processInfo.environment["REXY_DESKTOP_HIGHLIGHT"], path.hasPrefix("/") {
            return URL(fileURLWithPath: path)
        }
        return bundled
    }()

    var body: some View {
        Text(colored).textSelection(.enabled)
    }

    private var colored: AttributedString {
        var result = AttributedString(line)
        guard let tokens, tokens.count <= 1024 else { return result }
        let bytes = line.utf8
        for token in tokens {
            guard token.bytes.upperBound <= bytes.count,
                  let a = AttributedString.Index(bytes.index(bytes.startIndex, offsetBy: token.bytes.lowerBound), within: result),
                  let b = AttributedString.Index(bytes.index(bytes.startIndex, offsetBy: token.bytes.upperBound), within: result)
            else { continue }
            result[a..<b].foregroundColor = Self.color(token.role)
        }
        return result
    }

    private static func color(_ role: String) -> Color {
        switch role {
        case "comment": FlightDeck.muted
        case "keyword", "tag", "operator": FlightDeck.accent
        case "string": FlightDeck.success
        case "constant", "number", "boolean": FlightDeck.warning
        case "constructor", "type", "function": FlightDeck.working
        case "property", "attribute", "module": FlightDeck.inlineCode
        case "punctuation": FlightDeck.muted
        default: FlightDeck.emphasis
        }
    }
}

struct AssistantText: View {
    @EnvironmentObject private var model: DesktopModel
    let text: String

    var body: some View {
        let sections = text.components(separatedBy: "```")
        ForEach(sections.indices, id: \.self) { i in
            if i.isMultiple(of: 2) {
                if !sections[i].isEmpty {
                    Text(render(sections[i].trimmingCharacters(in: .newlines)))
                        .tint(FlightDeck.inlineCode)
                        .environment(\.openURL, OpenURLAction { url in
                            model.follow(url)
                            return .handled
                        })
                }
            } else if let end = sections[i].firstIndex(of: "\n") {
                let language = String(sections[i][..<end]).lowercased()
                let source = String(sections[i][sections[i].index(after: end)...])
                if language == "rexy", let action = DesktopAction(source) {
                    Button { model.execute(action) } label: {
                        Label(action.title, systemImage: "arrow.up.forward.app")
                            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    }
                    .buttonStyle(.bordered).help("Run this proposed workspace action")
                } else { FencedCode(language: language, source: source) }
            } else {
                Text(verbatim: sections[i]).monospaced()
            }
        }
    }

    private func render(_ text: String) -> AttributedString {
        var result = AttributedString()
        for (index, line) in text.components(separatedBy: "\n").enumerated() {
            if index > 0 { result += AttributedString("\n") }
            let heading = line.prefix { $0 == "#" }.count
            let isHeading = (1...6).contains(heading) && line.dropFirst(heading).first == " "
            var body = isHeading ? String(line.dropFirst(heading + 1)) : line
            if body.hasPrefix("- ") || body.hasPrefix("* ") { body = "•  " + body.dropFirst(2) }
            var part = (try? AttributedString(markdown: body,
                options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(body)
            if isHeading { part.font = heading == 1 ? Font.title3.bold() : Font.headline }
            for run in part.runs where run.inlinePresentationIntent?.contains(.code) == true {
                let value = String(part[run.range].characters)
                part[run.range].font = Font.system(size: 14, design: .monospaced)
                part[run.range].foregroundColor = FlightDeck.inlineCode
                part[run.range].backgroundColor = FlightDeck.field
                part[run.range].link = WorkspaceReference.link(value)
            }
            result += part
        }
        return result
    }
}

private struct FencedCode: View {
    let language: String
    let source: String
    @State private var syntax: Syntax?

    var body: some View {
        let ext = ["javascript": "js", "typescript": "ts", "python": "py",
                   "rust": "rs", "shell": "sh"][language] ?? language
        let lines = source.components(separatedBy: "\n")
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(Syntax.languages[ext] ?? language).lineLimit(1)
                Spacer()
                Button("Copy code") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(source, forType: .string)
                }.buttonStyle(.plain)
            }
            .font(.caption).foregroundStyle(FlightDeck.muted)
            Divider()
            ForEach(lines.indices, id: \.self) { i in
                CodeLine(line: lines[i], tokens: syntax?.lines[i]).font(.callout.monospaced())
            }
        }
        .padding(10)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
        .task(id: [ext, source]) {
            syntax = nil
            let parsed = await Syntax.parse(source, extension: ext, binary: CodeLine.helper)
            if !Task.isCancelled { syntax = parsed }
        }
    }
}
