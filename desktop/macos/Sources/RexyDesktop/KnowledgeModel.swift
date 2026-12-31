import Foundation
import RexyClient

struct ChatKnowledge {
    var chat: SidebarChat?
    var access = LibraryAccess.excerpts
    var index: KnowledgeIndex?
    var excluded = Set<String>()
    var loading = false
    var failure: String?
    var meanings = false
    var notes = [ConnectedNote]()
    var unavailable = Set<String>()
}

extension DesktopModel {
    func knowledgeKey(_ chat: SidebarChat) -> String { "desktop.knowledge." + chat.reference }

    func enabledCollections(in chat: SidebarChat) -> Set<UUID> {
        Set((historyDefaults.stringArray(forKey: knowledgeKey(chat)) ?? []).compactMap(UUID.init))
    }

    func usesMeanings(in chat: SidebarChat) -> Bool {
        // Keep the original keyword scope for collections enabled before this preference existed.
        historyDefaults.object(forKey: knowledgeKey(chat) + ".semantic") as? Bool ?? enabledCollections(in: chat).isEmpty
    }

    func setMeanings(_ enabled: Bool, in chat: SidebarChat) {
        guard activeChat == chat else { return }
        historyDefaults.set(enabled, forKey: knowledgeKey(chat) + ".semantic")
        refreshKnowledge()
    }

    func selectedSources(in chat: SidebarChat) -> Set<String>? {
        historyDefaults.stringArray(forKey: knowledgeKey(chat) + ".selection").map(Set.init)
    }

    // Create a separate session before activating retrieval. Never repurpose the current draft.
    func askKnowledgeBase(_ group: KnowledgeCollection, sources: Set<String>?, page: String? = nil) {
        guard let chat = activeChat, showingLibrary, !busy, !disconnected, !localDraft,
              !libraryEditing, sources?.isEmpty != true else { return }
        if let current = libraryDiscussion, current.chat == chat, current.group == group.id,
           current.sources == sources, enabledCollections(in: chat) == [group.id],
           selectedSources(in: chat) == sources {
            showDiscussion()
            return
        }
        let target = SidebarChat(url: chat.url, id: UUID().uuidString, connection: chat.connection)
        let discussion = LibraryDiscussion(original: libraryDiscussion?.original ?? chat, chat: target,
                                           group: group.id, sources: sources, page: page)
        select(target.id, library: .ask(discussion))
    }

    // A quote is an ordinary removable attachment. It grants no access to the page or its base.
    func askAboutSnapshot(_ file: FileSnapshot) {
        guard let chat = activeChat, showingLibrary, !busy, !disconnected, !localDraft,
              !libraryEditing, !file.emptyText else { return }
        let attachment = file.annotation
        guard canSendImages || attachment.image == nil else {
            error = "Choose an image-capable model first."
            return
        }
        do {
            _ = try Prompt(Annotation.message("", with: [attachment]), images: [attachment].compactMap(\.image))
        } catch {
            self.error = error.localizedDescription
            return
        }
        let target = SidebarChat(url: chat.url, id: UUID().uuidString, connection: chat.connection)
        let discussion = LibraryDiscussion(original: libraryDiscussion?.original ?? chat, chat: target,
                                           group: nil, sources: nil, page: nil)
        select(target.id, library: .ask(discussion, attachment))
    }

    func showDiscussion() {
        libraryDiscussion?.hidden = false
        composerRequest = UUID()
    }

    func closeDiscussion() {
        guard let current = libraryDiscussion, current.chat == activeChat, !busy, !disconnected else { return }
        select(current.original.id, library: .close)
    }

