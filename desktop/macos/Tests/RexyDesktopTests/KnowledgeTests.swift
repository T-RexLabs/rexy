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

    func testMeaningAndIdentifierRankingWithInvalidVectors() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "one")
        var group = KnowledgeCollection(name: "Transport")
        for (i, text) in ["Bicycles in basement", "Blue circle", "Permit 4826", "Bike parking"].enumerated() {
            group.set(try store.save(source.item(Int64(i + 1), .reply, "Note", text), image: nil), included: true)
        }
        try store.writeCollections([group])
        let vectors = WordVectors(dimension: 2) { word in
            switch word {
            case "bike": [1, 0]
            case "bicycles": [8, 1]
            case "circle": [0, 5]
            case "invalid": [1]
            case "zero": [0, 0]
            case "broken": [.nan, 1]
            default: nil
            }
        }
        let index = try KnowledgeIndex(store: store, enabled: [group.id], vectors: vectors)
        let rows = index.rank("Bike parking 4826", vectors: vectors)
        let hits = index.pick(rows, budget: 4096)
        XCTAssertEqual(hits.map(\.excerpt), ["Permit 4826", "Bike parking", "Bicycles in basement"])
        XCTAssertNil(hits.first?.related)
        XCTAssertEqual(hits.last?.related?.source, "bicycles")
        XCTAssertTrue(index.pick(rows, budget: 100).isEmpty)
        XCTAssertEqual(index.pick(index.rank("bike"), budget: 4096).map(\.excerpt), ["Bike parking"])
        for word in ["unknown", "invalid", "zero", "broken", ""] {
            XCTAssertTrue(index.rank(word, vectors: vectors).isEmpty)
        }
        let invalid = WordVectors(dimension: 2) { _ in [.infinity, 1] }
        let fallback = try KnowledgeIndex(store: store, enabled: [group.id], vectors: invalid)
        XCTAssertNil(fallback.semantic)
        XCTAssertEqual(fallback.matches("circle", budget: 4096).map(\.excerpt), ["Blue circle"])
    }

    func testWeakMatchesNeedDistinctQueryWordsAndPassageAgreement() throws {
        let vectors = WordVectors(dimension: 3) { word in
            switch word {
            case "puppy": [1, 0, 0]
            case "outdoor": [0, 1, 0]
            case "dogs": [0.65, 0, 0.76]
            case "pets": [0.59, 0, 0.81]
            case "terrace": [0, 0.56, -0.83]
            default: nil
            }
        }
        let index = try XCTUnwrap(SemanticIndex(terms: [["dogs", "pets"], ["dogs", "terrace"]], vectors: vectors))
        XCTAssertTrue(index.related(to: ["puppy"], vectors: vectors).isEmpty)
        let hits = index.related(to: ["puppy", "outdoor"], vectors: vectors)
        XCTAssertEqual(Array(hits.keys), [1])
    }

    func testNativeEnglishParaphraseAgainstShortDistractor() throws {
        guard let vectors = WordVectors.english() else { throw XCTSkip("No local English word vectors") }
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "one")
        var group = KnowledgeCollection(name: "Notes")
        let detail = "Bicycles may be stored in the basement. Use access number FERN-4826."
        group.set(try store.save(source.item(1, .reply, "Policy", detail), image: nil), included: true)
        group.set(try store.save(source.item(2, .section, "Shape", "Blue circle"), image: nil), included: true)
        try store.writeCollections([group])
        let prompt = "Where can I park my bike?"
        let keywords = try KnowledgeIndex(store: store, enabled: [group.id])
        XCTAssertTrue(keywords.matches(prompt, budget: 4096).isEmpty)
        let hybrid = try KnowledgeIndex(store: store, enabled: [group.id], vectors: vectors)
        let hits = hybrid.matches(prompt, budget: 4096)
        XCTAssertEqual(hits.map(\.excerpt), [detail])
        XCTAssertEqual(hits.first?.related?.query, "bike")
        XCTAssertTrue(hybrid.matches("What is the capital of Sweden?", budget: 4096).isEmpty)
        XCTAssertFalse(KnowledgeIndex.context(hits).contains("bike"))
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
        defaults.set([group.id.uuidString], forKey: "desktop.knowledge." + original.reference)
        XCTAssertFalse(model.usesMeanings(in: original))
        defaults.removeObject(forKey: "desktop.knowledge." + original.reference)
        XCTAssertTrue(model.usesMeanings(in: original))
        model.draft = "When does Orchid ship?"
        XCTAssertEqual(model.message, model.draft)
        model.setCollections([group.id], in: original)
        try await wait { !model.knowledgeBlocked }
        XCTAssertTrue(model.message.contains("April 27"))
        XCTAssertFalse(model.reviewMessage.contains("April 27"))
        XCTAssertTrue(model.knowledge.meanings)
        model.draft = "Schedule"
        model.draft = "Orchid"
        model.draft = "What is the capital of Sweden?"
        XCTAssertTrue(model.knowledgeBlocked)
        XCTAssertTrue(model.draftMatches.isEmpty)
        XCTAssertThrowsError(try model.checkKnowledge())
        try await wait { !model.knowledgeBlocked }
        XCTAssertEqual(model.message, model.draft)
        model.draft = "When does Orchid ship?"
        model.setMeanings(false, in: original)
        model.setMeanings(true, in: original)
        model.setMeanings(false, in: original)
        try await wait { !model.knowledgeBlocked }
        XCTAssertNil(model.knowledge.index?.semantic)
        XCTAssertTrue(model.message.contains("April 27"))
        let nearLimit = "Orchid " + String(repeating: "ä", count: 2030)
        XCTAssertEqual(model.message(with: [], draft: nearLimit), nearLimit)
        XCTAssertFalse(model.message(with: [Annotation(tabID: UUID(), control: "Orchid")],
                                     draft: "Summarize").contains("April 27"))
        model.excludeSources([item.digest])
        XCTAssertEqual(model.message, model.draft)
        model.startInCurrentProject()
        try await wait { !model.busy && model.activeChat != original }
        XCTAssertTrue(model.usesMeanings(in: try XCTUnwrap(model.activeChat)))
        model.draft = "Orchid"
        XCTAssertEqual(model.message, "Orchid")
        model.select(original.id)
        try await wait { !model.busy && model.activeChat == original && !model.knowledgeBlocked }
        XCTAssertEqual(model.message, model.draft)
        XCTAssertFalse(model.usesMeanings(in: original))
        model.setMeanings(true, in: original)
        try await wait { !model.knowledgeBlocked }
        XCTAssertEqual(model.message, model.draft)
        model.excludeSources([])
        XCTAssertTrue(model.message.contains("April 27"))
        model.setCollections([], in: original)
        XCTAssertNil(model.knowledge.index)
        XCTAssertNil(model.knowledgeRank)
        XCTAssertEqual(model.message, model.draft)
        model.setCollections([group.id], in: original)
        try await wait { !model.knowledgeBlocked }
        try model.checkKnowledge()
        let other = try store.save(.note("Schedule", text: "Orchid ships in October"), image: nil)
        group.set(other, included: true)
        try store.writeCollections([group])
        let draft = model.draft
        model.runCommand(.library)
        XCTAssertTrue(model.showingLibrary)
        let location = model.libraryLocation
        location.follow(item)
        location.filters.query = "Orchid"
        location.selection = [item.digest]
        model.askKnowledgeBase(group, sources: [item.digest], page: item.name)
        try await wait { !model.busy && model.activeChat != original && !model.knowledgeBlocked }
        XCTAssertTrue(model.showingLibrary)
        XCTAssertEqual(model.libraryDiscussion?.original, original)
        XCTAssertTrue(model.draftMatches.isEmpty)
        model.draft = "Summarize this"
        try await wait { !model.knowledgeBlocked }
        XCTAssertTrue(model.includedMatches.isEmpty)
        model.includeOpeningExcerpt()
        XCTAssertEqual(model.includedMatches.map(\.id), [item.digest])
        model.excludeSources([item.digest])
        XCTAssertTrue(model.includedMatches.isEmpty)
        model.excludeSources([])
        model.draft = "Summarize this?"
        try await wait { !model.knowledgeBlocked }
        XCTAssertTrue(model.includedMatches.isEmpty)
        location.follow(other)
        model.libraryDiscussion?.hidden = true
        model.askKnowledgeBase(group, sources: [item.digest])
        XCTAssertFalse(model.busy)
        XCTAssertEqual(model.libraryDiscussion?.hidden, false)
        XCTAssertEqual(model.draft, "Summarize this?")
        let scoped = try XCTUnwrap(model.activeChat)
        XCTAssertEqual(model.selectedSources(in: scoped), [item.digest])
        model.draft = "When does Orchid ship?"
        try await wait { !model.knowledgeBlocked }
        XCTAssertTrue(model.message.contains("April 27"))
        XCTAssertFalse(model.message.contains("October"))
        try model.checkKnowledge()
        model.askKnowledgeBase(group, sources: nil)
        try await wait { !model.busy && model.activeChat != scoped && !model.knowledgeBlocked }
        XCTAssertEqual(model.libraryDiscussion?.original, original)
        XCTAssertEqual(model.draft, "")
        XCTAssertNil(model.selectedSources(in: try XCTUnwrap(model.activeChat)))
        model.draft = "Summarize this"
        try await wait { !model.knowledgeBlocked }
        XCTAssertTrue(model.includedMatches.isEmpty)
        XCTAssertNil(model.openingExcerpt)
        let full = try XCTUnwrap(model.activeChat)
        model.revealWorkspace()
        XCTAssertFalse(model.showingLibrary)
        XCTAssertNil(model.libraryDiscussion)
        model.runCommand(.library)
        XCTAssertEqual(model.libraryDiscussion?.chat, full)
        let file = try FileSnapshot("Itinerary", kind: "Text", parts: [DocumentPart("Selection", "Orchid returns at noon")])
        model.askAboutSnapshot(file)
        try await wait { !model.busy && model.activeChat != full }
        XCTAssertEqual(model.libraryDiscussion?.original, original)
        XCTAssertNil(model.knowledge.index)
        XCTAssertTrue(model.enabledCollections(in: try XCTUnwrap(model.activeChat)).isEmpty)
        XCTAssertEqual(model.annotations.count, 1)
        XCTAssertTrue(model.message.contains("Orchid returns at noon"))
        XCTAssertFalse(model.message.contains("April 27"))
        model.runCommand(.reviewContext)
        XCTAssertTrue(model.showingLibrary)
        XCTAssertTrue(model.review.showingDraft)
        model.review.showingDraft = false
        model.annotations = []
        XCTAssertEqual(model.message, "")
        model.closeDiscussion()
        try await wait { !model.busy && model.activeChat == original && !model.knowledgeBlocked }
        XCTAssertTrue(model.showingLibrary)
        XCTAssertNil(model.libraryDiscussion)
        XCTAssertTrue(model.libraryLocation === location)
        XCTAssertEqual(location.document, other.id)
        XCTAssertEqual(location.filters.query, "Orchid")
        XCTAssertEqual(location.selection, [item.digest])
        XCTAssertEqual(model.draft, draft)
        XCTAssertNil(model.selectedSources(in: original))
        XCTAssertTrue(model.message.contains("October"))
        try store.delete(other)
        try store.delete(item)
        XCTAssertThrowsError(try model.checkKnowledge())
        try await wait { !model.knowledgeBlocked }
        XCTAssertEqual(model.message, model.draft)
        await model.workspace?.close()
    }
}

