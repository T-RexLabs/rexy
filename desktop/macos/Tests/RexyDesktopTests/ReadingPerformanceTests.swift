import SwiftUI
import XCTest
@testable import RexyDesktop

final class ReadingPerformanceTests: XCTestCase {
    @MainActor
    func testPassagesPreserveExactTargetsAndOnlyReuseMatchingLayout() throws {
        let text = (0..<40).map { $0 == 19 ? "## Next" : "Paragraph \($0)" }.joined(separator: "\n\n")
        let doc = ReplyDocument(text: text, fonts: .init(size: 14), project: nil)
        let ranges = doc.passages(startingAt: 13)
        XCTAssertEqual(ranges.flatMap(Array.init), Array(doc.blocks.indices))
        XCTAssertTrue(ranges.allSatisfy { $0.count <= 4 })
        XCTAssertTrue(ranges.contains { $0.lowerBound == 13 })
        XCTAssertTrue(ranges.contains { $0.lowerBound == 19 })
        let range = try XCTUnwrap(ranges.first)
        doc.recordReaderHeight(245, range: range, width: 720)
        XCTAssertEqual(doc.readerHeight(range, width: 720), 245)
        XCTAssertNil(doc.readerHeight(range, width: 510))
        XCTAssertNil(doc.readerHeight(0..<3, width: 720))
    }

    @MainActor
    func testTablesMountIndependentlyWithoutLosingHeadingOrJumpTargets() {
        let text = """
        ## Start

        Intro

        | Name | Value |
        | --- | --- |
        | A | 1 |

        First paragraph

        Second paragraph

        ## End
        """
        let doc = ReplyDocument(text: text, fonts: .init(size: 14), project: nil)
        XCTAssertEqual(doc.passages(startingAt: nil), [0..<2, 2..<3, 3..<5, 5..<6])
        XCTAssertEqual(doc.passages(startingAt: 4), [0..<2, 2..<3, 3..<4, 4..<5, 5..<6])
    }