    func setCollections(_ ids: Set<UUID>, in chat: SidebarChat) {
        guard activeChat == chat else { return }
        libraryGrants[chat] = nil
        if ids != enabledCollections(in: chat) { libraryDiscussion = nil }
        if ids.isEmpty || ids != enabledCollections(in: chat) {
            historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".selection")
        }
        historyDefaults.set(usesMeanings(in: chat), forKey: knowledgeKey(chat) + ".semantic")
        historyDefaults.set(ids.isEmpty ? nil : ids.map(\.uuidString), forKey: knowledgeKey(chat))
        refreshKnowledge()
    }

    func forgetKnowledge(_ chat: SidebarChat) {
        libraryGrants[chat] = nil
        historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".selection")
        historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".notes")
        historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".citations")
        historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".pages")
        historyDefaults.removeObject(forKey: knowledgeKey(chat))
        historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".semantic")
        historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".excluded")
    }

    func excludeSources(_ keys: Set<String>) {
        guard let chat = activeChat, keys.isEmpty || knowledge.chat == chat else { return }
        knowledge.excluded = keys
        historyDefaults.set(keys.isEmpty ? nil : Array(keys), forKey: knowledgeKey(chat) + ".excluded")
    }

    func refreshKnowledge() {
        knowledgeLoad?.cancel()
        knowledgeSearch?.cancel()
        knowledgeRank = nil
        knowledge = ChatKnowledge()
        guard let chat = activeChat else { return }
        let ids = enabledCollections(in: chat)
        let selection = selectedSources(in: chat)
        let notes = connectedNotes(in: chat)
        guard !ids.isEmpty || !notes.isEmpty else { return }
        let excluded = Set(historyDefaults.stringArray(forKey: knowledgeKey(chat) + ".excluded") ?? [])
        let meanings = usesMeanings(in: chat)
        knowledge = ChatKnowledge(chat: chat, excluded: excluded, loading: true, meanings: meanings, notes: notes)
        knowledgeLoad = Task {
            do {
                let store = try libraryStore()
                let reader = workspace?.projectNotes(in: chat.id)
                let worker = Task.detached(priority: .userInitiated) {
                    var documents = [(ConnectedNote, LibraryItem)]()
                    var unavailable = Set<String>()
                    var remaining = 4 * 1024 * 1024
                    for note in notes {
                        try Task.checkCancellation()
                        guard remaining > 0, let reader, let item = try? await note.document(reader),
                              item.text.utf8.count <= remaining else {
                            unavailable.insert(note.id)
                            continue
                        }
                        documents.append((note, item))
                        remaining -= item.text.utf8.count
                    }
                    try Task.checkCancellation()
                    let index = try KnowledgeIndex(store: store, enabled: ids, vectors: meanings ? .english() : nil,
                                                   notes: documents, selection: selection)
                    return (index, unavailable)
                }
                let (index, unavailable) = try await withTaskCancellationHandler { try await worker.value } onCancel: { worker.cancel() }
                guard !Task.isCancelled, chat == activeChat else { return }
                let available = Set(index.groups.map(\.id))
                if available != ids {
                    historyDefaults.set(available.map(\.uuidString), forKey: knowledgeKey(chat))
                }
                knowledge = available.isEmpty && notes.isEmpty ? ChatKnowledge() :
                    ChatKnowledge(chat: chat, index: index, excluded: excluded, meanings: meanings,
                                  notes: notes, unavailable: unavailable)
                rankDraft()
            } catch {
                guard !Task.isCancelled, chat == activeChat else { return }
                knowledge = ChatKnowledge(chat: chat, failure: "Couldn’t load collections", notes: notes)
            }
        }
    }

    // Only the composer observes ranking changes. Never reuse results for a previous draft or chat.
    func rankDraft() {
        knowledgeSearch?.cancel()
        knowledgeRank = nil
        guard let index = knowledge.index, knowledge.chat == activeChat else { return }
        let query = draft
        guard !query.isEmpty, query.utf8.count <= 4096 else {
            knowledgeRank = []
            return
        }
        knowledgeSearch = Task { [weak self] in
            guard !Task.isCancelled else { return }
            let worker = Task.detached(priority: .userInitiated) {
                index.rank(query, vectors: index.semantic == nil ? nil : .english())
            }
            let rows = await withTaskCancellationHandler { await worker.value } onCancel: { worker.cancel() }
            guard !Task.isCancelled else { return }
            self?.knowledgeRank = rows
        }
    }

    // A generic question may share no words with the page. Offer one passage, never
    // send it automatically. Any draft edit or index refresh resets this choice.
    var openingExcerpt: KnowledgeIndex.Ranked? {
        guard let discussion = libraryDiscussion, discussion.chat == activeChat,
              knowledge.access == .excerpts, let index = knowledge.index,
              let ids = discussion.sources, ids.count == 1, ids == index.selection,
              ids.isDisjoint(with: knowledge.excluded), knowledgeRank?.isEmpty == true,
              !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let first = index.passages.firstIndex(where: { ids.contains($0.id) }) else { return nil }
        let candidate = KnowledgeIndex.Ranked(position: first, exact: 0, identifier: false, evidence: nil)
        let budget = 4096 - baseMessage(with: annotations).utf8.count
        return index.pick([candidate], budget: budget).isEmpty ? nil : candidate
    }

    func includeOpeningExcerpt() {
        guard let openingExcerpt else { return }
        knowledgeRank = [openingExcerpt]
    }

    var matchingDraft: Bool { knowledge.index != nil && knowledgeRank == nil }

    var knowledgeBlocked: Bool {
        knowledge.chat == activeChat && (knowledge.loading || matchingDraft || knowledge.failure != nil)
    }

    func matches(for text: String, request: String, attachments: [Annotation]) -> [KnowledgeIndex.Match] {
        guard knowledge.chat == activeChat, let index = knowledge.index else { return [] }
        let budget = 4096 - request.utf8.count
        let hits = text == draft ? index.pick(knowledgeRank ?? [], budget: budget) : index.matches(text, budget: budget)
        // A manually selected passage takes precedence over automatic matching in the same note.
        return hits.filter { hit in
            guard let label = hit.citation?.note.label else { return knowledge.access == .excerpts }
            return !attachments.contains { $0.context.hasPrefix("Attached file: " + label + " · ") }
        }
    }

    var draftMatches: [KnowledgeIndex.Match] {
        matches(for: draft, request: baseMessage(with: annotations), attachments: annotations)
    }

    var includedMatches: [KnowledgeIndex.Match] {
        draftMatches.filter { !knowledge.excluded.contains($0.id) }
    }

    var includedCitations: [NoteCitation] {
        includedMatches.enumerated().compactMap { row, match in
            guard var citation = match.citation else { return nil }
            citation.sourceRow = row
            return citation
        }
    }

    /// Reject changes between preview and send. Never silently substitute another passage.
    func checkKnowledge() throws {
        guard !knowledgeBlocked else { throw ClientError("Wait for collections to load or turn them off.") }
        guard let chat = activeChat, chat == knowledge.chat, let index = knowledge.index else { return }
        let matches = includedMatches.filter { $0.citation == nil }
        guard !matches.isEmpty else { return }
        let store = try libraryStore()
        let enabled = enabledCollections(in: chat)
        let current = try store.collections().filter { enabled.contains($0.id) }
        guard current == index.groups, selectedSources(in: chat) == index.selection, matches.allSatisfy({ match in
            guard let item = store.entry(match.id) else { return false }
            return item.saved == match.item.saved && item.page?.revision == match.item.page?.revision
                && item.text == match.item.text && item.name == match.item.name
        }) else {
            refreshKnowledge()
            throw ClientError("Library sources changed. Check the updated excerpts before sending.")
        }
    }
}
