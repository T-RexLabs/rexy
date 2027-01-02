import CryptoKit
import Darwin
import Foundation
import RexyClient
import SQLite3

/// Own the data directory until the last window closes. Recovery never starts a server.
final class DesktopDataLock {
    private let handle: FileHandle

    init(root: URL) throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        let fd = open(root.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { throw ClientError("Cannot open the Desktop data folder.") }
        handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            throw ClientError("Quit the other copy of Rexy before opening this data folder.")
        }
    }
}

/// A snapshot is local to this Mac. Project identities and absolute paths must
/// still refer to the same folders. Provider configuration stays outside the copy.
struct DesktopBackup {
    struct Record: Codable, Identifiable {
        let id: UUID
        let date: Date
        let build: Int
        let safety: Bool
        let bytes: Int64
    }

    private struct Manifest: Codable {
        let format: Int
        let record: Record
        let hashes: [String: Data]
    }

    let root: URL
    let build: Int
    let defaults: UserDefaults
    init(root: URL, build: Int, defaults: UserDefaults) {
        self.root = root
        self.build = build
        self.defaults = defaults
    }

    private let files = FileManager.default
    private let folders = ["Sessions", "ConversationMoves"]
    private let preferences = "Preferences.plist"
    private let invalid = ClientError("The backup is incomplete or damaged. Choose another copy.")
    private var pending: URL { root.appendingPathComponent("Restore.pending") }
    var backups: URL { root.appendingPathComponent("Backups") }
    var interrupted: Bool { files.fileExists(atPath: pending.path) }
    var requiresRecovery: Bool { interrupted || defaults.integer(forKey: "desktop.dataBuild") > build }

