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
        location.restoreTitle(from: rows)
        XCTAssertEqual(location.title, "First guide")
        let second = ReadingLocation(5)
        second.restoreTitle(from: rows)
        XCTAssertEqual(second.title, "Next guide")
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
    func testSectionTargetsDoNotChangeWithRepeatedOrNestedTitles() {
        let fonts = FlightDeck.TypeScale.Conversation(size: 14)
        let guide = String(repeating: "Intro ", count: 160) + "\n## Run\nA\n### Test\nB\n## Run\nC"
        let document = ReplyDocument(text: guide, fonts: fonts, project: nil)
        XCTAssertEqual(document.headings.map(\.label), ["Run (1)", "Test", "Run (2)"])
        XCTAssertEqual(document.headings.map(\.nested), [false, true, false])
        XCTAssertEqual(document.sections, [0..<1, 1..<3, 3..<5, 5..<7])
        let two = ReplyDocument(text: "## First\n" + String(repeating: "Test ", count: 190) + "\n## Last",
                                fonts: fonts, project: nil)
        XCTAssertTrue(two.offersNavigation)
        XCTAssertEqual(two.sections, [0..<2, 2..<3])
        let short = ReplyDocument(text: "## Check\nA\n## Check\nB", fonts: fonts, project: nil)
        XCTAssertFalse(short.offersNavigation)
        XCTAssertEqual(short.headings.map(\.label), ["Check (1)", "Check (2)"])
        XCTAssertTrue(ReplyDocument(text: guide, fonts: fonts, project: nil, streaming: true).sections.isEmpty)
    }

    func testACompleteAnswerBelowTheQuestionStillOffersNavigation() {
        let frame = CGRect(x: 0, y: 145, width: 720, height: 456)
        XCTAssertEqual(ReplyNavigation.Position.measure(frame: frame, height: 680, first: true), .upcoming)
        XCTAssertEqual(ReplyNavigation.Position.measure(frame: frame, height: 680, first: false), .outside)
        XCTAssertEqual(ReplyNavigation.Position.measure(frame: frame, height: 280, first: true), .outside)
    }

    @MainActor
    func testLeavingAnOldPassageCannotClearTheNewChat() {
        let navigation = ReplyNavigation()
        let document = ReplyDocument(text: String(repeating: "Intro ", count: 160), fonts: .init(size: 14), project: nil)
        func passage(_ chat: String) -> ReplyNavigation.Passage {
            .init(chat: SidebarChat(url: URL(fileURLWithPath: "/tmp"), id: chat, connection: "test"),
                  anchor: ReplyAnchor(message: 3, block: 0), document: document)
        }
        navigation.update(passage("a"), position: .reading)
        navigation.update(passage("b"), position: .reading)
        navigation.update(passage("a"), position: .outside)
        XCTAssertEqual(navigation.current?.chat.id, "b")
        navigation.update(passage("b"), position: .outside)
        XCTAssertNil(navigation.current)
    }

    @MainActor
    func testLastSectionSelectionSurvivesAClampedScrollOffset() {
        let document = ReplyDocument(text: "## First\n" + String(repeating: "Test ", count: 190) + "\n## End",
                                     fonts: .init(size: 14), project: nil)
        let chat = SidebarChat(url: URL(fileURLWithPath: "/tmp"), id: "a", connection: "test")
        let visible = ReplyNavigation.Passage(chat: chat, anchor: .init(message: 3, block: 0), document: document)
        let navigation = ReplyNavigation()
        let jump = DesktopModel.MessageLocation(session: chat.id, sequence: 3, project: chat.url.path,
                                                target: .reading(section: 2))
        XCTAssertEqual(navigation.selectedBlock(for: visible, target: jump), 2)
        XCTAssertEqual(navigation.selectedBlock(for: visible, target: nil), 0)
        let other = ReplyNavigation.Passage(chat: chat, anchor: .init(message: 4, block: 0), document: document)
        XCTAssertEqual(navigation.selectedBlock(for: other, target: jump), 0)
    }

    @MainActor
    func testExplicitSectionReusesTheReaderButOrdinaryOpenKeepsItsPlace() {
        let tabs = WorkspaceTabs()
        let guide = ReadingLocation(3, block: 7)
        tabs.show(.reading(guide))
        tabs.show(.reading(ReadingLocation(3)))
        XCTAssertEqual(guide.block, 7)
        let before = guide.jumpID
        tabs.show(.reading(ReadingLocation(3, block: 0)))
        XCTAssertEqual(guide.block, 0)
        XCTAssertNotEqual(guide.jumpID, before)
        XCTAssertEqual(tabs.items.count, 1)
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
