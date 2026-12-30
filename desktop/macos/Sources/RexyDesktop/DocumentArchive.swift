import CArchive
import Foundation
import RexyClient

/// Decompress only document parts or previewable text. Never create archive
/// paths, follow links, unpack nested archives or invoke a helper process.
struct DocumentArchive {
    var files: [String: Data] = [:]
    var names = [String]()

    init(_ data: Data, office: Bool) throws {
        let invalid = ClientError(office
            ? "Cannot read this Office document. Save an unlocked copy and try again."
            : "Cannot read this ZIP. Check that it is intact and unlocked.")
        try data.withUnsafeBytes { bytes in
            guard let reader = archive_read_new() else { throw invalid }
            defer { archive_read_free(reader) }
            guard archive_read_support_format_zip_seekable(reader) == 0,
                  archive_read_open_memory(reader, bytes.baseAddress, bytes.count) == 0 else { throw invalid }
            var budget = 12 * 1024 * 1024
            var seen = Set<String>()
            var buffer = [UInt8](repeating: 0, count: 32_768)
            while true {
                try Task.checkCancellation()
                var entry: OpaquePointer?
                let result = archive_read_next_header(reader, &entry)
                if result == 1 { break } // ARCHIVE_EOF
                guard result == 0, let entry, let path = archive_entry_pathname_utf8(entry),
                      let name = String(validatingUTF8: path), !name.isEmpty, name.utf8.count <= 512,
                      !name.hasPrefix("/"), !name.contains("\\"),
                      !name.split(separator: "/").contains(".."),
                      name.rangeOfCharacter(from: .controlCharacters) == nil,
                      seen.insert(name).inserted, seen.count <= 1024 else { throw invalid }
                if archive_entry_filetype(entry) == S_IFDIR { continue }
                guard archive_entry_filetype(entry) == S_IFREG, archive_entry_is_encrypted(entry) == 0 else {
                    throw ClientError("Remove links or encrypted entries from this archive first.")
                }
                if !office {
                    guard !name.split(separator: "/").contains(where: { FileSnapshot.privateName(String($0)) }) else {
                        throw ClientError("Remove private key and environment files from the ZIP first.")
                    }
                    names.append(name)
                }
                let size = archive_entry_size(entry)
                if office {
                    guard OfficeText.needs(name) else { continue }
                } else {
                    guard size <= FileSnapshot.textLimit, !name.contains("__MACOSX/"),
                          !FileSnapshot.binaryExtensions.contains((name as NSString).pathExtension.lowercased()) else { continue }
                }
                guard size >= 0, size <= budget else { throw ClientError("Choose a smaller archive or document.") }
                var part = Data()
                while true {
                    let count = buffer.withUnsafeMutableBytes { archive_read_data(reader, $0.baseAddress, $0.count) }
                    if count == 0 { break }
                    guard count > 0, count <= budget, part.count + count <= size else { throw invalid }
                    budget -= count
                    part.append(buffer, count: count)
                }
                guard part.count == size else { throw invalid }
                files[name] = part
            }
        }
    }

    func choices() throws -> [DocumentPart] {
        guard !names.isEmpty else { throw ClientError("This ZIP has no files.") }
        let listing = names.sorted().joined(separator: "\n")
        var parts = [DocumentPart("File list only", listing)]
        for name in names.sorted() {
            if let data = files[name], let text = FileSnapshot.text(data) {
                parts.append(DocumentPart(name, text))
            }
        }
        return parts
    }
}
