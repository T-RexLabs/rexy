import SwiftUI
import XCTest
@testable import RexyDesktop

final class PageWritingTests: XCTestCase {
    func testHeadingConversionKeepsUnicodeNewlinesFencesAndCaret() throws {
        let body = "## Café 森\r\n\r\n~~~md\r\n# Sample\r\n~~~\r\nLast"
        let caret = NSRange(location: 7, length: 0)
        let h3 = try XCTUnwrap(PageEdit.heading(body, caret, level: 3))
        XCTAssertEqual(h3.text, "### Café 森")
        XCTAssertEqual(h3.selection.location, 8)
        XCTAssertNil(PageEdit.heading(body, caret, level: 2))
        XCTAssertNil(PageEdit.heading(body, (body as NSString).range(of: "Sample"), level: 1))
        let all = NSRange(location: 0, length: body.utf16.count)
        let formatted = try XCTUnwrap(PageEdit.heading(body, all, level: 1))
        XCTAssertEqual(formatted.text, "# Café 森\r\n\r\n~~~md\r\n# Sample\r\n~~~\r\n# Last")
        let plain = try XCTUnwrap(PageEdit.heading(formatted.text, formatted.selection, level: 0))
        XCTAssertEqual(plain.text, "Café 森\r\n\r\n~~~md\r\n# Sample\r\n~~~\r\nLast")
        XCTAssertEqual(PageEdit.heading("", NSRange(), level: 2)?.text, "## ")
        XCTAssertNil(PageEdit.heading("~~~\n", NSRange(location: 4, length: 0), level: 2))
    }

    func testSelectionFormattingPreservesSurroundingTextAndToggles() {
        let body: NSString = "First\nCafé and 森\nEnd"
        let selection = body.range(of: "Café and 森")
        let bold = PageEdit.wrap(body, selection, with: "**")
        let formatted = body.replacingCharacters(in: bold.range, with: bold.text) as NSString
        XCTAssertEqual(formatted, "First\n**Café and 森**\nEnd")
        XCTAssertEqual(formatted.substring(with: bold.selection), "Café and 森")
        let undo = PageEdit.wrap(formatted, bold.selection, with: "**")
        XCTAssertEqual(formatted.replacingCharacters(in: undo.range, with: undo.text), body as String)
        XCTAssertEqual(undo.selection, selection)
        let italic = PageEdit.wrap(formatted, bold.selection, with: "*")
        XCTAssertEqual(formatted.replacingCharacters(in: italic.range, with: italic.text), "First\n***Café and 森***\nEnd")
        let code = PageEdit.wrap(body, NSRange(location: 0, length: 0), with: "`")
        XCTAssertEqual(code.selection, NSRange(location: 1, length: 0))
        let list = PageEdit.prefix(body, body.range(of: "First\nCafé"), with: "- ")
        XCTAssertEqual(body.replacingCharacters(in: list.range, with: list.text), "- First\n- Café and 森\nEnd")
        let heading = PageEdit.prefix(body, NSRange(location: 1, length: 0), with: "## ")
        XCTAssertEqual(heading.selection.location, 4)
    }

