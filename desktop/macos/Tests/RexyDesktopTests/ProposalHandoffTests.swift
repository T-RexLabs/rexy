import AppKit
import XCTest
@testable import RexyClient
@testable import RexyDesktop

final class ProposalHandoffTests: XCTestCase {
    func testMovedDiscussionRequiresTheCompleteDisclosedExchange() {
        let chat = EarlierChat(id: "chat", path: "Chats", name: "Chats", title: "Headline", pending: 0,
                               lines: [.init(user: true, text: "Older unrelated text"),
                                       .init(user: true, text: "Only the heading.\n" + DesktopAction.instructions),
                                       .init(user: false, text: "Use 24px.")])
        let preview = EarlierChat.excerpt([chat])
        let pair = chat.lastExchange(in: preview)
        XCTAssertEqual(pair, "User: Only the heading.\nRexy: Use 24px.")
        let discussion = Discussion(id: "destination", source: .moved(chat: chat.id), text: pair ?? "")
        XCTAssertNil(discussion.messageId)
        XCTAssertEqual(discussion.request, "Earlier discussion for context only:\nUser: Only the heading.\nRexy: Use 24px.")
        XCTAssertNil(chat.lastExchange(in: "Rexy: Use 24px."))
        XCTAssertNil(chat.lastExchange(in: ""))
    }

    private func proposal(_ id: Int64, digest: String = "saved") -> EditSummary {
        EditSummary(id: id, path: "site.css", digest: digest, state: .pending, detail: nil)
    }

    @MainActor
    func testRevisionIncludesOnlyTheSelectedDiffUntilTheDraftIsExplicitlyIncluded() async throws {
        _ = NSApplication.shared
        let model = DesktopModel()
        defer { model.tabs.shutDown() }
        let edit = proposal(1)
        let line = try XCTUnwrap(UnifiedDiff("@@ -1 +1 @@\n-old\n+new").lines.last)
        var comment = Annotation(tabID: UUID(), edit: edit, line: line, location: "Proposed L1", excerpt: line.text)
        comment.note = "Try 32px."
        let image = Annotation(tabID: UUID(), image: "data:image/png;base64,AAAA", label: "Unrelated")
        model.annotations = [image, comment]
        model.draft = "Private follow-up"
        let input = model.revisionInput(for: edit, feedback: "Keep it small.", includeDraft: false)
        XCTAssertEqual(input.notes.map(\.id), [comment.id])
        XCTAssertEqual(input.message, "Keep it small.\n\n" + comment.text)
        XCTAssertEqual(comment.displayContext, "+new")
        XCTAssertTrue(input.message.contains("Review #1 · site.css · saved · Proposed L1"))
        let shared = model.revisionInput(for: edit, feedback: "", includeDraft: true)
        XCTAssertEqual(shared.notes.map(\.id), [image.id, comment.id])
        XCTAssertTrue(shared.message.contains(model.draft))
        XCTAssertTrue(shared.message.contains("[Image #1]"))
        XCTAssertEqual(model.draft, "Private follow-up")
        XCTAssertEqual(model.annotations.map(\.id), [image.id, comment.id])

        // Identical path, different proposal or replaced diff.
        for other in [proposal(2), proposal(1, digest: "different")] {
            let alternative = model.revisionInput(for: other, feedback: "", includeDraft: true)
            XCTAssertEqual(alternative.notes.map(\.id), [image.id])
            XCTAssertFalse(alternative.message.contains("Try 32px."))
        }
        XCTAssertNotNil(model.proposalIssue)
    }

    @MainActor
    func testUnsentRevisionFeedbackIsScopedToTheExactDiffAndClearsOnSubmission() async {
        let review = ReviewModel()
        let first = proposal(1), other = proposal(2)
        review.setFeedback("First alternative", for: first)
        review.setFeedback("Second alternative", for: other)
        XCTAssertEqual(review.feedback(for: first), "First alternative")
        XCTAssertTrue(review.feedback(for: proposal(1, digest: "new")).isEmpty)
        review.requested("request", revising: first)
        XCTAssertTrue(review.feedback(for: first).isEmpty)
        XCTAssertEqual(review.feedback(for: other), "Second alternative")
    }
}
