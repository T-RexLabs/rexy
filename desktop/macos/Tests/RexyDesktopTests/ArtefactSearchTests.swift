import RexyClient
import XCTest
@testable import RexyDesktop

final class ArtefactSearchTests: XCTestCase {
    @MainActor
    func testCopiesWinAndProjectNamesDoNotGrantMembership() throws {
        func source(_ path: String) -> LibraryOrigin {
            let chat = SidebarChat(url: URL(fileURLWithPath: path), id: "same", connection: "offline")
            return LibraryOrigin(chat: chat, project: "Fieldwork", title: "Survey", activity: Date())
        }
        let first = source("/one/Fieldwork")
        let other = source("/two/Fieldwork")
        let original = first.item(2, .document, "Notes", "Original wording")
        var saved = original
        saved.text = "Orchid on the north ridge"
        saved.saved = Date()
        let linked = other.item(2, .image, "Orchid.png", "")
        var note = LibraryItem.note("Independent", text: "Orchid")
        note.saved = Date(timeIntervalSince1970: 0)
        let items = LibraryCatalog.merged(saved: [note, saved], linked: [original, linked, linked])
        XCTAssertEqual(items.map(\.id), [note.id, saved.id, linked.id])
        XCTAssertEqual(items.map(\.text), [note.text, saved.text, linked.text])
        let origins = [first.chat.reference: first, other.chat.reference: other]
        func find(_ term: String, _ filters: ArtefactFilters = .init()) throws -> [String] {
            try ArtefactHit.find(items, origins: origins, query: term, filters: filters).map(\.id)
        }
        XCTAssertEqual(try find("Orchid").count, 3)
        XCTAssertEqual(try find("original"), [])
        XCTAssertEqual(try find("orchid", .init(project: first.chat.url)), [saved.id])
        XCTAssertEqual(try find("orchid", .init(project: other.chat.url)), [linked.id])
        XCTAssertEqual(try find("orchid", .init(kind: .image, origin: .linked)), [linked.id])
        XCTAssertEqual(try find("orchid", .init(origin: .saved, activity: .week)), [saved.id])
        XCTAssertEqual(try find(note.locator), [note.id])
        let offline = try ArtefactHit.find([saved], origins: [:], query: "north", filters: .init())
        XCTAssertEqual(offline.first?.hasSource, false)
        XCTAssertEqual(offline.first?.excerpt, saved.text)
    }

    @MainActor
    func testArtefactNavigationKeepsSearchAndThePreviousLibraryLocation() async throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let model = DesktopModel(sessionsDirectory: root, historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        model.runCommand(.library)
        let original = model.libraryLocation
        original.filters.query = "earlier"
        model.showSearch()
        model.conversationSearch.artefacts = true
        model.conversationSearch.query = "ridge"
        let item = LibraryItem.note("Ridge")
        model.openArtefact(item)
        XCTAssertTrue(model.showingLibrary)
        XCTAssertFalse(model.showingSearch)
        _ = try await model.libraryLocation.takePreparation(connection: model.connectionKey, revision: model.libraryRevision)?.value()
        XCTAssertEqual(model.libraryLocation.document, item.id)
        XCTAssertTrue(model.libraryLocation.searchReturn?.previous === original)
        XCTAssertEqual(model.conversationSearch.selectedItem, item.id)
        XCTAssertEqual(original.filters.query, "earlier")

        let location = model.libraryLocation
        XCTAssertTrue(location.returnsToSearch)
        location.follow(.note("Child"))
        XCTAssertFalse(location.returnsToSearch)
        location.back()
        XCTAssertEqual(location.document, item.id)
        XCTAssertTrue(location.returnsToSearch)
        location.open(.all)
        XCTAssertFalse(location.returnsToSearch)
    }

