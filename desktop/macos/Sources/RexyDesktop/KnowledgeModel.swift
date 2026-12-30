import Foundation
import RexyClient

struct ChatKnowledge {
    var chat: SidebarChat?
    var index: KnowledgeIndex?
    var excluded = Set<String>()
    var loading = false
    var failure: String?
}

extension DesktopModel {
    private func knowledgeKey(_ chat: SidebarChat) -> String { "desktop.knowledge." + chat.reference }

    func enabledCollections(in chat: SidebarChat) -> Set<UUID> {
        Set((historyDefaults.stringArray(forKey: knowledgeKey(chat)) ?? []).compactMap(UUID.init))
    }

    func setCollections(_ ids: Set<UUID>, in chat: SidebarChat) {
        guard activeChat == chat else { return }
        historyDefaults.set(ids.isEmpty ? nil : ids.map(\.uuidString), forKey: knowledgeKey(chat))
        refreshKnowledge()
    }

    func forgetKnowledge(_ chat: SidebarChat) {
        historyDefaults.removeObject(forKey: knowledgeKey(chat))
        historyDefaults.removeObject(forKey: knowledgeKey(chat) + ".excluded")
    }

    func excludeSources(_ keys: Set<String>) {
        guard let chat = activeChat, keys.isEmpty || knowledge.chat == chat else { return }
        knowledge.excluded = keys
        historyDefaults.set(keys.isEmpty ? nil : Array(keys), forKey: knowledgeKey(chat) + ".excluded")
    }

    func refreshKnowledge() {
        knowledgeLoad?.cancel()
        knowledge = ChatKnowledge()
        guard let chat = activeChat else { return }
        let ids = enabledCollections(in: chat)
        guard !ids.isEmpty else { return }
        let excluded = Set(historyDefaults.stringArray(forKey: knowledgeKey(chat) + ".excluded") ?? [])
        knowledge = ChatKnowledge(chat: chat, excluded: excluded, loading: true)
        knowledgeLoad = Task {
            do {
                let store = try libraryStore()
                let worker = Task.detached(priority: .userInitiated) { try KnowledgeIndex(store: store, enabled: ids) }
                let index = try await withTaskCancellationHandler { try await worker.value } onCancel: { worker.cancel() }
                guard !Task.isCancelled, chat == activeChat else { return }
                let available = Set(index.groups.map(\.id))
                if available != ids {
                    historyDefaults.set(available.map(\.uuidString), forKey: knowledgeKey(chat))
                }
                knowledge = available.isEmpty ? ChatKnowledge() : ChatKnowledge(chat: chat, index: index, excluded: excluded)
            } catch {
                guard !Task.isCancelled, chat == activeChat else { return }
                knowledge = ChatKnowledge(chat: chat, failure: "Couldn’t load collections")
            }
        }
    }

    var knowledgeBlocked: Bool {
        knowledge.chat == activeChat && (knowledge.loading || knowledge.failure != nil)
    }

    func matches(for text: String, request: String) -> [KnowledgeIndex.Match] {
        guard knowledge.chat == activeChat, let index = knowledge.index else { return [] }
        return index.matches(text, budget: 4096 - request.utf8.count)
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
