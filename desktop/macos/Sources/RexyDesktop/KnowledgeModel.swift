import Foundation
import RexyClient

struct ChatKnowledge {
    var chat: SidebarChat?
    var index: KnowledgeIndex?
    var excluded = Set<String>()
    var loading = false
    var failure: String?
    var meanings = false
}

extension DesktopModel {
    private func knowledgeKey(_ chat: SidebarChat) -> String { "desktop.knowledge." + chat.reference }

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

    func setCollections(_ ids: Set<UUID>, in chat: SidebarChat) {
        guard activeChat == chat else { return }
        historyDefaults.set(usesMeanings(in: chat), forKey: knowledgeKey(chat) + ".semantic")
        historyDefaults.set(ids.isEmpty ? nil : ids.map(\.uuidString), forKey: knowledgeKey(chat))
        refreshKnowledge()
    }

    func forgetKnowledge(_ chat: SidebarChat) {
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
        guard !ids.isEmpty else { return }
        let excluded = Set(historyDefaults.stringArray(forKey: knowledgeKey(chat) + ".excluded") ?? [])
        let meanings = usesMeanings(in: chat)
        knowledge = ChatKnowledge(chat: chat, excluded: excluded, loading: true, meanings: meanings)
        knowledgeLoad = Task {
            do {
                let store = try libraryStore()
                let worker = Task.detached(priority: .userInitiated) {
                    try Task.checkCancellation()
                    return try KnowledgeIndex(store: store, enabled: ids, vectors: meanings ? .english() : nil)
                }
                let index = try await withTaskCancellationHandler { try await worker.value } onCancel: { worker.cancel() }
                guard !Task.isCancelled, chat == activeChat else { return }
                let available = Set(index.groups.map(\.id))
                if available != ids {
                    historyDefaults.set(available.map(\.uuidString), forKey: knowledgeKey(chat))
                }
                knowledge = available.isEmpty ? ChatKnowledge() :
                    ChatKnowledge(chat: chat, index: index, excluded: excluded, meanings: meanings)
                rankDraft()
            } catch {
                guard !Task.isCancelled, chat == activeChat else { return }
                knowledge = ChatKnowledge(chat: chat, failure: "Couldn’t load collections")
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

    var matchingDraft: Bool { knowledge.index != nil && knowledgeRank == nil }

    var knowledgeBlocked: Bool {
        knowledge.chat == activeChat && (knowledge.loading || matchingDraft || knowledge.failure != nil)
    }

    func matches(for text: String, request: String) -> [KnowledgeIndex.Match] {
        guard knowledge.chat == activeChat, let index = knowledge.index else { return [] }
        let budget = 4096 - request.utf8.count
        guard text == draft else { return index.matches(text, budget: budget) }
        return index.pick(knowledgeRank ?? [], budget: budget)
    }

    var draftMatches: [KnowledgeIndex.Match] {
        matches(for: draft, request: baseMessage(with: annotations))
    }

    /// Reject changes between preview and send. Never silently substitute another passage.
    func checkKnowledge() throws {
        guard !knowledgeBlocked else { throw ClientError("Wait for collections to load or turn them off.") }
        guard let chat = activeChat, chat == knowledge.chat, let index = knowledge.index else { return }
        let matches = draftMatches.filter { !knowledge.excluded.contains($0.id) }
        guard !matches.isEmpty else { return }
        let store = try libraryStore()
        let enabled = enabledCollections(in: chat)
        let current = try store.collections().filter { enabled.contains($0.id) }
        guard current == index.groups, matches.allSatisfy({ match in
            guard let item = store.entry(match.id) else { return false }
            return item.saved == match.item.saved && item.text == match.item.text && item.name == match.item.name
        }) else {
            refreshKnowledge()
            throw ClientError("Library sources changed. Check the updated excerpts before sending.")
        }
    }
}
