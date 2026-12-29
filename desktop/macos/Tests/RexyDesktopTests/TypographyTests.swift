import SwiftUI
import XCTest
@testable import RexyDesktop

final class TypographyTests: XCTestCase {
    func testDesktopTextDefaultsAndCompactInput() {
        typealias Scale = FlightDeck.TypeScale
        let standard = Scale.Conversation(size: Scale.Conversation.defaultSize)
        XCTAssertEqual(Scale.interface, Font.body)
        XCTAssertEqual(standard.body, Font.system(size: 14))
        XCTAssertEqual(standard.input, Font.system(size: 13))
        XCTAssertEqual(standard.code, Scale.code)
        XCTAssertEqual(standard.lineSpacing, 3)
        let compact = Scale.Conversation(size: Scale.Conversation.range.lowerBound)
        XCTAssertEqual(compact.body, Font.system(size: 12))
        XCTAssertEqual(compact.input, compact.body)
        XCTAssertEqual(compact.code, Scale.code)
    }

    func testReplyParagraphsPreserveHardBreaksAndIndentation() {
        let text = "\n# Preview\r\n\r\n\r\nOpen `site.css`\n  on line 2.\n\n"
        XCTAssertEqual(TranscriptProse.paragraphs(text), ["# Preview", "Open `site.css`\n  on line 2."])
        XCTAssertTrue(TranscriptProse.paragraphs("\n\n").isEmpty)
    }

    func testReplyTableRetainsAdjacentProseAndRejectsBrokenRows() {
        let reply = """
        Preview
        | Element | Original | Replacement |
        |---|:---|---:|
        | Heading | Into the wild. | Into the Alps. |
        | CTA | Explore trails | Find your trail |
        Keep the destination.
        """
        XCTAssertEqual(TranscriptProse.blocks(reply), [
            .text("Preview"),
            .table([["Element", "Original", "Replacement"],
                    ["Heading", "Into the wild.", "Into the Alps."],
                    ["CTA", "Explore trails", "Find your trail"]]),
            .text("Keep the destination.")
        ])
        for malformed in ["| a | b |\n|---|---|\n| joined |", "a | b\n---", "| a | b |\n| -- | -- |\n| 1 | 2 |"] {
            XCTAssertEqual(TranscriptProse.blocks(malformed), [.text(malformed)])
        }
    }

    @MainActor
    func testClosingFenceDoesNotAddAnEmptyRow() {
        XCTAssertEqual(FencedCode.displayLines("a\n\nb\n"), ["a", "", "b"])
        XCTAssertEqual(FencedCode.displayLines("a\n\n"), ["a", ""])
        XCTAssertEqual(FencedCode.displayLines("a"), ["a"])
        XCTAssertTrue(FencedCode.displayLines("").isEmpty)
    }

    @MainActor
    func testStandaloneChatKeepsWebLinksWithoutTurningDottedNamesIntoFiles() {
        let text = AssistantText.render("`functions.request_user_input` `multi_tool_use.parallel` `site.css` `https://example.com`",
                                        fonts: .init(size: 14), projectLinks: false)
        XCTAssertTrue(AssistantText.sourceLinks(in: text).isEmpty)
        XCTAssertEqual(text.runs.compactMap { $0.link?.host }, ["example.com"])
    }

    @MainActor
    func testReplyOffersOneSourceActionPerLineAndIgnoresCSSValues() {
        let text = AssistantText.render("Use `-.065em` in `site.css:5`. See `site.css:5` and `site.css:6`.",
                                        fonts: .init(size: 14))
        XCTAssertEqual(AssistantText.sourceLinks(in: text).map(\.absoluteString),
                       ["rexy-file:/site.css#5", "rexy-file:/site.css#6"])
    }

    @MainActor
    func testMarkdownFollowsConversationSizeAndKeepsSourceLinks() throws {
        for size in [12.0, 14.0, 16.0, 22.0] {
            let fonts = FlightDeck.TypeScale.Conversation(size: size)
            let text = AssistantText.render("# Preview\n## Changes\nOpen `site.css`", fonts: fonts)
            let title = try XCTUnwrap(text.range(of: "Preview"))
            let subtitle = try XCTUnwrap(text.range(of: "Changes"))
            let code = try XCTUnwrap(text.range(of: "site.css"))
            XCTAssertEqual(text[title].font, Font.system(size: size + 2, weight: .semibold))
            XCTAssertEqual(text[subtitle].font, Font.system(size: size, weight: .semibold))
            XCTAssertEqual(text[code].font, Font.system(size: max(12, size - 2), design: .monospaced))
            XCTAssertEqual(text[code].link?.scheme, "rexy-file")
        }
    }
}
