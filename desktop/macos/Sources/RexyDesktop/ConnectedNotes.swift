import Foundation
import RexyClient

/// Consent applies to one registered relative path and one reviewed revision.
struct ConnectedNote: Codable, Equatable, Identifiable, Sendable {
    let name: String
    let path: String
    let revision: String
    var id: String { "note/" + name + "/" + path }
    var label: String { name + "/" + path }

    func document(_ reader: ProjectNotes) async throws -> LibraryItem {
        let text = try await NotePreview.contents(reader, name: name, path: path, revision: revision)
        return LibraryItem(origin: id, sequence: 0, part: 0, kind: .document,
                           project: name, conversation: "Project notes", name: path, text: text)
    }

    func check(_ reader: ProjectNotes) async throws {
        _ = try await reader.read(name, path: path, revision: revision, selector: nil)
    }
}

/// Stored only on this Mac, indexed by the originating conversation and request.
struct NoteCitation: Codable, Equatable, Sendable {
    let note: ConnectedNote
    let offset: Int
    var sourceRow: Int?
    var row: Int { sourceRow ?? 0 }

    func location(_ reader: ProjectNotes, excerpt: String) async throws -> String {
        let current = try await reader.outline(note.name, path: note.path)
        guard current.revision == note.revision else {
            throw ClientError("The note has changed since this message was sent.")
        }
        let page = try await reader.read(note.name, path: note.path, revision: note.revision,
                                         selector: nil, offset: offset)
        guard page.content.utf8.starts(with: excerpt.utf8) else {
            throw ClientError("The cited passage could not be verified.")
        }
        // The beginning can be a parent title. Locate the body of the quoted passage.
        let end = offset + (excerpt.utf8.count - (excerpt.last?.utf8.count ?? 0))
        let outline = try await reader.outline(note.name, path: note.path, revision: note.revision, at: end)
        let headings = outline.items.filter { $0.kind == "section" }.compactMap(\.title)
        return headings.joined(separator: " › ")
    }
}

extension DesktopModel {
    func connectedNotes(in chat: SidebarChat) -> [ConnectedNote] {
        guard !isChats(chat.url),
              let data = historyDefaults.data(forKey: knowledgeKey(chat) + ".notes"),
              let notes = try? JSONDecoder().decode([ConnectedNote].self, from: data) else { return [] }
        return notes
    }

    func setNote(_ note: ConnectedNote, enabled: Bool, in chat: SidebarChat) {
        guard activeChat == chat, hasProject, !busy else { return }
        if enabled { libraryDiscussion = nil }
        var notes = connectedNotes(in: chat).filter { $0.id != note.id }
        if enabled { notes.append(note) }
        historyDefaults.set(notes.isEmpty ? nil : try? JSONEncoder().encode(notes), forKey: knowledgeKey(chat) + ".notes")
        refreshKnowledge()
    }

    func disableKnowledge(in chat: SidebarChat) {
        guard chat == activeChat else { return }
        historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".notes")
        setCollections([], in: chat)
    }

    func saveCitations(_ citations: [NoteCitation], message: String, chat: SidebarChat) {
        guard !citations.isEmpty, let data = try? JSONEncoder().encode(citations) else { return }
        let key = knowledgeKey(chat) + ".citations"
        var messages = historyDefaults.dictionary(forKey: key) ?? [:]
        messages[message] = data
        historyDefaults.set(messages, forKey: key)
    }

    func citations(for message: String?) -> [NoteCitation] {
        guard let message, let chat = activeChat, hasProject,
              let data = historyDefaults.dictionary(forKey: knowledgeKey(chat) + ".citations")?[message] as? Data,
              let citations = try? JSONDecoder().decode([NoteCitation].self, from: data) else { return [] }
        return citations
    }

    func validateNotes(_ citations: [NoteCitation], chat: SidebarChat, reader: ProjectNotes) async throws {
        do {
            for citation in citations {
                try await citation.note.check(reader)
            }
        } catch {
            if activeChat == chat { refreshKnowledge() }
            throw ClientError("Project notes changed or became unavailable. Review the sources before sending again.")
        }
        guard activeChat == chat, citations.allSatisfy({ connectedNotes(in: chat).contains($0.note) }) else {
            throw ClientError("Note selection changed. Review the sources before sending again.")
        }
    }
}
