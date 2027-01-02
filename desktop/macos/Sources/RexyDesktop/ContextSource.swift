import Foundation
import RexyClient

/// A result identifies where to obtain a copy. Only a reviewed snapshot can enter the composer.
enum ContextSource: Identifiable, Sendable {
    case library(LibraryItem)
    case file(String)
    case note(String, ProjectNotes.Note)

    var id: String {
        switch self {
        case .library(let item): return item.id
        case .file(let path): return "file:\(path)"
        case .note(let alias, let note): return "note:\(alias):\(note.id)"
        }
    }

    var name: String {
        switch self {
        case .library(let item): return item.name
        case .file(let path): return (path as NSString).lastPathComponent
        case .note(_, let note): return note.metadata?.title ?? (note.path as NSString).lastPathComponent
        }
    }

    var subtitle: String {
        switch self {
        case .library(let item):
            let origin = item.isToolCopy ? item.sourceKind.rawValue : item.ownership.rawValue
            return "\(origin) · \(item.project)" + (item.sourceKind == .chat ? " · \(item.conversation)" : "")
        case .file(let path): return "Project · " + path
        case .note(let alias, let note):
            return alias + "/" + note.path + (note.line.map { " · L\($0)" } ?? "")
        }
    }

    var symbol: String {
        switch self {
        case .library(let item):
            if item.sourceKind == .terminal { return "terminal" }
            if item.sourceKind == .browser { return "globe" }
            return item.kind.symbol
        case .file: return "doc"
        case .note: return "note.text"
        }
    }

    static func projectFiles(_ root: URL) async throws -> ProjectFileIndex {
        let index = try await ProjectFileIndex.scan(root)
        return ProjectFileIndex(entries: index.entries.filter { !FileSnapshot.privateName($0.name) }, partial: index.partial)
    }

    static func resolve(_ path: String, in root: URL?) throws -> URL {
        guard let root, !FileSnapshot.privateName((path as NSString).lastPathComponent),
              let url = ProjectFileTarget(root: root, path: path, line: nil).resolve(in: root) else {
            throw ClientError("This file is unavailable. Reopen the picker to refresh the project.")
        }
        return url
    }

    func projectCopy(root: URL, images: Bool, pathOnly: Bool) async throws -> ContextCopy {
        guard case .file(let path) = self else { throw ClientError("Choose a project file.") }
        let url = try Self.resolve(path, in: root)
        if pathOnly {
            let pin = Annotation(tabID: UUID(), file: url, path: path)
            return ContextCopy(source: self, file: FileSnapshot(path, kind: "Project reference", fixed: pin))
        }
        let file = try FileSnapshot.read(url, imagesAllowed: images, projectPath: path)
        return ContextCopy(source: self, file: file)
    }

    func noteCopy(_ reader: ProjectNotes) async throws -> ContextCopy {
        guard case .note(let alias, let note) = self else { throw ClientError("Choose a project note.") }
        let outline = try await reader.outline(alias, path: note.path, revision: note.revision, at: note.matchOffset)
        let section = outline.items.last { $0.kind == "section" } ?? outline.items.last
        let preview = try await NotePreview.load(reader, name: alias, path: note.path, revision: outline.revision,
                                                entry: note.matchOffset == nil ? nil : section)
        guard let file = preview.file else { throw ClientError("This note has no text to attach.") }
        return ContextCopy(source: self, file: file, note: preview)
    }
}

struct ContextCopy: Identifiable {
    let source: ContextSource
    var file: FileSnapshot
    var note: NotePreview?
    var id: String { source.id }

    func validate(root: URL?, reader: ProjectNotes?) async throws {
        switch source {
        case .file(let path):
            _ = try ContextSource.resolve(path, in: root)
        case .note:
            guard let note, let reader else { throw ClientError("Reconnect to the project and choose this note again.") }
            _ = try await note.checkedCopy(reader)
        case .library: break
        }
    }
}

struct ContextUnavailable: LocalizedError {
    let source: ContextSource

    var errorDescription: String? {
        "Check \(source.name) again. The source changed or is unavailable."
    }
}

extension DesktopModel {
    func addContext(_ copies: [ContextCopy], to chat: SidebarChat, workspace original: Workspace?) async throws {
        let span = DesktopTelemetry.begin(.contextAdd)
        defer { span?.finish(failed: true) }
        guard activeChat == chat, original === workspace else { throw ClientError("Return to the original conversation.") }
        let project = hasProject ? root : nil
        let reader = project == nil ? nil : original?.projectNotes(in: chat.id)
        for copy in copies {
            do { try await copy.validate(root: project, reader: reader) }
            catch {
                try Task.checkCancellation()
                throw ContextUnavailable(source: copy.source)
            }
        }
        try Task.checkCancellation()
        guard original === workspace, project == (hasProject ? root : nil), !editingWebNote else {
            throw ClientError("Reopen the picker and check the destination.")
        }
        try commitImport(copies.map(\.file), for: chat, parent: span)
        span?.finish(rows: copies.count)
    }
}