    @MainActor
    func testLateSectionIsVisibleOnEnteringEdit() async throws {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 580, height: 340),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        defer { window.orderOut(nil); window.contentView = nil }
        let text = (1...80).map { "## Route \($0)\nDescription\n" }.joined()
        let offset = (text as NSString).range(of: "## Route 60").location
        let controls = PageWritingControls()
        window.contentView = NSHostingView(rootView: PageText(text: .constant(text), size: 14, markdown: true,
            focus: true, controls: controls, links: true, initialOffset: offset))
        window.orderBack(nil)
        window.layoutIfNeeded()
        await Task.yield()
        let view = try XCTUnwrap(controls.view)
        let manager = try XCTUnwrap(view.layoutManager)
        let glyph = manager.glyphIndexForCharacter(at: offset)
        let line = manager.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil)
        XCTAssertEqual(view.selectedRange().location, offset)
        XCTAssertTrue(view.visibleRect.contains(NSPoint(x: line.midX, y: line.midY)))
    }

    @MainActor
    func testNativeMarkdownAndPlainTextEditingInANarrowWindow() async throws {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 580, height: 480),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        defer { window.orderOut(nil); window.contentView = nil }
        for markdown in [true, false] {
            var body = "## Heading\nA paragraph"
            let controls = PageWritingControls()
            let host = NSHostingView(rootView: PageText(text: Binding(get: { body }, set: { body = $0 }),
                size: 14, markdown: markdown, focus: false, controls: controls, links: markdown))
            window.contentView = host
            window.orderBack(nil)
            window.layoutIfNeeded()
            await Task.yield()
            let view = try XCTUnwrap(controls.view)
            let storage = try XCTUnwrap(view.textStorage)
            let font = try XCTUnwrap(storage.attribute(.font, at: 4, effectiveRange: nil) as? NSFont)
            XCTAssertEqual(font.pointSize, markdown ? 17 : 12)
            XCTAssertEqual(view.string, body)
            XCTAssertLessThanOrEqual(view.frame.width, window.contentLayoutRect.width)
            view.setSelectedRange(NSRange(location: body.utf16.count, length: 0))
            view.insertText("[[", replacementRange: view.selectedRange())
            XCTAssertEqual(controls.linking, markdown)
            XCTAssertEqual(body.hasSuffix("[["), !markdown)
            window.contentView = nil
        }
    }

    private func page(_ name: String, parent: UUID? = nil) -> RexyDesktop.LibraryItem {
        var item = RexyDesktop.LibraryItem.note(name)
        item.page = PageProperties(parent: parent)
        item.saved = Date()
        return item
    }

    func testPickerScopesAndResolvesDuplicateNamesWithPortableLinks() throws {
        var base = KnowledgeCollection(name: "Field guide")
        var note = page("Notes")
        let ridge = page("Ridge")
        let first = page("Beacon", parent: ridge.page?.id)
        let second = page("Beacon")
        let hidden = page("Beacon private")
        let pages = [note, first, ridge, second]
        for item in pages { base.set(item, included: true) }
        let scope = LibraryScope(base, items: pages + [hidden])
        let source = try XCTUnwrap(note.page?.id)
        let choices = PageLinkChoice.matches(in: scope, excluding: source, query: "bea")
        XCTAssertEqual(Set(choices.map(\.id)), Set([first, second].compactMap { $0.page?.id }))
        XCTAssertEqual(Set(choices.map(\.detail)).count, 2)
        XCTAssertTrue(PageLinkChoice.matches(in: scope, excluding: source, query: "Notes").isEmpty)
        let target = try XCTUnwrap(choices.first { $0.id == first.page?.id })
        XCTAssertEqual(target.markdown(label: ""), first.pageLink)
        note.text = target.markdown(label: "Hike [here]")
        XCTAssertTrue(note.text.hasPrefix(#"[Hike \[here\]]("#))
        let tree = PageTree([note, first, second])
        XCTAssertEqual(tree.links(source).map(\.id), [first.id])
        XCTAssertEqual(tree.backlinks(target.id).map(\.id), [note.id])
    }

    func testOneSaveForPropertiesAndBodyWithConflictRecovery() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = LibraryStore(sessions: root, connection: "test")
        let raw = "---\ntitle: Notes\ncustom: keep\ntags: [early]\n---\nBody"
        let item = try store.importFile(FileSnapshot("notes.md", kind: "Text", parts: [DocumentPart("Text", raw)]))
        let parent = try store.save(.note("Parent"), image: nil)
        let page = try XCTUnwrap(item.page)
        var draft = PageDraft(item, page: page)
        XCTAssertFalse(draft.changed(from: item))
        draft.text = "## New heading"
        draft.page.parent = parent.page?.id
        draft.page.status = "published"
        draft.tags = "trail,  ridge, "
        draft.page.description = "Guide"
        let updated = try store.update(item, title: draft.title, text: draft.text, properties: draft.properties)
        draft.page = try XCTUnwrap(updated.page)
        XCTAssertFalse(draft.changed(from: updated))
        let path = store.pages.appendingPathComponent(page.filename)
        let saved = try MarkdownPage(Data(contentsOf: path))
        XCTAssertEqual(saved.fields["custom"]?.string, "keep")
        XCTAssertEqual(saved.body, draft.text)
        XCTAssertEqual(updated.page?.id, page.id)
        XCTAssertEqual(updated.page?.tags, ["trail", "ridge"])
        XCTAssertEqual(updated.page?.parent, parent.page?.id)
        let external = Data((String(decoding: saved.original, as: UTF8.self) + "\nExternal").utf8)
        try external.write(to: path)
        draft.text += "\nMy change"
        XCTAssertThrowsError(try store.update(updated, title: draft.title, text: draft.text, properties: draft.properties))
        XCTAssertEqual(try Data(contentsOf: path), external)
        let copy = try store.save(draft.copy(), image: nil)
        XCTAssertNotEqual(copy.page?.id, page.id)
        XCTAssertNil(copy.page?.parent)
        XCTAssertEqual(copy.page?.description, "Guide")
        XCTAssertEqual(copy.page?.status, "published")
        XCTAssertEqual(copy.text, draft.text)
    }
}
