import XCTest
@testable import RexyClient
@testable import RexyDesktop

final class ReadingViewTests: XCTestCase {
    @MainActor
    func testReadingFollowsOneCompletedAnswer() throws {
        let messages = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":1,"kind":"user","text":"Question"},
         {"sequence":2,"kind":"tool","text":"Research"},
         {"sequence":3,"kind":"assistant","text":"First guide"},
         {"sequence":4,"kind":"user","text":"Follow-up"},
         {"sequence":5,"kind":"assistant","text":"Next guide"}]
        """.utf8))
        let rows = ConversationRow.group(messages)
        let location = ReadingLocation(3)
        XCTAssertNil(location.reply(in: []))
        XCTAssertNil(ReadingLocation(1).reply(in: rows))
        XCTAssertNil(ReadingLocation(2).reply(in: rows))
        XCTAssertEqual(location.reply(in: rows)?.text, "First guide")
        XCTAssertEqual(location.reply(in: rows)?.operations.map(\.sequence), [2])
        XCTAssertTrue(ReadingLocation(5).reply(in: rows)?.operations.isEmpty == true)
    }

    @MainActor
    func testRestoreOnlyReferenceAndPosition() throws {
        let tabs = WorkspaceTabs()
        let root = URL(fileURLWithPath: "/tmp")
        let first = ReadingLocation(3, block: 6)
        first.title = "Private title"
        tabs.show(.reading(first))
        tabs.show(.reading(ReadingLocation(5)))
        tabs.show(.reading(ReadingLocation(3)))
        XCTAssertEqual(tabs.items.count, 2)
        guard case .reading(let current) = tabs.active.content else { return XCTFail() }
        XCTAssertTrue(current === first)
        tabs.close(tabs.active)
        XCTAssertNil(tabs.reopen())
        let data = try JSONEncoder().encode(tabs.savedTabs(root: root))
        XCTAssertFalse(String(decoding: data, as: UTF8.self).contains("Private title"))
        let saved = try JSONDecoder().decode([SavedTab].self, from: data)
        let next = WorkspaceTabs()
        next.restore(saved + saved, root: root)
        XCTAssertEqual(next.items.count, 2)
        guard case .reading(let restored) = next.active.content else { return XCTFail() }
        XCTAssertEqual(restored.sequence, 3)
        XCTAssertEqual(restored.block, 6)
        next.leaveProject()
        XCTAssertTrue(next.items.isEmpty)
        XCTAssertFalse(next.canReopen)
    }

    @MainActor
    func testReaderDoesNotRequireHeadingsOrOfferPartialOutput() {
        let fonts = FlightDeck.TypeScale.Conversation(size: 14)
        let program = "```python\n" + String(repeating: "print(42)\n", count: 100) + "```"
        let document = ReplyDocument(text: program, fonts: fonts, project: nil)
        guard case .code("python", _) = document.blocks.first else { return XCTFail("Missing code") }
        XCTAssertTrue(document.longReply)
        XCTAssertFalse(document.offersNavigation)
        XCTAssertFalse(ReplyDocument(text: program, fonts: fonts, project: nil, streaming: true).longReply)
        XCTAssertFalse(ReplyDocument(text: "Short answer", fonts: fonts, project: nil).longReply)
    }
}
