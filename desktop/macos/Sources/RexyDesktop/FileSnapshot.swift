import Foundation
import ImageIO
import PDFKit
import RexyClient
import UniformTypeIdentifiers

struct DocumentPart: Sendable {
    let title: String
    let text: String
    init(_ title: String, _ text: String) {
        self.title = title
        self.text = text
    }
}

struct FileSnapshot: Identifiable, Sendable {
    static let textLimit = 1024 * 1024
    static let images: Set<String> = ["png", "jpg", "jpeg", "heic", "heif", "webp", "gif", "tiff", "tif", "bmp"]
    static let binaryExtensions = images.union(["zip", "docx", "xlsx", "pptx", "pdf", "doc", "xls", "ppt"])
    let id = UUID()
    let name: String
    let kind: String
    let options: [DocumentPart]
    let fixed: Annotation?
    var selected = 0
    var edits = [Int: String]()
    var preview: String { edits[selected] ?? options[selected].text }
    var emptyText: Bool { fixed == nil && preview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    init(_ name: String, kind: String, fixed: Annotation) {
        self.name = name
        self.kind = kind
        self.fixed = fixed
        options = []
    }

    init(_ name: String, kind: String, parts: [DocumentPart], archive: Bool = false, combine: Bool = true) throws {
        self.name = name
        self.kind = kind
        fixed = nil
        let readable = parts.filter { !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        guard !readable.isEmpty else {
            throw ClientError("No readable text. For a scan, attach a page as an image.")
        }
        guard readable.reduce(0, { $0 + $1.text.utf8.count }) <= Self.textLimit else {
            throw ClientError("Choose up to 1 MiB of text or export fewer pages.")
        }
        var choices = [DocumentPart]()
        if combine, !archive, readable.count > 1 {
            let all = readable.map { "[\($0.title)]\n\($0.text)" }.joined(separator: "\n\n")
            if all.utf8.count <= 3500 { choices.append(DocumentPart("All text", all)) }
        }
        for part in readable {
            if part.text.utf8.count <= 3500 { choices.append(part); continue }
            // Split on UTF-8 scalar boundaries and prefer a whole paragraph or row.
            var tail = part.text[...]
            var pieces = [String]()
            while !tail.isEmpty {
                var end = tail.utf8.index(tail.startIndex, offsetBy: 3000, limitedBy: tail.endIndex) ?? tail.endIndex
                while end.samePosition(in: part.text.unicodeScalars) == nil { end = tail.utf8.index(before: end) }
                if end != tail.endIndex, let newline = tail[..<end].lastIndex(of: "\n"),
                   tail[..<newline].utf8.count >= 1400 {
                    end = tail.index(after: newline)
                }
                pieces.append(String(tail[..<end]))
                tail = tail[end...]
            }
            let prefix = kind == "Text" ? "" : part.title + " · "
            for (index, piece) in pieces.enumerated() {
                choices.append(DocumentPart("\(prefix)Part \(index + 1) of \(pieces.count)", piece))
            }
        }
        options = choices
    }

    var annotation: Annotation {
        if let fixed { return fixed }
        let part = options[selected]
        let title = kind == "Text" && part.title == "Full text" ? name : "\(name) · \(part.title)"
        let label = preview == part.text ? title : "\(title) · Edited"
        var item = Annotation(tabID: id, control: "Attached file: \(label)\n\(preview)\n[End of attachment]")
        item.localLabel = label
        return item
    }

    static func privateName(_ filename: String) -> Bool {
        let lower = filename.lowercased()
        return lower.hasPrefix(".env") || lower.hasPrefix("id_rsa") || lower.hasPrefix("id_ed25519")
            || lower.hasPrefix("id_ecdsa") || lower.hasPrefix("id_dsa")
            || [".netrc", ".npmrc", ".pypirc", "credentials"].contains(lower)
            || ["pem", "key", "p12", "pfx", "keychain", "keychain-db"].contains((lower as NSString).pathExtension)
    }

    static func text(_ data: Data) -> String? {
        let value: String?
        if data.starts(with: [255, 254]) || data.starts(with: [254, 255]) {
            value = String(data: data, encoding: .utf16)
        } else {
            value = String(data: data, encoding: .utf8)
        }
        guard let value, !value.unicodeScalars.contains(where: {
            $0.value < 32 && ![9, 10, 13].contains($0.value)
        }) else { return nil }
        return value.hasPrefix("\u{feff}") ? String(value.dropFirst()) : value
    }

    static func read(_ url: URL, imagesAllowed: Bool, projectPath: String? = nil, combineOffice: Bool = true) throws -> FileSnapshot {
        let name = projectPath ?? url.lastPathComponent
        guard url.isFileURL, !privateName(url.lastPathComponent), name.rangeOfCharacter(from: .controlCharacters) == nil else {
            throw ClientError("Choose a local file without credentials.")
        }
        let ext = url.pathExtension.lowercased()
        let fd = open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { throw ClientError("Choose a readable file, not a link.") }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? file.close() }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG, info.st_size > 0 else {
            throw ClientError("Choose a nonempty regular file.")
        }
        let limit = binaryExtensions.contains(ext) ? 20 : 1
        guard info.st_size <= limit * textLimit else { throw ClientError("Choose a file up to \(limit) MiB.") }
        guard let data = try file.read(upToCount: Int(info.st_size) + 1), data.count == info.st_size else {
            throw ClientError("The file changed while reading. Try again.")
        }
        switch ext {
        case "pdf":
            guard let pdf = PDFDocument(data: data), !pdf.isLocked, pdf.allowsCopying else {
                throw ClientError("Choose a readable PDF that allows copying.")
            }
            guard pdf.pageCount <= 250 else { throw ClientError("Export up to 250 pages at a time.") }
            var parts = [DocumentPart]()
            var remaining = textLimit
            for index in 0..<pdf.pageCount {
                try Task.checkCancellation()
                let text = pdf.page(at: index)?.string ?? ""
                remaining -= text.utf8.count
                guard remaining >= 0 else { throw ClientError("Export fewer PDF pages.") }
                parts.append(DocumentPart("Page \(index + 1)", text))
            }
            return try FileSnapshot(name, kind: "PDF text", parts: parts)
        case "docx", "xlsx", "pptx":
            let archive = try DocumentArchive(data, office: true)
            let parts = try OfficeText.parts(archive, type: ext)
            let kind = ext == "xlsx" ? "Stored cell values" : ext == "pptx" ? "Slide text" : "Word text"
            return try FileSnapshot(name, kind: kind, parts: parts, combine: combineOffice)
        case "zip":
            let archive = try DocumentArchive(data, office: false)
            return try FileSnapshot(name, kind: "ZIP", parts: archive.choices(), archive: true)
        case "doc", "xls", "ppt":
            throw ClientError("Save this file as .\(ext)x or PDF and try again.")
        case _ where images.contains(ext):
            guard imagesAllowed else { throw ClientError("Connect an image-capable ChatGPT or OpenAI model first.") }
            return try image(data, name: name)
        default:
            guard let content = text(data) else {
                throw ClientError("Unsupported file. Choose a text file, image, PDF, Office document or ZIP.")
            }
            return try FileSnapshot(name, kind: "Text", parts: [DocumentPart("Full text", content)])
        }
    }

    private static let imageLimit = 2_949_000
    private static let imageSide = 2048

    // Only the viewer passes a PNG encoded from decoded pixels. A file import
    // must always go through the decoder to strip metadata and extra frames.
    static func previewPNG(_ data: Data, pixels: CGImage, name: String) throws -> String {
        if data.count <= imageLimit, max(pixels.width, pixels.height) <= imageSide {
            return "data:image/png;base64," + data.base64EncodedString()
        }
        guard let result = try image(data, name: name).fixed?.image else {
            throw ClientError("Cannot prepare the image.")
        }
        return result
    }

    private static func image(_ data: Data, name: String) throws -> FileSnapshot {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let type = CGImageSourceGetType(source),
              let actual = UTType(type as String), images.contains(actual.preferredFilenameExtension ?? ""),
              let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let w = props[kCGImagePropertyPixelWidth] as? Int, let h = props[kCGImagePropertyPixelHeight] as? Int,
              w > 0, h > 0, w <= 64_000_000 / h else {
            throw ClientError("Choose a valid image up to 64 megapixels.")
        }
        for side in [imageSide, 1440, 960, 720] {
            let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                            kCGImageSourceCreateThumbnailWithTransform: true,
                                            kCGImageSourceThumbnailMaxPixelSize: side]
            let data = NSMutableData()
            guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
                  let dest = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else { break }
            CGImageDestinationAddImage(dest, image, nil)
            guard CGImageDestinationFinalize(dest), data.length <= imageLimit else { continue }
            let item = Annotation(tabID: UUID(), image: "data:image/png;base64," + data.base64EncodedString(),
                                  label: "\(name) · \(image.width) × \(image.height)")
            let kind = CGImageSourceGetCount(source) > 1 ? "First frame" : "Image"
            return FileSnapshot(name, kind: kind, fixed: item)
        }
        throw ClientError("Could not prepare this image. Try a smaller PNG or JPEG.")
    }
}