extension KnowledgeTests {
    func testConnectedNoteKeepsExactUTF8PositionAndSeparateSections() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "isolated")
        let prefix = "# Ångström\r\n## North\r\nPrivate value MAPLE-697\r\n"
        let south = "## South\r\nReturn PEAR-721"
        let item = source.item(1, .document, "trails/guide.md", prefix + south)
        let note = ConnectedNote(name: "project", path: item.name, revision: "LOCAL-REVISION")
        let saved = try store.save(source.item(2, .document, "trails/guide.md", "South orchard"), image: nil)
        var group = KnowledgeCollection(name: note.name)
        group.set(saved, included: true)
        try store.writeCollections([group])
        let index = try KnowledgeIndex(store: store, enabled: [group.id], notes: [(note, item)])
        let hits = index.matches("South PEAR 721", budget: 4096)
        XCTAssertEqual(hits.count, 2)
        XCTAssertEqual(hits.first?.citation?.offset, prefix.utf8.count)
        XCTAssertEqual(hits.first?.excerpt, south)
        XCTAssertNil(hits.last?.citation)
        let context = KnowledgeIndex.context(hits)
        XCTAssertFalse(context.contains("MAPLE"))
        XCTAssertFalse(context.contains(note.revision))
        XCTAssertEqual(KnowledgeIndex.unpack(context)?.sources.first?.text, south)
        XCTAssertTrue(index.matches("Pear", budget: 99).isEmpty)
    }

    @MainActor
    func testNoteScopeCitationsAndOptOutAreIndependent() async throws {
        guard let binary = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let project = temp.appendingPathComponent("Sample")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: temp)
        }
        let model = DesktopModel(server: URL(fileURLWithPath: binary),
                                 sessionsDirectory: temp.appendingPathComponent("Sessions"), historyDefaults: defaults)
        let end = ContinuousClock.now + .seconds(15)
        func wait(_ ready: () -> Bool) async throws {
            while !ready() {
                if ContinuousClock.now > end { throw ClientError("Note test timed out") }
                try await Task.sleep(for: .milliseconds(50))
            }
        }
        model.openProject(project, offline: true)
        try await wait { !model.busy }
        let chat = try XCTUnwrap(model.activeChat)
        let note = ConnectedNote(name: "project", path: "guide.md", revision: "one")
        let citation = NoteCitation(note: note, offset: 2, sourceRow: 1)
        XCTAssertTrue(model.connectedNotes(in: chat).isEmpty)
        model.draft = "Orchid request"
        model.setNote(note, enabled: true, in: chat)
        try await wait { !model.knowledgeBlocked }
        XCTAssertEqual(model.knowledge.unavailable, [note.id])
        XCTAssertEqual(model.message, model.draft)
        let saved = try model.libraryStore().save(.note("Weather", text: "Rowan marker"), image: nil)
        var group = KnowledgeCollection(name: "Field")
        group.set(saved, included: true)
        let index = try KnowledgeIndex(pages: [saved], group: group, vectors: nil)
        let locator = try XCTUnwrap(LibraryCitation(index.passages[0], row: 0, groups: index.groups))
        model.savePages([locator], message: "one", chat: chat)
        XCTAssertEqual(model.sentPages("one"), [locator])
        XCTAssertTrue(model.sentPages("other").isEmpty)
        model.saveCitations([citation], message: "one", chat: chat)
        model.startInCurrentProject()
        try await wait { !model.busy && model.activeChat != chat }
        XCTAssertTrue(model.connectedNotes(in: try XCTUnwrap(model.activeChat)).isEmpty)
        XCTAssertTrue(model.citations(for: "one").isEmpty)
        XCTAssertTrue(model.sentPages("one").isEmpty)
        model.select(chat.id)
        try await wait { model.activeChat == chat && !model.busy && !model.knowledgeBlocked }
        XCTAssertEqual(model.connectedNotes(in: chat), [note])
        model.disableKnowledge(in: chat)
        XCTAssertNil(model.knowledge.index)
        XCTAssertTrue(model.connectedNotes(in: chat).isEmpty)
        XCTAssertEqual(model.citations(for: "one"), [citation])
        XCTAssertEqual(model.sentPages("one"), [locator])
        model.forgetKnowledge(chat)
        XCTAssertTrue(model.sentPages("one").isEmpty)
        XCTAssertTrue(model.citations(for: "one").isEmpty)
        await model.workspace?.close()
    }
}