    @MainActor
    func testWrappingCellsStayAlignedInWideAndScrollingTables() async throws {
        _ = NSApplication.shared
        let long = String(repeating: "wide text ", count: 8)
        let rows = [["One", "Two", "Three"], [long, "A", "B"], ["C", "D", long + "end"]]
        final class Origins { var x = [String: CGFloat]() }
        let origins = Origins()
        let table = ReplyTable(rows: rows, bodySize: 14) { value in
            Text(verbatim: value).onGeometryChange(for: CGFloat.self) {
                $0.frame(in: .global).minX
            } action: { x in origins.x[value] = x }
        }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 640, height: 480),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: table)
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil }
        for width in [640, 320] {
            window.setContentSize(NSSize(width: width, height: 480))
            try await Task.sleep(for: .milliseconds(100))
            for column in rows[0].indices {
                let x = try XCTUnwrap(origins.x[rows[1][column]])
                XCTAssertEqual(x, try XCTUnwrap(origins.x[rows[2][column]]), accuracy: 1)
            }
            let step = try XCTUnwrap(origins.x["A"]) - (try XCTUnwrap(origins.x[long]))
            if width == 640 { XCTAssertEqual(step, 640.0 / 3, accuracy: 1) }
            else { XCTAssertGreaterThan(step, 320.0 / 3) }
        }
    }

    @MainActor
    func testDistantPassageKeepsOnlyGeometryUntilFirstVisit() async throws {
        _ = NSApplication.shared
        let text = (0..<160).map { "Paragraph \($0)" }.joined(separator: "\n\n")
        let doc = ReplyDocument(text: text, fonts: .init(size: 14), project: nil)
        let location = ReadingLocation(1)
        location.preparedThrough = doc.blocks.count
        let far = (doc.blocks.count - 1)..<doc.blocks.count
        doc.recordReaderHeight(40, range: 1..<2, width: 540)
        final class Visits { var count = 0; var visible = false }
        let visits = Visits()
        let neighbour = Visits()
        let page = ScrollView {
            VStack(spacing: 0) {
                ReaderPassage(range: 1..<2, target: 0, location: location, document: doc, width: 540) {
                    Text("Top").frame(height: 40)
                        .onAppear { neighbour.visible = true }
                        .onDisappear { neighbour.visible = false }
                }
                Color.clear.frame(height: 1960)
                ReaderPassage(range: far, target: 0, location: location, document: doc, width: 540) {
                    Text("Far").frame(height: 180)
                        .onAppear { visits.count += 1; visits.visible = true }
                        .onDisappear { visits.visible = false }
                }
            }
        }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 540, height: 500),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: page)
        window.contentView = host
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil }
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(doc.readerHeight(far, width: 540), 180)
        XCTAssertFalse(visits.visible)
        XCTAssertFalse(neighbour.visible)
        location.positioned = true
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(visits.visible, "Preparation must stop retaining distant content")
        XCTAssertTrue(neighbour.visible, "Cached neighbours must appear even if the user never scrolls")
        func find(_ view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView { return scroll }
            return view.subviews.lazy.compactMap(find).first
        }
        let scroll = try XCTUnwrap(find(host))
        let height = scroll.documentView?.frame.height
        for y: CGFloat in [1600, 0, 1600] {
            scroll.contentView.scroll(to: NSPoint(x: 0, y: y))
            scroll.reflectScrolledClipView(scroll.contentView)
            try await Task.sleep(for: .milliseconds(100))
            XCTAssertTrue(visits.visible)
            XCTAssertEqual(visits.count, 2)
            XCTAssertEqual(scroll.documentView?.frame.height, height)
        }
    }

    @MainActor
    func testOpeningAtTopDefersTheTailUntilPositioned() async throws {
        _ = NSApplication.shared
        let text = (0..<12).map { "Paragraph \($0)" }.joined(separator: "\n\n")
        let fonts = FlightDeck.TypeScale.Conversation(size: 14)
        let doc = ReplyDocument(text: text, fonts: fonts, project: nil)
        let location = ReadingLocation(1, block: 0)
        location.preparedThrough = doc.blocks.count
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        let page = ScrollView {
            ReplyBlocks(document: doc, fonts: fonts, model: model, sequence: 1,
                        allowReview: false, reading: true, reader: location, restoreBlock: 0, readerWidth: 540)
                .equatable()
        }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 540, height: 500),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: page)
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil }
        try await Task.sleep(for: .milliseconds(150))
        let first = try XCTUnwrap(doc.readerHeight(0..<4, width: 540))
        XCTAssertNil(doc.readerHeight(8..<12, width: 540))
        location.positioned = true
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(first, doc.readerHeight(0..<4, width: 540))
        XCTAssertNotNil(doc.readerHeight(8..<12, width: 540))
    }

    @MainActor
    func testPreparedPassagesEnableSelectionAtRestWithoutRebuildingContent() async throws {
        try await checkPassageSelection(target: 0)
        try await checkPassageSelection(target: 1)
    }

    @MainActor
    private func checkPassageSelection(target: Int) async throws {
        _ = NSApplication.shared
        final class Selection {
            var preview: Bool?
            var appearances = 0
        }
        struct Probe: View {
            @Environment(\.readerPreview) var preview
            let state: Selection
            var body: some View {
                ReaderLabel(value: AttributedString("Selectable text"))
                    .frame(height: 60)
                    .onAppear { state.appearances += 1 }
                    .onChange(of: preview, initial: true) { state.preview = preview }
            }
        }
        let doc = ReplyDocument(text: "Start\n\nNearby\n\nLater", fonts: .init(size: 14), project: nil)
        let location = ReadingLocation(1)
        location.positioned = true
        location.preparedThrough = 3
        let first = Selection()
        let next = Selection()
        let page = ScrollView {
            VStack(spacing: 0) {
                ReaderPassage(range: 1..<2, target: target, location: location, document: doc, width: 540) {
                    Probe(state: first)
                }
                Color.clear.frame(height: 1240)
                ReaderPassage(range: 2..<3, target: target, location: location, document: doc, width: 540) {
                    Probe(state: next)
                }
            }
        }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 540, height: 500),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: page)
        window.contentView = host
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil }
        func find(_ view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView { return scroll }
            return view.subviews.lazy.compactMap(find).first
        }
        try await Task.sleep(for: .milliseconds(150))
        let scroll = try XCTUnwrap(find(host))
        let height = scroll.documentView?.frame.height
        XCTAssertEqual(first.preview, false)
        XCTAssertEqual(next.preview, true)
        location.scrolling = true
        try await Task.sleep(for: .milliseconds(60))
        scroll.contentView.scroll(to: NSPoint(x: 0, y: 850))
        scroll.reflectScrolledClipView(scroll.contentView)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(next.preview, true)
        location.scrolling = false
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(first.preview, true)
        XCTAssertEqual(next.preview, false)
        XCTAssertEqual(next.appearances, 1)
        XCTAssertEqual(scroll.documentView?.frame.height, height)

        // Reversing the gesture must restore the original target without
        // allocating a second copy or disabling the current selection early.
        location.scrolling = true
        scroll.contentView.scroll(to: .zero)
        scroll.reflectScrolledClipView(scroll.contentView)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(first.preview, true)
        XCTAssertEqual(next.preview, false)
        location.scrolling = false
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(first.preview, false)
        XCTAssertEqual(next.preview, true)
        XCTAssertEqual(first.appearances, 1)
        XCTAssertEqual(scroll.documentView?.frame.height, height)
    }

    @MainActor
    func testLongReply() async throws {
        let text: String
        if let path = ProcessInfo.processInfo.environment["REXY_READING_FIXTURE"] {
            text = try String(contentsOfFile: path, encoding: .utf8)
        } else {
            text = (1...16).map { index in
                """
                ## Section \(index)

                The example below belongs to **section \(index)**.

                ```swift
                let value = \(index)
                print(value)
                ```

                Use the value in the next step.

                Check the result before continuing.
                """ + (index.isMultiple(of: 3) ? """


                | Field | Description |
                | --- | --- |
                | Section | \(index) |
                | Note | This table changes the height of only some sections. |
                """ : "")
            }.joined(separator: "\n\n")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        let fonts = FlightDeck.TypeScale.Conversation(size: 14)
        let start = CACurrentMediaTime()
        let doc = model.replyCache.document(text, fonts: fonts, project: nil)
        print("READER blocks=\(doc.blocks.count) headings=\(doc.headings.count) parse=\((CACurrentMediaTime()-start)*1000)")
        let location = ReadingLocation(1)
        let chat = ScrollView {
            VStack(alignment: .leading) {
                AssistantText(text: text, fonts: fonts, sequence: 1)
            }.font(fonts.body).textSelection(.enabled).padding(20)
        }.environmentObject(model)
        let page = ReadingPage(location: location, document: doc, fonts: fonts, text: text,
                               operations: []).environmentObject(model)
        try await measureView(chat, name: "chat", location: nil, doc: doc)
        try await measureView(page, name: "reading", location: location, doc: doc)
        if doc.headings.count > 3 {
            let saved = ReadingLocation(1, block: doc.headings[doc.headings.count / 2].id)
            let reopened = ReadingPage(location: saved, document: doc, fonts: fonts, text: text,
                                       operations: []).environmentObject(model)
            try await measureView(reopened, name: "reopened", location: saved, doc: doc, model: model)
        }
    }

    @MainActor
    private func measureView<V: View>(_ root: V, name: String, location: ReadingLocation?, doc: ReplyDocument,
                                      model: DesktopModel? = nil) async throws {
        let size = NSSize(width: 710, height: 800)
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.titled, .resizable],
                              backing: .buffered, defer: false)
        let start = CACurrentMediaTime()
        let host = NSHostingView(rootView: root)
        window.contentView = host
        window.setContentSize(size)
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil }
        func flush() {
            window.layoutIfNeeded()
            window.displayIfNeeded()
            CATransaction.flush()
        }
        flush()
        let initial = (CACurrentMediaTime() - start) * 1000
        // Exercise both an early jump and restoration without any second jump.
        if let location, name == "reading", doc.headings.count > 3 {
            location.jump(to: doc.headings[doc.headings.count / 2].id)
        }
        try await Task.sleep(for: .milliseconds(650))
        func find(_ view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView, scroll.bounds.height > 300, scroll.bounds.width > 330 { return scroll }
            for child in view.subviews {
                if let result = find(child) { return result }
            }
            return nil
        }
        let scroll = try XCTUnwrap(find(host))
        let clip = scroll.contentView
        let content = try XCTUnwrap(scroll.documentView)
        let initialHeight = content.frame.height
        print("READER \(name) initial=\(initial) height=\(initialHeight) viewport=\(clip.bounds.size)")
        XCTAssertGreaterThan(initialHeight, 3000)
        let earlyJump = clip.bounds.minY
        if let location, doc.headings.count > 3 {
            XCTAssertGreaterThan(earlyJump, 100)
            if let model {
                let block = location.block
                for (mode, width) in [(LayoutMode.workspace, 1150.0), (.split, size.width)] {
                    model.layout = mode
                    window.setContentSize(NSSize(width: width, height: size.height))
                    try await Task.sleep(for: .milliseconds(150))
                    flush()
                    XCTAssertEqual(location.block, block)
                    XCTAssertEqual(content.frame.height, initialHeight, accuracy: 1)
                    XCTAssertEqual(clip.bounds.minY, earlyJump, accuracy: 1)
                }
            }
            location.jump(to: 0)
            try await Task.sleep(for: .milliseconds(150))
            XCTAssertEqual(clip.bounds.minY, 0, accuracy: 1)
        }
        var samples = [Double]()
        var drift: CGFloat = 0
        for step in 0...80 {
            let target = (content.frame.height - clip.bounds.height) * CGFloat(40 - abs(40 - step)) / 40
            let before = CACurrentMediaTime()
            clip.scroll(to: NSPoint(x: 0, y: target))
            scroll.reflectScrolledClipView(clip)
            flush()
            await Task.yield()
            flush()
            samples.append((CACurrentMediaTime() - before) * 1000)
            drift = max(drift, abs(clip.bounds.minY - target))
            try await Task.sleep(for: .milliseconds(4))
        }
        samples.sort()
        print("READER \(name) median=\(samples[40]) p95=\(samples[76]) max=\(samples[80]) drift=\(drift) height=\(content.frame.height)")
        XCTAssertEqual(content.frame.height, initialHeight, accuracy: 1)
        XCTAssertLessThanOrEqual(drift, 1)
        if let location, doc.headings.count > 3 {
            location.jump(to: doc.headings[doc.headings.count / 2].id)
            try await Task.sleep(for: .milliseconds(250))
            XCTAssertEqual(clip.bounds.minY, earlyJump, accuracy: 1)
            location.jump(to: 0)
            try await Task.sleep(for: .milliseconds(250))
            XCTAssertEqual(clip.bounds.minY, 0, accuracy: 1)
        }
    }
}
