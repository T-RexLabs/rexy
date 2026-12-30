import Foundation
import RexyClient

extension LibraryStore {
    static func read(_ url: URL, limit: Int = FileSnapshot.textLimit + 65_536) throws -> Data {
        let descriptor = open(url.path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC)
        guard descriptor >= 0 else { throw ClientError("Cannot open \(url.lastPathComponent).") }
        let file = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        defer { try? file.close() }
        var info = stat()
        guard fstat(descriptor, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
              info.st_size <= limit, info.st_nlink == 1 else {
            throw ClientError("Check file type, links and size of \(url.lastPathComponent).")
        }
        let bytes = try file.read(upToCount: limit + 1) ?? Data()
        guard bytes.count <= limit else { throw ClientError("File too large.") }
        return bytes
    }

    static func checkDirectory(_ url: URL) throws {
        let values = try url.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
        guard values.isDirectory == true, values.isSymbolicLink == false else {
            throw ClientError("Choose a folder without symbolic links.")
        }
    }

    func keys(in root: URL) throws -> Set<String> {
        let names = try FileManager.default.contentsOfDirectory(atPath: root.path)
        return Set(names.filter { $0.count == 64 && $0.allSatisfy(\.isHexDigit) })
    }

    private func binding(_ key: String, in root: URL) throws -> LibraryItem {
        guard key.count == 64, key.allSatisfy(\.isHexDigit) else { throw ClientError("Invalid source key.") }
        let directory = root.appendingPathComponent(key)
        try Self.checkDirectory(directory)
        let bytes = try Self.read(directory.appendingPathComponent("item.json"), limit: 8 << 20)
        let item = try JSONDecoder().decode(LibraryItem.self, from: bytes)
        guard item.saved != nil, item.digest == key else { throw ClientError("Source identity mismatch.") }
        return item
    }

    func readItem(_ key: String, from root: URL) throws -> LibraryItem {
        var item = try binding(key, in: root)
        guard let page = item.page else { throw ClientError("Page missing.") }
        let path = root.appendingPathComponent("Pages").appendingPathComponent(page.filename)
        try MarkdownPage(Self.read(path)).read(into: &item)
        return item
    }

    func imageDataURL(_ asset: String, in directory: URL) throws -> String {
        try Self.checkDirectory(directory)
        let data = try Self.read(directory.appendingPathComponent(asset), limit: 16 << 20)
        return "data:image/" + (asset as NSString).pathExtension + ";base64," + data.base64EncodedString()
    }

    /// The private binding retains provenance and the original membership date, never the body.
    func insert(_ item: LibraryItem, image: String?, source: MarkdownPage?, in root: URL, restoring: Bool = false) throws -> LibraryItem {
        let files = FileManager.default
        let destination = root.appendingPathComponent(item.digest)
        guard !files.fileExists(atPath: destination.path) else { throw ClientError("Already saved in Library.") }
        let staging = root.appendingPathComponent("." + UUID().uuidString)
        try files.createDirectory(at: staging, withIntermediateDirectories: false)
        defer { try? files.removeItem(at: staging) }

        var copy = item
        var page = item.page ?? PageProperties()
        let pages = root.appendingPathComponent("Pages")
        var written = [URL]()
        do {
            if item.kind == .image {
                guard let image, let comma = image.firstIndex(of: ","),
                      let format = ["png", "jpeg", "webp", "gif"].first(where: { image.hasPrefix("data:image/" + $0 + ";base64,") }),
                      let data = Data(base64Encoded: String(image[image.index(after: comma)...])),
                      data.count <= 16 << 20 else { throw ClientError("The original image is unavailable.") }
                let filename = page.id.uuidString.lowercased() + "." + format
                let url = pages.appendingPathComponent("assets").appendingPathComponent(filename)
                try data.write(to: url, options: .withoutOverwriting)
                written.append(url)
                page.asset = filename
            }
            copy.page = page
            let original = try source ?? MarkdownPage(Data())
            let bytes = try restoring ? original.original : original.encoded(copy)
            try MarkdownPage(bytes).read(into: &copy)
            let url = pages.appendingPathComponent(page.filename)
            guard !files.fileExists(atPath: url.path) else {
                throw ClientError("Duplicate page ID. This page is already in Library.")
            }
            try bytes.write(to: url, options: .withoutOverwriting)
            written.append(url)

            var metadata = copy
            metadata.text = ""
            metadata.name = ""
            metadata.page = PageProperties(id: page.id, asset: page.asset)
            try JSONEncoder().encode(metadata).write(to: staging.appendingPathComponent("item.json"))
            try files.moveItem(at: staging, to: destination)
            return copy
        } catch {
            for url in written { try? files.removeItem(at: url) }
            throw error
        }
    }

    func erase(_ item: LibraryItem) throws {
        guard let page = item.page else { throw ClientError("Missing page identity.") }
        let files = FileManager.default
        try files.removeItem(at: pages.appendingPathComponent(page.filename))
        if let asset = page.asset { try files.removeItem(at: assets.appendingPathComponent(asset)) }
        try files.removeItem(at: directory(item))
    }

    /// Under the store lock, publish only a complete verified generation. Interrupted stages are invisible.
    func prepare() throws {
        let files = FileManager.default
        if files.fileExists(atPath: folder.path) {
            for url in [legacy, folder, pages, assets] { try Self.checkDirectory(url) }
            return
        }
        try files.createDirectory(at: legacy, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try Self.checkDirectory(legacy)
        let staging = legacy.appendingPathComponent(".migration-" + UUID().uuidString)
        let migratedAssets = staging.appendingPathComponent("Pages/assets")
        try files.createDirectory(at: migratedAssets, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? files.removeItem(at: staging) }
        let catalog = legacy.appendingPathComponent("collections.json")
        let records = files.fileExists(atPath: catalog.path) ? try Self.read(catalog, limit: 16 << 20) : nil
        let groups = try records.map { try JSONDecoder().decode([KnowledgeCollection].self, from: $0) } ?? []
        let originals = try keys(in: legacy)
        for key in originals {
            try Task.checkCancellation()
            let old = try binding(key, in: legacy)
            let image = old.kind == .image ? try legacyImage(key) : nil
            let copy = try insert(old, image: image, source: nil, in: staging)
            if let asset = copy.page?.asset, try imageDataURL(asset, in: migratedAssets) != image {
                throw ClientError("The image copy did not match. Kept the original Library.")
            }
        }
        for key in originals {
            let item = try readItem(key, from: staging)
            let old = try binding(key, in: legacy)
            guard item.saved == old.saved, item.name == old.name, item.text.utf8.elementsEqual(old.text.utf8),
                  groups.allSatisfy({ $0.members[key] == nil || $0.contains(item) }) else {
                throw ClientError("A source changed during conversion. Kept the original Library.")
            }
            if let asset = item.page?.asset, try imageDataURL(asset, in: migratedAssets) != legacyImage(key) {
                throw ClientError("An image changed during conversion. Kept the original Library.")
            }
        }
        guard try keys(in: legacy) == originals, try keys(in: staging) == originals,
              Set(groups.map(\.id)).count == groups.count,
              groups.allSatisfy({ Set($0.members.keys).isSubset(of: originals) }),
              files.fileExists(atPath: catalog.path) == (records != nil) else {
            throw ClientError("Check the original Library for missing or duplicate sources.")
        }
        if let records {
            guard try Self.read(catalog, limit: 16 << 20) == records else { throw ClientError("Memberships changed. Retry.") }
            try records.write(to: staging.appendingPathComponent("collections.json"))
        }
        try files.moveItem(at: staging, to: folder)
    }

    private func legacyImage(_ key: String) throws -> String {
        let bytes = try Self.read(legacy.appendingPathComponent(key).appendingPathComponent("image"), limit: 24 << 20)
        return String(decoding: bytes, as: UTF8.self)
    }
}