extension KnowledgeTests {
    @MainActor
    func testLibraryFiltersAndRevisionsPreserveExplicitMembership() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "test")
        let prior = try store.save(.note("Walks", text: "Tamarind route 17"), image: nil)
        let other = try store.save(source.item(2, .reply, "Routes", "Tamarind route 29"), image: nil)
        var group = KnowledgeCollection(name: "Travel")
        group.set(prior, included: true)
        group.set(other, included: true)
        try store.writeCollections([group])
        let updated = try store.update(prior, title: "Trails", text: "Tamarind route 42")
        XCTAssertTrue(group.contains(updated))
        XCTAssertThrowsError(try store.update(prior, title: "Lost", text: "Stale edit"))
        XCTAssertThrowsError(try store.delete(prior))
        let reopened = try store.entries().items
        let browser = LibraryLocation()
        browser.filters.filter = group.id
        browser.filters.kind = .document
        browser.filters.query = "Tamarind"
        browser.filters.project = "No project"
        XCTAssertEqual(LibraryCatalog(saved: reopened, groups: [group]).results(browser).rows.map(\.text), ["Tamarind route 42"])
        browser.open(.bases, base: group.id)
        browser.filters.ownership = .authored
        XCTAssertEqual(LibraryCatalog(saved: reopened, groups: [group]).results(browser).rows.map(\.name), ["Trails"])
        let scoped = try KnowledgeIndex(store: store, enabled: [group.id], selection: [prior.digest])
        XCTAssertEqual(scoped.matches("Tamarind route", budget: 4096).map(\.excerpt), ["Tamarind route 42"])
        let empty = try KnowledgeIndex(store: store, enabled: [group.id], selection: [])
        XCTAssertTrue(empty.matches("Tamarind route", budget: 4096).isEmpty)
    }
}
