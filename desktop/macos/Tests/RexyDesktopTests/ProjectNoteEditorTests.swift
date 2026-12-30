import XCTest
@testable import RexyDesktop

final class ProjectNoteEditorTests: XCTestCase {
    private func newNote() -> NoteDraft {
        NoteDraft(directory: "test", name: "project", path: "decisions/dispatch.md",
                  revision: nil, selector: nil, section: nil, original: "", content: "A decision")
    }

    func testBlankNoteCanBeEditedWithoutAnAttachment() throws {
        for text in ["", "  \n\t"] {
            XCTAssertNil(try NotePreview.attachment("empty.md", title: "Whole note", text: text))
            let draft = NoteDraft(directory: "test", name: "project", path: "empty.md",
                                  revision: "revision", selector: nil, section: nil,
                                  original: text, content: "First decision")
            XCTAssertFalse(draft.creating)
            XCTAssertNil(draft.problem)
            XCTAssertEqual(try NotePreview.attachment("empty.md", title: "Whole note",
                                                       text: draft.content)?.preview, "First decision")
        }
    }

    func testCreateValidatesRelativePathsAndUTF8Budget() {
        var draft = newNote()
        XCTAssertTrue(draft.creating)
        XCTAssertNil(draft.problem)
        XCTAssertEqual(draft.target, "project/decisions/dispatch.md")
        for path in ["", "/tmp/file.md", ".private.md", "other/../file.md", "empty//file.md", "file.txt"] {
            draft.path = path
            XCTAssertNotNil(draft.problem, path)
        }
        draft.path = "notes/plan.md"
        draft.content = " \n"
        XCTAssertNotNil(draft.problem)
        draft.content = String(repeating: "å", count: 8192)
        XCTAssertNil(draft.problem)
        draft.content += "x"
        XCTAssertNotNil(draft.problem)
    }

    func testSelectedEditKeepsSeparatorAndNeverReplacesWithAnEmptyDraft() {
        var draft = NoteDraft(directory: "test", name: "project", path: "routes.md", revision: "revision",
                              selector: "section:0", section: "North", original: "## North\r\nOld\r\n\r\n",
                              content: "## North\r\nNew")
        XCTAssertEqual(draft.replacement, "## North\r\nNew\r\n\r\n")
        XCTAssertNil(draft.problem)
        draft.content = draft.replacement
        XCTAssertEqual(draft.replacement, draft.content)
        draft.content = "## North\r\nOld"
        XCTAssertNotNil(draft.problem)
        draft.content = ""
        XCTAssertNotNil(draft.problem)
    }

    func testAppendAndReviewOnlyMarkChangedLines() {
        let original = "# Plan\r\n\r\nRoute A\r\n"
        XCTAssertEqual(NoteDraft.appending(nil, to: original), original)
        XCTAssertEqual(NoteDraft.appending("First\nsecond", to: original),
                       original + "\r\nFirst\r\nsecond\r\n")
        let comparison = NoteComparison(original, original.replacingOccurrences(of: "A", with: "B"))
        XCTAssertEqual(comparison.removed, [2])
        XCTAssertEqual(comparison.added, [2])
        XCTAssertEqual(comparison.current[2], "Route A")
        XCTAssertEqual(comparison.proposed[2], "Route B")
    }
}