    @MainActor
    func testLinkReuseIsLimitedToOneVisitWithUnchangedSources() throws {
        let project = URL(fileURLWithPath: "/sample")
        let revision = UUID()
        let linksAtOpen = UUID()
        let sources = ArtefactSearch.Sources(connection: "offline", revision: revision,
                                             projects: [:], recent: [project], linkRevision: linksAtOpen)
        let links = ArtefactSearch.Links()
        let chat = SidebarChat(url: project, id: "one", connection: "offline")
        let item = LibraryOrigin(chat: chat, project: "Fieldwork", title: "Survey")
            .item(1, .document, "Original", "Linked text")
        links.store([item], for: sources)
        let reused = try XCTUnwrap(links.items(for: sources))
        var copy = item
        copy.saved = Date()
        copy.text = "Edited in Library"
        XCTAssertEqual(LibraryCatalog(saved: [copy], linked: reused).items.map(\.text), [copy.text])
        links.clear()
        XCTAssertNil(links.items(for: sources))
        links.store(Array(repeating: item, count: 1025), for: sources)
        XCTAssertNil(links.items(for: sources))
        var large = item
        large.text = String(repeating: "x", count: 1024 * 1024)
        links.store(Array(repeating: large, count: 9), for: sources)
        XCTAssertNil(links.items(for: sources))

        for changed in [
            ArtefactSearch.Sources(connection: "other", revision: revision, projects: [:], recent: [project], linkRevision: linksAtOpen),
            .init(connection: "offline", revision: UUID(), projects: [:], recent: [project], linkRevision: linksAtOpen),
            .init(connection: "offline", revision: revision, projects: [:], recent: [], linkRevision: linksAtOpen),
            .init(connection: "offline", revision: revision, projects: [:], recent: [project], linkRevision: UUID()),
            .init(connection: "offline", revision: revision, projects: [project.path: ProjectHistory()],
                  recent: [project], linkRevision: linksAtOpen)
        ] {
            links.store([item], for: sources)
            XCTAssertNil(links.items(for: changed))
            XCTAssertNil(links.items(for: sources))
        }
    }

    @MainActor
    func testSavedReadIsFreshForEachVisitAndCannotCrossScopesOrConnections() async throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let model = DesktopModel(sessionsDirectory: root.appendingPathComponent("Sessions"), historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        let store = try model.libraryStore()
        let item = try store.save(.note("Ridge"), image: nil)
        let location = model.conversationSearch
        let connection = model.connectionKey
        let revision = model.libraryRevision
        func take() -> ArtefactSearch.SavedRead? {
            location.takeSavedRead(connection: connection, revision: revision)
        }

        model.showSearch()
        XCTAssertNil(take())
        model.leaveSearch()
        location.artefacts = true
        model.showSearch()
        let pending = try XCTUnwrap(take())
        XCTAssertNil(take())
        let result = try await pending.value()
        XCTAssertEqual(result.items.map(\.id), [item.id])

        location.prepareSavedRead(model)
        location.artefacts = false
        XCTAssertNil(take())
        location.artefacts = true
        location.prepareSavedRead(model)
        XCTAssertNil(location.takeSavedRead(connection: "other", revision: revision))
        XCTAssertNil(take())
        location.prepareSavedRead(model)
        XCTAssertNil(location.takeSavedRead(connection: connection, revision: UUID()))
        XCTAssertNil(take())
        location.prepareSavedRead(model)
        model.leaveSearch()
        XCTAssertNil(take())

        _ = try store.save(.note("Hill"), image: nil)
        model.showSearch()
        let second = try XCTUnwrap(take())
        let refreshed = try await second.value()
        XCTAssertEqual(refreshed.items.count, 2)
    }

