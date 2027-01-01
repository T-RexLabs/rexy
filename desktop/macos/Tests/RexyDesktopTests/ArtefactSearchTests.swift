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
    func testArtefactNavigationKeepsSearchAndThePreviousLibraryLocation() throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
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
        XCTAssertEqual(model.libraryLocation.document, item.id)
        XCTAssertTrue(model.libraryLocation.searchReturn?.previous === original)
        XCTAssertEqual(model.conversationSearch.selectedItem, item.id)
        XCTAssertEqual(original.filters.query, "earlier")
    }
}
