import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class FileSnapshotTests: XCTestCase {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: dir)
    }

    private func archive(_ name: String, _ files: [String: String]) throws -> URL {
        for (path, text) in files {
            let item = dir.appendingPathComponent(path)
            try FileManager.default.createDirectory(at: item.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(text.utf8).write(to: item)
        }
        let zip = Process()
        zip.currentDirectoryURL = dir
        zip.executableURL = URL(fileURLWithPath: "/usr/bin/zip")
        zip.arguments = ["-q", name] + files.keys.sorted()
        try zip.run()
        zip.waitUntilExit()
        XCTAssertEqual(zip.terminationStatus, 0)
        return dir.appendingPathComponent(name)
    }

    func testZipSelectsOnlyOneTextEntryAndNeverExpandsNestedPackages() throws {
        let zip = try archive("notes.zip", ["nested/info.txt": "Field notes", "ignored.txt": "Other", "nested.zip": "Never"])
        var file = try FileSnapshot.read(zip, imagesAllowed: false)
        XCTAssertEqual(file.options.count, 3)
        XCTAssertFalse(file.annotation.context.contains("Field notes"))
        file.selected = try XCTUnwrap(file.options.firstIndex { $0.title == "nested/info.txt" })
        XCTAssertEqual(file.annotation.context, "Attached file: notes.zip · nested/info.txt\nField notes\n[End of attachment]")
        XCTAssertNil(file.annotation.file)
        XCTAssertEqual(file.annotation.displayContext, "Field notes")
        XCTAssertFalse(file.annotation.context.contains(dir.path))
        let secret = try archive("secret.zip", ["data/.env.local": "EXCLUDED"])
        XCTAssertThrowsError(try FileSnapshot.read(secret, imagesAllowed: false))
    }

    func testTextSectionsAreLosslessAndEditableWithoutChangingDisk() throws {
        let input = String(repeating: "Ångström 漢字 ", count: 600)
        let url = dir.appendingPathComponent("notes.txt")
        try Data(input.utf8).write(to: url)
        var file = try FileSnapshot.read(url, imagesAllowed: false)
        XCTAssertGreaterThan(file.options.count, 1)
        XCTAssertEqual(file.options.map(\.text).joined(), input)
        XCTAssertTrue(file.options.allSatisfy { $0.text.utf8.count <= 3000 })
        file.edits[0] = "Excerpt"
        XCTAssertTrue(file.annotation.text.contains("Edited\nExcerpt\n[End of attachment]"))
        let user = "Describe\n\n" + file.annotation.text + "\n\n[Image #1]"
        XCTAssertEqual(UserMessage.compactFiles(user), "Describe\n\nAttached file: notes.txt · Part 1 of 4 · Edited\n\n[Image #1]")
        XCTAssertNil(UserMessage.compactFiles("Attached file: a.txt\nKeep this visible"))
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), input)
    }

    func testOfficeTextRejectsExternalEntitiesAndLeavesOutOtherParts() throws {
        let word = try archive("brief.docx", ["word/document.xml": """
        <w:document xmlns:w="urn:word"><w:body><w:p><w:r><w:t>North</w:t><w:tab/><w:t>42</w:t></w:r></w:p></w:body></w:document>
        """, "word/comments.xml": "<p>Other text</p>"])
        let file = try FileSnapshot.read(word, imagesAllowed: false)
        XCTAssertEqual(file.preview, "North\t42")
        let invalid = try archive("bad.docx", ["word/document.xml": "<!DOCTYPE p [<!ENTITY x 'test'>]><p>&x;</p>"])
        XCTAssertThrowsError(try FileSnapshot.read(invalid, imagesAllowed: false))
    }

    func testStoredCellsAndSlideOrderUsePackageRelationships() throws {
        let workbook = try archive("data.xlsx", [
            "xl/workbook.xml": """
            <workbook xmlns:r="urn:rel"><sheets><sheet name="Jobs" r:id="a"/><sheet state="hidden" name="Private" r:id="x"/></sheets></workbook>
            """,
            "xl/_rels/workbook.xml.rels": "<Relationships><Relationship Id='a' Target='/xl/worksheets/sheet1.xml'/></Relationships>",
            "xl/sharedStrings.xml": "<sst><si><t>Trail</t></si></sst>",
            "xl/worksheets/sheet1.xml": """
            <worksheet><cols><col min="2" max="3" hidden="1"/></cols><row><c r="B1"><v>999</v></c><c r="A1" t="s"><v>0</v></c><c r="D1"><f>2+3</f><v>5</v></c></row>
            <row hidden="1"><c r="B2"><v>99</v></c></row></worksheet>
            """
        ])
        let file = try FileSnapshot.read(workbook, imagesAllowed: false)
        XCTAssertEqual(file.annotation.label, "data.xlsx · Jobs")
        XCTAssertEqual(file.preview, "A1: Trail\nD1: 5\n")
        let deck = try archive("example.pptx", [
            "ppt/presentation.xml": "<presentation xmlns:r='urn:rel'><sldId id='2' r:id='b'/><sldId id='1' r:id='a'/></presentation>",
            "ppt/_rels/presentation.xml.rels": """
            <Relationships><Relationship Id="a" Target="slides/slide1.xml"/><Relationship Id="b" Target="slides/slide2.xml"/></Relationships>
            """,
            "ppt/slides/slide1.xml": "<sld><p><t>Last</t></p></sld>",
            "ppt/slides/slide2.xml": "<sld><p><t>First</t></p></sld>",
            "ppt/notesSlides/notesSlide1.xml": "<p><t>Notes</t></p>"
        ])
        let slides = try FileSnapshot.read(deck, imagesAllowed: false, combineOffice: false)
        XCTAssertEqual(slides.options.map(\.title), ["Slide 1", "Slide 2"])
        XCTAssertEqual(slides.options.map(\.text), ["First", "Last"])
        XCTAssertEqual(try FileSnapshot.read(deck, imagesAllowed: false).preview, "[Slide 1]\nFirst\n\n[Slide 2]\nLast")
    }

    func testPDFPagesAreIndividuallySelectableAndScansAreNotSentAsText() throws {
        var box = CGRect(x: 0, y: 0, width: 300, height: 300)
        let url = dir.appendingPathComponent("permit.pdf")
        let pdf = try XCTUnwrap(CGContext(url as CFURL, mediaBox: &box, nil))
        for text in ["Permit A", "Permit B"] {
            pdf.beginPDFPage(nil)
            pdf.textPosition = CGPoint(x: 20, y: 200)
            CTLineDraw(CTLineCreateWithAttributedString(NSAttributedString(string: text)), pdf)
            pdf.endPDFPage()
        }
        pdf.closePDF()
        var snapshot = try FileSnapshot.read(url, imagesAllowed: false)
        XCTAssertEqual(snapshot.options.map(\.title), ["All text", "Page 1", "Page 2"])
        XCTAssertTrue(snapshot.needsSelection)
        snapshot.selected = 2
        XCTAssertTrue(snapshot.annotation.context.contains("Permit B"))
        XCTAssertFalse(snapshot.annotation.context.contains("Permit A"))
        let blank = try XCTUnwrap(CGContext(url as CFURL, mediaBox: &box, nil))
        blank.beginPDFPage(nil)
        blank.endPDFPage()
        blank.closePDF()
        XCTAssertThrowsError(try FileSnapshot.read(url, imagesAllowed: false))
    }

    func testSharedTextIsAnInertCopyAndRejectsAmbiguousBoundaries() throws {
        let first = "Attached file: example.txt\nOne\n\nTwo\n[End of attachment]"
        let both = "My question\n\n" + first + "\nNote: note\n\n" + first
        let sent = SharedExcerpt.parse(both, sequence: 14)
        XCTAssertEqual(sent.count, 2)
        XCTAssertEqual(Set(sent.map(\.id)).count, 2)
        let item = try XCTUnwrap(sent.first)
        XCTAssertEqual(item.snapshot.annotation.context, first)
        XCTAssertNil(item.snapshot.annotation.file)
        var draft = item.snapshot.annotation
        let identity = draft.id
        draft.note = "Keep this"
        draft.editFileText("Sanitized")
        draft.editFileText("Final")
        XCTAssertEqual(draft.context, "Attached file: example.txt · Edited\nFinal\n[End of attachment]")
        XCTAssertEqual(draft.id, identity)
        XCTAssertEqual(draft.note, "Keep this")
        XCTAssertEqual(item.snapshot.annotation.context, first)
        XCTAssertEqual(item.text, "One\n\nTwo")
        XCTAssertTrue(SharedExcerpt.parse(first + "\n[End of attachment]", sequence: 5).isEmpty)
        XCTAssertTrue(SharedExcerpt.parse("Attached file: nested\n" + first, sequence: 5).isEmpty)
    }

    @MainActor
    func testLauncherRejectsUnknownToolsAsHostsAndUnsafeAddresses() {
        XCTAssertNil(WorkspaceTools.address("unknown"))
        XCTAssertNil(WorkspaceTools.address("file:///etc/hosts"))
        XCTAssertNil(WorkspaceTools.address("https://name:secret@example.com"))
        XCTAssertEqual(WorkspaceTools.address("localhost:9000")?.scheme, "http")
        XCTAssertEqual(WorkspaceTools.address("example.org")?.scheme, "https")
    }

    @MainActor
    func testChatFilesTabRestoresWithoutCachingImageDataInTabHistory() throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        let other = WorkspaceTabs()
        defer { tabs.shutDown(); other.shutDown() }
        tabs.show(.attachments)
        tabs.show(.attachments)
        XCTAssertEqual(tabs.items.count, 1)
        let pin = Annotation(tabID: UUID(), image: "data:image/png;base64,ABCD", label: "private-name")
        for id in 1...17 { tabs.rememberImages([pin], message: String(id)) }
        XCTAssertEqual(tabs.recentImages.count, 16)
        XCTAssertEqual(tabs.recentImages.first?.message, "17")
        let records = tabs.savedTabs(root: dir)
        XCTAssertEqual(records.first?.kind, "attachments")
        XCTAssertNil(records.first?.value)
        other.restore(records, root: dir)
        XCTAssertTrue(other.recentImages.isEmpty)
        XCTAssertEqual(other.active.title, "Chat files")
        tabs.close(tabs.active)
        XCTAssertNil(tabs.reopen())
        XCTAssertEqual(tabs.active.title, "Chat files")
        tabs.leaveProject()
        XCTAssertTrue(tabs.recentImages.isEmpty)
    }

    func testImageIsDecodedAndBoundedBeforeAttaching() throws {
        let rep = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 3000, pixelsHigh: 100,
            bitsPerSample: 8, samplesPerPixel: 3, hasAlpha: false, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        let url = dir.appendingPathComponent("test.jpg")
        try XCTUnwrap(rep.representation(using: .jpeg, properties: [:])).write(to: url)
        XCTAssertThrowsError(try FileSnapshot.read(url, imagesAllowed: false))
        let snapshot = try FileSnapshot.read(url, imagesAllowed: true)
        XCTAssertTrue(snapshot.annotation.label.contains("2048"))
        XCTAssertTrue(snapshot.annotation.image?.hasPrefix("data:image/png;base64,") == true)
        XCTAssertEqual(Annotation.message("Describe", with: [snapshot.annotation]), "Describe\n\n[Image #1]")
        try Data("plain".utf8).write(to: url)
        XCTAssertThrowsError(try FileSnapshot.read(url, imagesAllowed: true))
    }
}