    @MainActor
    func testRepeatedMessagesInvalidateLinkedItemsWithoutASidebarChange() throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        let chat = SidebarChat(url: URL(fileURLWithPath: "/sample"), id: "one", connection: "offline")
        let location = model.conversationSearch
        let events = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":1,"kind":"tool"},{"sequence":2,"kind":"user"},
         {"sequence":3,"kind":"assistant","text":"one"},{"sequence":4,"kind":"assistant","text":"two"}]
        """.utf8))
        for event in events {
            let previous = location.linkRevision
            model.receiveReplies([event], in: chat)
            XCTAssertEqual(location.linkRevision == previous, event.kind == "tool")
        }
    }

    @MainActor
    func testOriginIndexOrdersVisibleSourcesAndExcludesOtherConnections() async throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let sessions = try decoder.decode([Session].self, from: Data("""
        [{"session":"a","title":"A","activity_ms":1000},{"session":"b","title":"B","activity_ms":2000},
         {"session":"c","title":"C","activity_ms":3000},{"session":"d","title":"D","activity_ms":4000}]
        """.utf8))
        var history = ProjectHistory()
        history.record(sessions, active: nil, provider: "offline")
        history.connection = model.connectionKey
        history.archived = ["c"]
        history.hidden = ["d"]
        model.projects[folder.path] = history
        model.recent = [folder]

        let snapshot = try await model.libraryHistory().index()
        XCTAssertEqual(snapshot.ordered.map(\.chat.id), ["b", "a"])
        let chat = SidebarChat(url: folder, id: "b", connection: model.connectionKey)
        XCTAssertEqual(snapshot.lookup[chat.reference]?.chat, chat)
        model.projects[folder.path]?.connection = "other"
        let changed = try await model.libraryHistory().index()
        XCTAssertTrue(changed.lookup.isEmpty)
    }

    @MainActor
    func testSharedSearchFieldRejectsStaleMatchesAndUsesCurrentSelection() async throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let model = DesktopModel(sessionsDirectory: root, historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        model.showSearch()
        let location = model.conversationSearch
        location.artefacts = true
        location.query = "ridge"
        let request = ArtefactSearch.Request(connection: model.connectionKey, query: "ridge",
                                             filters: location.artefactFilters, snapshot: UUID())
        let items = ["First ridge", "Second ridge"].map { LibraryItem.note($0) }
        let matches = ArtefactSearch.Matches(request: request, rows: try ArtefactHit.find(
            items, origins: [:], query: "ridge", filters: .init()))
        XCTAssertEqual(matches.visible(in: location, connection: "other").count, 0)
        location.query = "peaks"
        matches.navigate(.return, location: location, model: model)
        XCTAssertTrue(model.showingSearch)
        location.query = "ridge"
        location.artefactFilters.origin = .saved
        matches.navigate(.return, location: location, model: model)
        XCTAssertTrue(model.showingSearch)
        location.artefactFilters = .init()
        matches.navigate(.downArrow, location: location, model: model)
        XCTAssertEqual(location.selectedItem, items[1].id)
        matches.navigate(.return, location: location, model: model)
        _ = try await model.libraryLocation.takePreparation(connection: model.connectionKey, revision: model.libraryRevision)?.value()
        XCTAssertEqual(model.libraryLocation.document, items[1].id)
    }

    @MainActor
    func testPreparedLibraryReadOnlyTransfersOnceAndRejectsChangedSources() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = LibraryStore(sessions: root, connection: "offline")
        let item = try store.save(.note("Ridge"), image: nil)
        let location = LibraryLocation(connection: "offline")
        let revision = UUID()
        location.prepareDocument(store: store, revision: revision)
        let preparation = try XCTUnwrap(location.takePreparation(connection: "offline", revision: revision))
        let result = try await preparation.value()
        XCTAssertEqual(result.entries.items.map(\.id), [item.id])
        XCTAssertNil(location.takePreparation(connection: "offline", revision: revision))
        location.prepareDocument(store: store, revision: revision)
        XCTAssertNil(location.takePreparation(connection: "other", revision: revision))
        location.prepareDocument(store: store, revision: revision)
        XCTAssertNil(location.takePreparation(connection: "offline", revision: UUID()))
        // Drain the store lock before removing the temporary directory.
        _ = try store.entries()
    }
}
