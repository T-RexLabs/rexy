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
        let items = LibraryCatalog(saved: [note, saved], linked: [original, linked]).items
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