    private func createFolder(_ url: URL) throws {
        try files.createDirectory(at: url, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    }

    private func requireDirectory(_ url: URL) throws {
        guard try files.attributesOfItem(atPath: url.path)[.type] as? FileAttributeType == .typeDirectory else {
            throw invalid
        }
    }

    private func included(_ key: String) -> Bool {
        ["desktop.projectIndex.v1", "desktop.projectOrder.v1", "desktop.draftArchive.v1",
         "desktop.resumeProject"].contains(key) || key.hasPrefix("desktop.tabs.") || key.hasPrefix("desktop.knowledge.")
    }

    static func projectIndex(_ value: Any?) throws -> [String: ProjectHistory] {
        guard let value else { return [:] }
        guard let data = value as? Data else { throw ClientError("Invalid project index.") }
        return try JSONDecoder().decode([String: ProjectHistory].self, from: data)
    }

    private func settings(in directory: URL, dataRoot: URL) throws -> [String: Any] {
        let data = try Data(contentsOf: directory.appendingPathComponent(preferences))
        guard let values = try PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              values.keys.allSatisfy(included) else { throw invalid }
        _ = try Self.projectIndex(values["desktop.projectIndex.v1"])
        if let name = values["desktop.draftArchive.v1"] {
            guard let text = name as? String, UUID(uuidString: text) != nil else { throw invalid }
            _ = try DraftArchive.read(dataRoot.appendingPathComponent("Sessions/Drafts/\(text).json"))
        }
        return values
    }

    // Hash in chunks. Never follow links, import devices or trust a path from a manifest.
    private func digest(_ url: URL) throws -> Data {
        guard try files.attributesOfItem(atPath: url.path)[.type] as? FileAttributeType == .typeRegular else {
            throw invalid
        }
        let input = try FileHandle(forReadingFrom: url)
        defer { try? input.close() }
        var hash = SHA256()
        while let chunk = try input.read(upToCount: 1 << 20), !chunk.isEmpty { hash.update(data: chunk) }
        return Data(hash.finalize())
    }

    // Check an isolated copy. Opening a database with a WAL can create a shared
    // memory file even for a reader. Never change the backup during verification.
    private func checkDatabase(_ url: URL) throws {
        let scratch = root.appendingPathComponent(UUID().uuidString)
        try createFolder(scratch)
        defer { try? files.removeItem(at: scratch) }
        let db = scratch.appendingPathComponent("check.sqlite3")
        try files.copyItem(at: url, to: db)
        let wal = url.path + "-wal"
        if files.fileExists(atPath: wal) {
            _ = try digest(URL(fileURLWithPath: wal))
            try files.copyItem(atPath: wal, toPath: db.path + "-wal")
        }
        var connection: OpaquePointer?
        defer { sqlite3_close(connection) }
        // WAL databases can need a new shared memory file. Only the scratch copy is writable.
        guard try db.resourceValues(forKeys: [.fileSizeKey]).fileSize != 0,
              sqlite3_open_v2(db.path, &connection, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK else { throw invalid }
        var statement: OpaquePointer?
        defer { sqlite3_finalize(statement) }
        guard sqlite3_prepare_v2(connection, "PRAGMA quick_check(1)", -1, &statement, nil) == SQLITE_OK,
              sqlite3_step(statement) == SQLITE_ROW, let result = sqlite3_column_text(statement, 0),
              String(cString: result) == "ok" else { throw invalid }
    }

    private func inventory(_ directory: URL, check: Bool, resuming: Bool = false) throws -> (hashes: [String: Data], bytes: Int64) {
        let prefs = directory.appendingPathComponent(preferences)
        var hashes = [preferences: try digest(prefs)]
        var bytes = Int64(try prefs.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0)
        func visit(_ folder: URL, _ name: String) throws {
            try requireDirectory(folder)
            for url in try files.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) {
                let key = name + "/" + url.lastPathComponent
                let attrs = try files.attributesOfItem(atPath: url.path)
                // Opening the copy in Finder can add this metadata to any folder.
                if url.lastPathComponent == ".DS_Store", attrs[.type] as? FileAttributeType == .typeRegular { continue }
                if attrs[.type] as? FileAttributeType == .typeDirectory {
                    try visit(url, key)
                } else {
                    hashes[key] = try digest(url)
                    bytes += (attrs[.size] as? NSNumber)?.int64Value ?? 0
                    if check && ["sqlite3", "sqlite3-commands", "sqlite3-edits"].contains(url.pathExtension) {
                        try checkDatabase(url)
                    }
                }
            }
        }
        func location(_ name: String) -> URL {
            if resuming && !files.fileExists(atPath: directory.appendingPathComponent(name).path) { return root }
            return directory
        }
        for name in folders { try visit(location(name).appendingPathComponent(name), name) }
        if check { _ = try settings(in: directory, dataRoot: location("Sessions")) }
        return (hashes, bytes)
    }

    private func manifest(_ directory: URL) throws -> Manifest {
        try requireDirectory(directory)
        let file = directory.appendingPathComponent("Manifest.json")
        let sum = directory.appendingPathComponent("Checksum")
        let expected = try digest(file)
        guard try files.attributesOfItem(atPath: sum.path)[.type] as? FileAttributeType == .typeRegular,
              try Data(contentsOf: sum) == expected else { throw invalid }
        let index = try JSONDecoder().decode(Manifest.self, from: Data(contentsOf: file))
        guard index.format == 1, index.record.build > 0 else { throw invalid }
        return index
    }

    func records() throws -> [Record] {
        guard files.fileExists(atPath: backups.path) else { return [] }
        try requireDirectory(backups)
        return try files.contentsOfDirectory(at: backups, includingPropertiesForKeys: nil).compactMap { folder in
            guard let id = UUID(uuidString: folder.lastPathComponent) else { return nil }
            guard let record = try? manifest(folder).record, record.id == id else {
                return Record(id: id, date: .distantPast, build: 0, safety: false, bytes: 0)
            }
            return record
        }.sorted { $0.date > $1.date }
    }

    func prepareBackups() throws {
        if !files.fileExists(atPath: backups.path) { try createFolder(backups) }
        try requireDirectory(backups)
    }

    @discardableResult
    func create(safety: Bool = false) throws -> Record {
        guard !interrupted else { throw ClientError("Finish the interrupted restore first.") }
        guard build > 0 else { throw ClientError("Open the packaged Rexy app to make a backup.") }
        try prepareBackups()
        let id = UUID()
        let stage = backups.appendingPathComponent(".creating-" + id.uuidString)
        try createFolder(stage)
        defer { try? files.removeItem(at: stage) }
        for name in folders {
            let from = root.appendingPathComponent(name)
            let to = stage.appendingPathComponent(name)
            if files.fileExists(atPath: from.path) {
                try requireDirectory(from)
                try files.copyItem(at: from, to: to)
            } else {
                try createFolder(to)
            }
        }
        let values = defaults.dictionaryRepresentation().filter { included($0.key) }
        let data = try PropertyListSerialization.data(fromPropertyList: values, format: .binary, options: 0)
        try data.write(to: stage.appendingPathComponent(preferences))
        // Preserve damaged current data for manual recovery too. It must still
        // pass full verification before it can ever be restored.
        let contents = try inventory(stage, check: !safety)
        let record = Record(id: id, date: Date(), build: max(build, defaults.integer(forKey: "desktop.dataBuild")),
                            safety: safety, bytes: contents.bytes)
        let index = Manifest(format: 1, record: record, hashes: contents.hashes)
        let file = stage.appendingPathComponent("Manifest.json")
        try JSONEncoder().encode(index).write(to: file)
        try digest(file).write(to: stage.appendingPathComponent("Checksum"))
        try files.moveItem(at: stage, to: backups.appendingPathComponent(id.uuidString))
        return record
    }

    private func verify(_ directory: URL, id: UUID) throws {
        let index = try manifest(directory)
        guard index.record.id == id else { throw invalid }
        guard index.record.build <= build else {
            throw ClientError("This backup needs Rexy build \(index.record.build) or later.")
        }
        guard try inventory(directory, check: true).hashes == index.hashes else { throw invalid }
    }

    func verify(_ id: UUID) throws {
        try requireDirectory(backups)
        try verify(backups.appendingPathComponent(id.uuidString), id: id)
    }

    func restore(_ id: UUID, afterFolder: () throws -> Void = {}) throws {
        try requireDirectory(backups)
        let source = backups.appendingPathComponent(id.uuidString)
        try requireDirectory(source)
        let stage = root.appendingPathComponent(".restore-" + UUID().uuidString)
        try files.copyItem(at: source, to: stage)
        defer { try? files.removeItem(at: stage) }
        try verify(stage, id: id)
        if interrupted {
            // The original safety copy already exists. Never allow a normal
            // launch between a failed recovery and its replacement.
            guard renameatx_np(AT_FDCWD, stage.path, AT_FDCWD, pending.path, UInt32(RENAME_SWAP)) == 0 else {
                throw ClientError("Could not replace the interrupted restore. Check available disk space.")
            }
        } else {
            try create(safety: true)
            try files.moveItem(at: stage, to: pending)
        }
        try finishRestore(afterFolder: afterFolder)
    }

    func finishRestore(afterFolder: () throws -> Void = {}) throws {
        let index = try manifest(pending)
        guard index.record.build <= build else { throw ClientError("Finish recovery with a newer build of Rexy.") }
        // On restart, some folders may already be installed. Verify both
        // locations before moving any more data.
        guard try inventory(pending, check: false, resuming: true).hashes == index.hashes else { throw invalid }
        for name in folders {
            let next = pending.appendingPathComponent(name)
            let live = root.appendingPathComponent(name)
            let old = pending.appendingPathComponent("old-" + name)
            if files.fileExists(atPath: next.path) {
                try requireDirectory(next)
                if files.fileExists(atPath: live.path) { try files.moveItem(at: live, to: old) }
                try files.moveItem(at: next, to: live)
            }
            try requireDirectory(live)
            try afterFolder()
        }
        let values = try settings(in: pending, dataRoot: root)
        for key in defaults.dictionaryRepresentation().keys where included(key) && values[key] == nil {
            defaults.removeObject(forKey: key)
        }
        for (key, value) in values { defaults.set(value, forKey: key) }
        defaults.set(build, forKey: "desktop.dataBuild")
        guard defaults.synchronize() else { throw ClientError("Could not save the restored preferences. Retry recovery.") }
        let done = root.appendingPathComponent(".completed-" + UUID().uuidString)
        try files.moveItem(at: pending, to: done)
        try? files.removeItem(at: done)
    }
}
