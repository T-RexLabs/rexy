import SwiftUI
import XCTest
@testable import RexyDesktop

final class ReplyInspectionTests: XCTestCase {
    let rows = [["Trail", "Area", "Cost", "Change"],
                ["[Cedar](https://south.test)", "North", "**11**", "-3"],
                ["Pine", "South", "9", "4"],
                ["Moss | Lake", "North", "2", "6"],
                ["Birch", "North", "7", "0"]]

    @MainActor
    func testReusingMatchesKeepsMarkdownAndOrder() throws {
        let model = DesktopModel()
        let table = ReplyInspection()
        let formatted = try Dictionary(uniqueKeysWithValues: Set(rows.flatMap { $0 }).map {
            ($0, try AttributedString(markdown: $0))
        })
        table.filter = "south"
        XCTAssertEqual(table.visible(rows, formatted: formatted), [rows[0], rows[2]])
        table.filter = "  nOrth "
        table.sort.cycle(2)
        let visible = table.visible(rows, formatted: formatted)
        XCTAssertEqual(visible, [rows[0], rows[3], rows[4], rows[1]])
        let value = ReplySort().markdown(visible)
        XCTAssertEqual(TranscriptProse.blocks(value), [.table(visible)])
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let chat = SidebarChat(url: temp, id: "sample", connection: "offline")
        let origin = LibraryOrigin(chat: chat, project: "Trails", title: "Routes")
        let item = origin.item(17, .document, "Table", value, part: 2)
        _ = try LibraryStore(sessions: temp, connection: "offline").save(item, image: nil)
        let reopened = try LibraryStore(sessions: temp, connection: "offline").entries()
        XCTAssertEqual(reopened.items.first?.text, value)
        model.draft = "Compare these"
        XCTAssertTrue(model.appendReplyText(value, separateBlock: true))
        XCTAssertTrue(model.appendReplyText("- [ ] Check date", separateBlock: true))
        XCTAssertEqual(model.draft, "Compare these\n\n" + value + "\n\n- [ ] Check date")
        let prior = model.draft
        XCTAssertFalse(model.appendReplyText(String(repeating: "X", count: 4096), separateBlock: true))
        XCTAssertEqual(model.draft, prior)
        XCTAssertTrue(model.transcript.messages.isEmpty)
        table.filter = "No such trail"
        XCTAssertEqual(table.visible(rows), [rows[0]])
        table.resetTable()
        XCTAssertEqual(table.visible(rows), rows)
    }

    func testCompareOnlyUnambiguousValues() throws {
        let options = TableComparison.options(rows)
        XCTAssertEqual(options.map(\.column), [3])
        XCTAssertEqual(options.first?.bars.map(\.value), [-3, 4, 6, 0])
        func pair(_ a: String, _ b: String) -> [TableComparison] {
            TableComparison.options([["Item", "Price"], ["A", a], ["B", b]])
        }
        let prices = try XCTUnwrap(pair("€1.50", "€2").first)
        XCTAssertEqual(prices.bars.map(\.text), ["€1.50", "€2"])
        XCTAssertEqual(pair("-4%", "1%").first?.bars.first?.value, -4)
        for ambiguous in ["", "£2", "2", "2%", "€3,500", "€NaN", "€1e99", "€9–12", "€9%"] {
            XCTAssertTrue(pair("€1", ambiguous).isEmpty)
        }
        XCTAssertTrue(TableComparison.options(rows + [rows[1]]).isEmpty)
        XCTAssertTrue(TableComparison.options(rows + [["X"]]).isEmpty)
        XCTAssertTrue(TableComparison.options([rows[0]]).isEmpty)
    }

    @MainActor
    func testReaderAndChatShareOnlyTheirOwnBlock() {
        let cache = ReplyCache()
        let id = ReplyAnchor(message: 4, block: 1)
        let chat = cache.inspection(at: id)
        chat.filter = "North"
        chat.metric = 3
        chat.mode = .data
        chat.point = "Moss"
        for size in [14.0, 18.0] {
            _ = cache.document("Hello", fonts: .init(size: size), project: nil)
            XCTAssertTrue(cache.inspection(at: id) === chat)
        }
        XCTAssertNil(cache.inspection(at: .init(message: 4, block: 2)).point)
        XCTAssertNil(cache.inspection(at: .init(message: 5, block: 1)).metric)
        chat.resetTable()
        XCTAssertEqual(chat.point, "Moss")
        XCTAssertEqual(chat.mode, .data)
        cache.reset()
        XCTAssertNil(cache.inspection(at: id).point)
    }

    @MainActor
    func testChecklistAndChartFollowUp() throws {
        let tasks = try XCTUnwrap(ReplyChecklist.Entry.parse("- [x] Pack\n- [ ] Weather\n- [ ] Route"))
        XCTAssertEqual(ReplyChecklist.markdown(tasks, changes: [1], remaining: true), "- [ ] Route")
        XCTAssertEqual(ReplyChecklist.markdown(tasks, changes: [1,2], remaining: true), "")
        XCTAssertEqual(ReplyChecklist.markdown(tasks, changes: [0,2], remaining: false),
                       "- [ ] Pack\n- [ ] Weather\n- [x] Route")
        let series = try XCTUnwrap(ReplySeries.parse(#"{"type":"bar","title":"Visits","data":[{"label":"A","value":12}]}"#))
        XCTAssertNil(series.point("B"))
        XCTAssertEqual(series.point("A")?.caption, "A · 12")
    }
}
