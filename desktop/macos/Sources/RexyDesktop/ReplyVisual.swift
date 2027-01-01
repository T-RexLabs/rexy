import SwiftUI
import UniformTypeIdentifiers

/// The panel is presented only on an explicit export. Neither the file name nor
/// its destination is supplied by the answer.
struct VisualExport: View {
    let type: UTType
    let bytes: () -> Data?
    @State private var failure: String?

    var body: some View {
        let pdf = type == .pdf
        Button {
            let panel = NSSavePanel()
            panel.allowedContentTypes = [type]
            panel.nameFieldStringValue = pdf ? "Diagram.pdf" : "Chart.png"
            panel.begin { response in
                guard response == .OK, let url = panel.url else { return }
                guard let data = bytes() else { failure = "Could not render the image."; return }
                do { try data.write(to: url, options: .atomic) }
                catch { failure = error.localizedDescription }
            }
        } label: { Image(systemName: "square.and.arrow.up") }
        .iconControl(pdf ? "Export PDF" : "Export PNG", size: .compact)
        .alert("Export failed", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
            Button("OK") { failure = nil }
        } message: { Text(verbatim: failure ?? "") }
    }
}

/// Translate only complete statements from these small grammars. There is
/// no subprocess, include handling or network access.
enum AlternateDiagram {
    static func drawing(_ tag: String, _ source: String) -> String? {
        guard ["plantuml", "puml", "d2"].contains(tag), source.utf8.count <= 8192 else { return nil }
        var lines = source.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        let sequence = tag != "d2"
        if sequence {
            guard lines.first == "@startuml", lines.last == "@enduml" else { return nil }
            lines.removeLast()
            lines.removeFirst()
        }
        guard (1...48).contains(lines.count) else { return nil }
        var ids = [String: Int]()
        var result = [sequence ? "sequenceDiagram" : "flowchart TD"]
        func id(_ label: String) -> String {
            if let number = ids[label] { return "p\(number)" }
            let name = "p\(ids.count)"
            ids[label] = ids.count
            if sequence { result.append("participant \(name) as \(label)") }
            else { result.append("\(name)[\"\(label)\"]") }
            return name
        }
        for line in lines {
            guard let match = line.wholeMatch(of: #/([a-zA-Z_]\w{0,47})\s*(--?>)\s*([a-zA-Z_]\w{0,47})(?:\s*:\s*([\p{L}\d_ .?!-]{1,90}))?/#) else { return nil }
            let from = id(String(match.1))
            let to = id(String(match.3))
            if sequence {
                guard let label = match.4, ids.count <= 8 else { return nil }
                let arrow = match.2 == "->" ? "->>" : "-->>"
                result.append("\(from)\(arrow)\(to): \(label)")
            } else {
                guard match.2 == "->" else { return nil }
                let label = match.4.map { "|\($0)|" } ?? ""
                result.append("\(from) -->\(label) \(to)")
            }
        }
        return result.joined(separator: "\n")
    }
}
