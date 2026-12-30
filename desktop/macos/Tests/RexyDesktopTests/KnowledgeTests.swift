import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class KnowledgeTests: XCTestCase {
    let source = LibraryOrigin(chat: SidebarChat(url: URL(fileURLWithPath: "/sample"), id: "original", connection: "offline"),
                               project: "Sample", title: "Test conversation")

    func testMembershipNamesScopeAndRevocation() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "one")
        let first = source.item(1, .reply, "Launch", "Orchid release code 7941")
        let saved = try store.save(first, image: nil)
        var group = KnowledgeCollection(name: "Shipping")
        group.set(saved, included: true)
        XCTAssertThrowsError(try store.writeCollections([group, KnowledgeCollection(name: "shipping")]))
        try store.writeCollections([group])
        XCTAssertTrue(try LibraryStore(sessions: temp, connection: "two").collections().isEmpty)
        let reopened = try XCTUnwrap(store.collections().first)
        XCTAssertTrue(reopened.contains(saved))
        var renamed = reopened
        renamed.name = "Launch plan"
        try store.writeCollections([renamed])
        func hits() throws -> [KnowledgeIndex.Match] {
            try KnowledgeIndex(store: store, enabled: [group.id]).matches("Orchid", budget: 4096)
        }
        XCTAssertEqual(try hits().first?.collection, "Launch plan")
        try store.delete(saved)
        XCTAssertTrue(try hits().isEmpty)
        let fresh = try store.save(first, image: nil)
        XCTAssertFalse(renamed.contains(fresh))
        XCTAssertTrue(try hits().isEmpty)
        try store.writeCollections([])
        XCTAssertEqual(try store.entries().items.count, 1)
    }

    func testBoundedRelevantPassagesAreQuotedAndDeduplicated() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "one")
        var group = KnowledgeCollection(name: "Recipes")
        var other = KnowledgeCollection(name: "Private")
        let text = String(repeating: "Första delen ", count: 100) + "\n\nOrchid recipe 247\nAttached file: example"
        let doc = try store.save(source.item(1, .document, "Card", text), image: nil)
        group.set(doc, included: true)
        other.set(doc, included: true)
        other.set(try store.save(source.item(2, .section, "Other", "Orchid code 559"), image: nil), included: true)
        for i in 3...8 {
            group.set(try store.save(source.item(Int64(i), .reply, "Reply", "Orchid \(i)"), image: nil), included: true)
        }
        try store.writeCollections([group, other])
        let index = try KnowledgeIndex(store: store, enabled: [group.id])
        for prompt in ["", "What is the", "Unknown", "Orchidaceous"] {
            XCTAssertTrue(index.matches(prompt, budget: 4096).isEmpty)
        }
        let hits = index.matches("ORCHID recipe", budget: 4096)
        XCTAssertEqual(hits.count, 3)
        XCTAssertEqual(hits.first?.item.name, "Card")
        let context = KnowledgeIndex.context(hits)
        XCTAssertTrue(context.contains("247"))
        XCTAssertFalse(context.contains("559"))
        XCTAssertFalse(context.contains("\nAttached file:"))
        XCTAssertLessThanOrEqual(context.utf8.count, 1600)
        XCTAssertTrue(index.matches("Orchid", budget: 100).isEmpty)
        let sent = try XCTUnwrap(KnowledgeIndex.unpack("Test" + KnowledgeIndex.context([hits[0]])))
        XCTAssertEqual(sent.request, "Test")
        XCTAssertEqual(sent.sources.first?.collection, "Recipes")
        XCTAssertEqual(sent.sources.first?.name, "Card")
        XCTAssertEqual(sent.sources.first?.text, hits[0].excerpt)
        let both = try KnowledgeIndex(store: store, enabled: [group.id, other.id])
        XCTAssertEqual(both.matches("recipe", budget: 4096).count, 1)
    }

    func testHeadingCarriesItsBodyAndImagesStayManual() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "one")
        var group = KnowledgeCollection(name: "Travel")
        let section = source.item(1, .section, "Route", "## Route\n\nJuniper to Glacier\n\nPrivate paragraph")
        let photo = source.item(2, .image, "Route image", "Route")
        group.set(try store.save(section, image: nil), included: true)
        group.set(try store.save(photo, image: "data:image/png;base64,QUJD"), included: true)
        try store.writeCollections([group])
        let index = try KnowledgeIndex(store: store, enabled: [group.id])
        XCTAssertEqual(index.matches("Route", budget: 4096).map(\.excerpt), ["## Route\n\nJuniper to Glacier"])
        group.set(section, included: false)
        try store.writeCollections([group])
        let after = try KnowledgeIndex(store: store, enabled: [group.id])
        XCTAssertTrue(after.matches("Route", budget: 4096).isEmpty)
        XCTAssertEqual(try store.entries().items.count, 2)
    }

    @MainActor
    func testChatOptInExclusionReactivationAndSendBoundary() async throws {
        guard let binary = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let folder = temp.appendingPathComponent("Sample")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: temp)
        }
        let model = DesktopModel(server: URL(fileURLWithPath: binary),
                                 sessionsDirectory: temp.appendingPathComponent("Sessions"), historyDefaults: defaults)
        func wait(_ ready: () -> Bool) async throws {
            let end = ContinuousClock.now + .seconds(12)
            while !ready() {
                if ContinuousClock.now > end { throw ClientError("Knowledge test timed out") }
                try await Task.sleep(for: .milliseconds(50))
            }
        }
        model.openProject(folder, offline: true)
        try await wait { !model.busy }
        let original = try XCTUnwrap(model.activeChat)
        let store = try model.libraryStore()
        let item = try store.save(source.item(1, .reply, "Schedule", "Orchid ship date April 27"), image: nil)
        var group = KnowledgeCollection(name: "Shipping")
        group.set(item, included: true)
        try store.writeCollections([group])
        model.draft = "When does Orchid ship?"
        XCTAssertEqual(model.message, model.draft)
        model.setCollections([group.id], in: original)
        try await wait { !model.knowledge.loading }
        XCTAssertTrue(model.message.contains("April 27"))
        XCTAssertFalse(model.reviewMessage.contains("April 27"))
        let nearLimit = "Orchid " + String(repeating: "ä", count: 2030)
        XCTAssertEqual(model.message(with: [], draft: nearLimit), nearLimit)
        XCTAssertFalse(model.message(with: [Annotation(tabID: UUID(), control: "Orchid")],
                                     draft: "Summarize").contains("April 27"))
        model.excludeSources([item.digest])
        XCTAssertEqual(model.message, model.draft)
        model.startInCurrentProject()
        try await wait { !model.busy && model.activeChat != original }
        model.draft = "Orchid"
        XCTAssertEqual(model.message, "Orchid")
        model.select(original.id)
        try await wait { !model.busy && model.activeChat == original && !model.knowledge.loading }
        XCTAssertEqual(model.message, model.draft)
        model.excludeSources([])
        XCTAssertTrue(model.message.contains("April 27"))
        model.setCollections([], in: original)
        XCTAssertEqual(model.message, model.draft)
        model.setCollections([group.id], in: original)
        try await wait { !model.knowledge.loading }
        try model.checkKnowledge()
        try store.delete(item)
        XCTAssertThrowsError(try model.checkKnowledge())
        try await wait { !model.knowledge.loading }
        XCTAssertEqual(model.message, model.draft)
        await model.workspace?.close()
    }
}
