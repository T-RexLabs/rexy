import Foundation
import RexyClient

/// Extract visible text and stored cell values. Do not evaluate formulas,
/// follow external relationships, or include slide notes and document metadata.
enum OfficeText {
    static func needs(_ path: String) -> Bool {
        ["word/document.xml", "xl/sharedStrings.xml", "xl/workbook.xml", "xl/_rels/workbook.xml.rels",
         "ppt/presentation.xml", "ppt/_rels/presentation.xml.rels"].contains(path)
        || path.hasPrefix("ppt/slides/slide") && path.hasSuffix(".xml")
        || path.hasPrefix("xl/worksheets/sheet") && path.hasSuffix(".xml")
    }

    private static let invalid = ClientError("Cannot read this Office document. Save an unlocked copy in the current Office format.")

    static func parts(_ archive: DocumentArchive, type: String) throws -> [DocumentPart] {
        func xml(_ path: String) throws -> XMLElement {
            try Task.checkCancellation()
            guard let data = archive.files[path], !data.contains(0),
                  let text = String(data: data, encoding: .utf8),
                  !text.contains("<!DOCTYPE"), !text.contains("<!ENTITY"),
                  let doc = try? XMLDocument(xmlString: text, options: [.nodeLoadExternalEntitiesNever, .nodePreserveWhitespace]),
                  let root = doc.rootElement() else { throw invalid }
            return root
        }
        if type == "docx" {
            let body = try xml("word/document.xml")
            return [DocumentPart("Document text", try paragraphs(body))]
        }
        let slides = type == "pptx"
        let base = slides ? "ppt" : "xl"
        let manifest = slides ? "presentation.xml" : "workbook.xml"
        let links = try xml("\(base)/_rels/\(manifest).rels")
        var paths = [String: String]()
        for link in try links.elements("Relationship") {
            guard link.value("TargetMode") != "External", let id = link.value("Id"),
                  let target = link.value("Target") else { continue }
            paths[id] = target.hasPrefix("/") ? String(target.dropFirst()) : base + "/" + target
        }
        let root = try xml("\(base)/\(manifest)")
        var strings = [String]()
        if !slides, archive.files["xl/sharedStrings.xml"] != nil {
            strings = try xml("xl/sharedStrings.xml").elements("si").map { try $0.runs() }
        }
        var result = [DocumentPart]()
        var remaining = FileSnapshot.textLimit
        var processed = Set<String>()
        for (index, item) in try root.elements(slides ? "sldId" : "sheet").enumerated() {
            if let state = item.value("state"), state != "visible" { continue }
            guard let id = item.attributes?.first(where: { $0.localName == "id" && $0.prefix?.isEmpty == false })?.stringValue,
                  let path = paths[id], processed.insert(path).inserted else { throw invalid }
            if !slides && path.hasPrefix("xl/chartsheets/") { continue }
            let page = try xml(path)
            if ["0", "false"].contains(page.value("show")) { continue }
            let label = slides ? "Slide \(index + 1)" : item.value("name") ?? "Sheet \(index + 1)"
            let content = try slides ? paragraphs(page) : cells(page, shared: strings, limit: remaining)
            if !content.isEmpty {
                remaining -= content.utf8.count
                guard remaining >= 0 else { throw ClientError("Export a smaller range of pages or rows.") }
                result.append(DocumentPart(label, content))
            }
        }
        return result
    }

    private static func paragraphs(_ root: XMLElement) throws -> String {
        try root.elements("p").compactMap { paragraph in
            let text = try paragraph.runs()
            return text.isEmpty ? nil : text
        }.joined(separator: "\n")
    }

    private static func cells(_ page: XMLElement, shared: [String], limit: Int) throws -> String {
        var hidden = IndexSet()
        for col in try page.elements("col") where ["1", "true"].contains(col.value("hidden")) {
            guard let start = Int(col.value("min") ?? ""), let end = Int(col.value("max") ?? ""),
                  start >= 1, end >= start, end <= 16_384 else { throw invalid }
            hidden.insert(integersIn: start...end)
        }
        var result = ""
        for row in try page.elements("row") where !["1", "true"].contains(row.value("hidden")) {
            for cell in row.children?.compactMap({ $0 as? XMLElement }) ?? [] where cell.localName == "c" {
                let address = cell.value("r") ?? "Cell"
                if !hidden.isEmpty {
                    let letters = address.utf8.prefix { (65...90).contains($0) }
                    guard (1...3).contains(letters.count) else { throw invalid }
                    let column = letters.reduce(0) { $0 * 26 + Int($1) - 64 }
                    if hidden.contains(column) { continue }
                }
                let stored = cell.children?.first { $0.localName == "v" }?.stringValue ?? ""
                let value: String
                switch cell.value("t") {
                case "inlineStr": value = try cell.runs()
                case "s":
                    guard let index = Int(stored), shared.indices.contains(index) else { throw invalid }
                    value = shared[index]
                case "b": value = stored == "1" ? "TRUE" : "FALSE"
                default: value = stored
                }
                guard !value.isEmpty else { continue }
                guard value.utf8.count + result.utf8.count + address.utf8.count + 3 <= limit else {
                    throw ClientError("Export a smaller range of rows.")
                }
                result += "\(address): \(value)\n"
            }
        }
        return result
    }
}

private extension XMLElement {
    func elements(_ local: String) throws -> [XMLElement] {
        try nodes(forXPath: ".//*[local-name()='\(local)']").compactMap { $0 as? XMLElement }
    }

    func value(_ attribute: String) -> String? { self.attribute(forName: attribute)?.stringValue }

    func runs() throws -> String {
        try nodes(forXPath: ".//*[local-name()='t' or local-name()='tab' or local-name()='br']").map {
            switch $0.localName {
            case "tab": return "\t"
            case "br": return "\n"
            default: return $0.stringValue ?? ""
            }
        }.joined()
    }
}
