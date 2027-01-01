import XCTest
import SwiftUI
@testable import RexyDesktop

final class PreviewReuseTests: XCTestCase {
    let source = LibraryOrigin(chat: SidebarChat(url: URL(fileURLWithPath: "/sample"), id: "original", connection: "test"),
                               project: "Sample", title: "Walks")
    var origin: PreviewOrigin { PreviewOrigin(source: source, anchor: .init(message: 12, block: 1)) }

    func testAnnotationSavesOnlyTheSelectedPixelsAndNote() throws {
        let context = try XCTUnwrap(CGContext(data: nil, width: 100, height: 80, bitsPerComponent: 8,
                                              bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(NSColor.yellow.cgColor)
        context.fill(CGRect(x: 0, y: 0, width: 100, height: 80))
        let image = try XCTUnwrap(context.makeImage())
        let region = CGRect(x: 0.75, y: 0.5, width: -0.5, height: -0.25)
        let crop = try PreviewSelection.crop(image, region: region)
        XCTAssertEqual(crop.width, 50)
        XCTAssertEqual(crop.height, 20)
        XCTAssertThrowsError(try PreviewSelection.crop(image, region: .zero))
        let selection = PreviewSelection.picture(image, region, "Mark this trail")
        let copy = try selection.prepare(origin: origin, name: "Guide")
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let store = LibraryStore(sessions: folder, connection: "test")
        let group = KnowledgeCollection(name: "Trips")
        try store.writeCollections([group])
        let filing = LibraryFiling(groups: [group], base: group.id)
        let saved = try filing.file(copy.item, in: store, image: copy.image)
        XCTAssertTrue(try store.collections()[0].contains(saved))
        let reopened = try XCTUnwrap(store.entry(saved.digest))
        let snapshot = try reopened.snapshot(image: store.image(reopened))
        XCTAssertEqual(snapshot.annotation.note, "Mark this trail")
        XCTAssertEqual(snapshot.annotation.previewImage?.size, CGSize(width: 50, height: 20))
        XCTAssertEqual(reopened.origin, source.chat.reference)
        XCTAssertEqual(reopened.sequence, 12)
        XCTAssertNotEqual(copy.id, try PreviewSelection.picture(image, nil, "").prepare(origin: origin, name: "Guide").id)
    }

    @MainActor
    func testExcerptDoesNotDefaultToFullTextOrSilentlyTruncate() throws {
        let text = "Private\nÅland\nPrivate"
        let range = (text as NSString).range(of: "Åland")
        XCTAssertEqual(PassagePreview.excerpt(text, range: range), "Åland")
        XCTAssertEqual(PassagePreview.excerpt(text, range: NSRange(location: 0, length: 0)), "")
        let one = try PreviewSelection.passage("Åland").prepare(origin: origin, name: "Slide 2")
        let two = try PreviewSelection.passage("Bergen").prepare(origin: origin, name: "Slide 2")
        XCTAssertNotEqual(one.id, two.id)
        XCTAssertEqual(try one.attachment().preview, "Åland")
        let oversized = try PreviewSelection.passage(String(repeating: "a", count: 3700)).prepare(origin: origin, name: "Page 1")
        XCTAssertThrowsError(try oversized.attachment())
    }

    func testAlternateDiagramKeepsSourceAndRendersAsADiagram() throws {
        let code = "```d2\nBuild -> Test: check\n```"
        let diagram = try PreviewSelection.diagram(code, nil).prepare(origin: origin, name: "D2")
        XCTAssertEqual(diagram.item.kind, .diagram)
        XCTAssertEqual(try diagram.attachment().preview, code)
        XCTAssertNotNil(diagram.item.diagram)
        XCTAssertNotEqual(diagram.item.diagram, code)
        let linked = try PreviewSelection.diagram("```mermaid\ngraph LR\nA --> B\n```", 0)
            .prepare(origin: origin, name: "Mermaid")
        XCTAssertNotEqual(linked.id, diagram.id)
        XCTAssertEqual(linked.item.part, 0)
    }
}
