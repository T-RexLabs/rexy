import PDFKit
import XCTest
@testable import RexyDesktop

final class MediaPreviewTests: XCTestCase {
    @MainActor
    func testInspectionFollowsOneBlockAcrossPanesAndClearsWithChat() {
        let cache = ReplyCache()
        let key = ReplyAnchor(message: 4, block: 1)
        let state = cache.inspection(at: key)
        state.slide = 1
        state.page = 3
        state.diagramSource = true
        XCTAssertEqual(cache.inspection(at: key).slide, 1)
        XCTAssertEqual(cache.inspection(at: key).page, 3)
        XCTAssertTrue(cache.inspection(at: key).diagramSource)
        XCTAssertEqual(cache.inspection(at: .init(message: 4, block: 2)).slide, 0)
        XCTAssertFalse(cache.inspection(at: .init(message: 5, block: 1)).diagramSource)
        cache.reset()
        XCTAssertEqual(cache.inspection(at: key).page, 0)
    }

    func testPDFPageAfterFileIsShortenedAndUnreadableInput() async throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".pdf")
        defer { try? FileManager.default.removeItem(at: file) }
        var box = CGRect(x: 0, y: 0, width: 400, height: 600)
        let pdf = try XCTUnwrap(CGContext(file as CFURL, mediaBox: &box, nil))
        pdf.beginPDFPage(nil)
        pdf.fill(box)
        pdf.endPDFPage()
        pdf.closePDF()
        let result = await PDFPages().render(file, index: 12, enlarged: false)
        let page = try XCTUnwrap(result)
        XCTAssertEqual(page.index, 0)
        XCTAssertEqual(page.count, 1)
        let enlarged = await PDFPages().render(file, index: 0, enlarged: true)
        XCTAssertGreaterThan(try XCTUnwrap(enlarged).image.height, page.image.height)
        try Data("invalid".utf8).write(to: file, options: .atomic)
        let invalid = await PDFPages().render(file, index: 0, enlarged: false)
        XCTAssertNil(invalid)
    }

    @MainActor
    func testRetryRechecksTheCurrentProjectAndLinkTarget() throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = base.appendingPathComponent("Project")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: base) }
        let item = try XCTUnwrap(ReplyResource.parse("[Report](notes.docx)", project: project))
        let file = project.appendingPathComponent("notes.docx")
        let outside = base.appendingPathComponent("notes.docx")
        XCTAssertNil(item.resolve(project: project, current: project))
        try Data([1]).write(to: file)
        XCTAssertNotNil(item.resolve(project: project, current: project))
        XCTAssertNil(item.resolve(project: project, current: base))
        try FileManager.default.moveItem(at: file, to: outside)
        try FileManager.default.createSymbolicLink(at: file, withDestinationURL: outside)
        XCTAssertNil(item.resolve(project: project, current: project))
    }
}
