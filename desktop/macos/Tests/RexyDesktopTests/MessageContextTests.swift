import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class MessageContextTests: XCTestCase {
    func testPointerSampleShowsTheRoleAndKeepsCoordinatesInMessageText() {
        let context = "Mac control AXTextField · screen x, y, width, height (22, 30, 200, 44) pt."
        let pin = Annotation(tabID: UUID(), control: context)
        XCTAssertEqual(pin.contextType, "Text Field")
        XCTAssertEqual(pin.text, context)
    }

    @MainActor
    private func withProject(_ check: (DesktopModel, URL) async throws -> Void) async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let project = root.appendingPathComponent("Project", isDirectory: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: root)
        }
        for folder in ["home", "archive"] {
            let directory = project.appendingPathComponent(folder)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try Data("private\nheader\nlink\nlabel".utf8).write(to: directory.appendingPathComponent("Menu.tsx"))
        }
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        model.openProject(project, offline: true)
        do {
            let deadline = ContinuousClock.now + .seconds(12)
            while model.connecting || model.organizing {
                if ContinuousClock.now >= deadline { throw ClientError("Opening the project timed out.") }
                try await Task.sleep(for: .milliseconds(50))
            }
            XCTAssertNil(model.error)
            try await check(model, Workspace.projectRoot(project))
        } catch {
            await model.workspace?.close()
            throw error
        }
        await model.workspace?.close()
    }

    @MainActor
    func testMixedContextValidatesSizeAndDestinationBeforeChangingDraft() async throws {
        try await withProject { model, project in
            let chat = try XCTUnwrap(model.activeChat)
            let path = try await ContextSource.file("home/Menu.tsx").projectCopy(root: project, images: false, pathOnly: true)
            let note = LibraryItem.note("Release", text: "Ship it")
            let copy = ContextCopy(source: .library(note), file: try note.snapshot(image: nil))
            model.draft = String(repeating: "å", count: 2040)
            do {
                try await model.addContext([path, copy], to: chat, workspace: model.workspace)
                XCTFail("The combined message exceeds the UTF-8 limit.")
            } catch { XCTAssertTrue(model.annotations.isEmpty) }
            XCTAssertEqual(model.draft.utf8.count, 4080)
            model.draft = "Check"
            let other = SidebarChat(url: chat.url, id: "another", connection: chat.connection)
            do {
                try await model.addContext([path, copy], to: other, workspace: model.workspace)
                XCTFail("The destination changed.")
            } catch { XCTAssertTrue(model.annotations.isEmpty) }
            try await model.addContext([path, copy], to: chat, workspace: model.workspace)
            XCTAssertEqual(model.annotations.count, 2)
            XCTAssertTrue(model.message.contains("home/Menu.tsx"))
            XCTAssertFalse(model.message.contains("private"))
            XCTAssertTrue(model.message.contains("Ship it"))
            XCTAssertEqual(model.draft, "Check")
        }
    }

    @MainActor
    func testContextHandoffIncludesOnlySessionFactsAndResolvesInSearch() async throws {
        try await withProject { model, project in
            let chat = try XCTUnwrap(model.activeChat)
            model.draft = "Private text"
            model.error = "Raw error"
            let board = NSPasteboard.withUniqueName()
            defer { board.releaseGlobally() }
            model.copyContext(event: 42, to: board)
            let summary = try XCTUnwrap(board.string(forType: .string))
            XCTAssertTrue(summary.contains("Session: " + chat.id))
            XCTAssertTrue(summary.contains("Workspace: Project"))
            XCTAssertTrue(summary.contains("File access: Read only"))
            XCTAssertTrue(summary.contains("Message event: 42"))
            XCTAssertFalse(summary.contains(project.path))
            XCTAssertFalse(summary.contains("Private text"))
            XCTAssertFalse(summary.contains("Raw error"))
            XCTAssertEqual(model.draft, "Private text")
            XCTAssertEqual(PaletteRow.rows(model, query: "session info").first?.id, .copyContext)
            for query in [summary, chat.reference] {
                let scope = ConversationSearchScope(model, query: query, filters: .init())
                XCTAssertFalse(scope.searchesMessages)
                XCTAssertEqual(scope.results().map(\.id), [chat])
                XCTAssertEqual(scope.results().first?.match?.sequence, query == summary ? 42 : nil)
            }
            XCTAssertNil(SessionReference(chat.reference + "/-3"))
        }
    }

    @MainActor
    func testPlanOnceSeparatesTheNextMessageFromFilePermissions() async throws {
        try await withProject { model, _ in
            model.draft = "Plan the migration"
            model.runCommand(.plan)
            XCTAssertTrue(model.options.plan)
            XCTAssertTrue(model.outgoingText.contains("Do not edit files in this turn."))
            XCTAssertTrue(model.sendHint.contains("once"))
            XCTAssertTrue(model.proposalIssue?.contains("Plan once") == true)
            XCTAssertTrue(model.sessionContext()?.contains("Next message: Plan once") == true)
            XCTAssertFalse(model.showsComposerProposal)
            model.runCommand(.plan)
            XCTAssertEqual(model.review.access, .readOnly)
            XCTAssertEqual(model.outgoingText, model.draft)
            XCTAssertFalse(model.sessionContext()?.contains("Plan once") == true)
        }
    }

    func testAttachmentSlotsKeepTheNewestAndAccountForEveryHiddenItem() {
        var pins = [Annotation]()
        XCTAssertEqual(AttachmentSlot.visible(pins), [])
        for count in 1...100 {
            let pin = Annotation(tabID: UUID(), image: "data:image/png;base64,AA==", label: "Example \(count)")
            pins.append(pin)
            let slots = AttachmentSlot.visible(pins)
            XCTAssertEqual(slots.count, min(4, count))
            XCTAssertEqual(slots.last, .item(count - 1, pin.id))
            let indices = slots.flatMap { slot -> [Int] in
                switch slot {
                case .item(let index, let id):
                    XCTAssertEqual(id, pins[index].id)
                    return [index]
                case .more(let hidden, let first):
                    XCTAssertEqual(first, pins[2].id)
                    return Array(hidden)
                }
            }
            XCTAssertEqual(indices, Array(0..<count))
        }
    }

    @MainActor
    func testFindAndEditHiddenReplacementWithoutSharingOriginalLabel() async throws {
        try await withProject { model, project in
            model.draft = "Check the header"
            model.options = ComposerOptions(goal: "Keep it simple", plan: true)
            var link = try XCTUnwrap(SurfaceSelection(tag: "a", geometry: [80,80,100,30,600,400],
                viewport: CGSize(width: 600, height: 400), offset: .zero))
            link.localLabel = "Browse routes"
            link.webTargetID = 1
            link.editableText = link.localLabel
            var pin = Annotation(tabID: UUID(), surfaceID: UUID(), selection: link.replacingText(with: "Find a trail"),
                                 origin: try XCTUnwrap(URL(string: "http://localhost/")))
            for path in ["home/Menu.tsx", "archive/Menu.tsx"] {
                model.attach(Annotation(tabID: UUID(), file: project.appendingPathComponent(path), path: path))
            }
            model.attach(pin)
            for i in 1...3 {
                model.attach(Annotation(tabID: UUID(), image: "data:image/png;base64,AA==", label: "Example \(i)"))
            }
            XCTAssertEqual(model.annotations.count, 6)
            XCTAssertEqual(model.attachmentTitle(pin), "Link · Browse routes → Find a trail")
            XCTAssertFalse(model.outgoingText.contains("Browse routes"))
            XCTAssertTrue(model.outgoingText.contains("Find a trail"))

            let scope = ConversationSearchScope(model, query: "trail", filters: .init(field: .drafts))
            let result = try XCTUnwrap(scope.results().first)
            XCTAssertEqual(result.attachmentID, pin.id)
            model.openSearchResult(result)
            model.revealAttachmentMatch()
            XCTAssertEqual(model.review.attachmentFocus, pin.id)
            model.review.showingDraft = false
            XCTAssertNil(model.review.attachmentFocus)

            let ids = model.annotations.map(\.id)
            XCTAssertEqual(AttachmentSlot.visible(model.annotations)[2], .more(2..<5, pin.id))
            pin.note = "Shorter copy"
            model.attach(pin)
            XCTAssertEqual(model.annotations.map(\.id), ids)
            model.remove(model.annotations[1])
            XCTAssertEqual(AttachmentSlot.visible(model.annotations)[1], .item(1, pin.id))
            model.remove(model.annotations[0])
            XCTAssertEqual(AttachmentSlot.visible(model.annotations).first, .item(0, pin.id))
            XCTAssertEqual(model.annotations.map(\.id), Array(ids.dropFirst(2)))
            XCTAssertEqual(model.annotations.first?.note, "Shorter copy")
            XCTAssertEqual(model.draft, "Check the header")
            XCTAssertEqual(model.options, ComposerOptions(goal: "Keep it simple", plan: true))
        }
    }

    @MainActor
    func testReviewDistinguishesPathsAndSnapshotsWithoutSending() async throws {
        try await withProject { model, project in
            model.draft = "  Compare these"
            XCTAssertFalse(DesktopCommand.reviewContext.info(model).enabled)
            XCTAssertFalse(DesktopCommand.attachReference.info(model).enabled)
            let path = "archive/Menu.tsx"
            let archive = project.appendingPathComponent(path)
            model.openProjectFile(.init(root: project, path: path, line: nil))
            XCTAssertTrue(DesktopCommand.attachReference.info(model).enabled)
            model.runCommand(.attachReference)
            XCTAssertFalse(DesktopCommand.attachReference.info(model).enabled)
            XCTAssertTrue(model.attachFiles([archive, archive], openTabs: false))
            XCTAssertEqual(model.tabs.items.count, 1)
            XCTAssertEqual(model.outgoingText, "Compare these\n\nProject file: archive/Menu.tsx")

            let file = project.appendingPathComponent("home/Menu.tsx")
            var pin = Annotation(tabID: UUID(), file: file, path: "home/Menu.tsx", lines: 3...4, excerpt: "link\nlabel")
            model.attach(pin)
            pin.note = "Keep this"
            model.attach(pin)
            try Data("Changed on disk".utf8).write(to: file)
            XCTAssertEqual(model.annotations.map(model.attachmentTitle), [path, "home/Menu.tsx · L3–4"])
            XCTAssertEqual(pin.displayContext, "link\nlabel")
            XCTAssertEqual(pin.contextTitle, "home/Menu.tsx · L3–4")
            XCTAssertEqual(PaletteRow.rows(model, query: "review annotations").map(\.id), [.reviewContext])
            model.runCommand(.reviewContext)
            XCTAssertTrue(model.review.showingDraft)
            XCTAssertFalse(DesktopCommand.reviewContext.info(model).enabled)
            model.editNote(pin)
            XCTAssertEqual(model.editor?.id, pin.id)
            model.editor = nil
            XCTAssertTrue(model.review.showingDraft)
            XCTAssertFalse(model.sending)
            XCTAssertEqual(model.draft, "  Compare these")
            XCTAssertEqual(model.outgoingText, """
                Compare these

                Project file: archive/Menu.tsx

                Project file: home/Menu.tsx · L3–4
                link
                label
                Note: Keep this
                """)
        }
    }

    @MainActor
    func testRecoverOversizedMessageWithoutChangingOtherContext() async throws {
        try await withProject { model, project in
            model.options.plan = true
            model.draft = "Check this"
            let path = "home/Menu.tsx"
            let file = project.appendingPathComponent(path)
            var pin = Annotation(tabID: UUID(), file: file, path: path, lines: 1...1,
                                 excerpt: String(repeating: "å", count: 2000))
            pin.note = "Review"
            model.attach(pin)
            XCTAssertGreaterThan(model.projectedBytes(for: pin), 4096)
            let reference = try XCTUnwrap(model.reference(for: pin))
            XCTAssertEqual(reference.id, pin.id)
            XCTAssertNil(reference.lines)
            XCTAssertLessThan(model.projectedBytes(for: reference), 4096)
            XCTAssertTrue(model.outgoingText.contains("å"))
            model.attach(reference)
            XCTAssertNil(model.reference(for: pin))
            XCTAssertEqual(model.annotations.count, 1)
            XCTAssertEqual(model.outgoingText, ComposerOptions(plan: true).applying(to:
                "Check this\n\nProject file: home/Menu.tsx\nNote: Review"))
        }
    }

    @MainActor
    func testRemovingImageUpdatesMessageAndNumbering() async throws {
        try await withProject { model, _ in
            let data = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            let first = Annotation(tabID: UUID(), image: data, label: "First")
            var second = Annotation(tabID: UUID(), image: data, label: "Second")
            second.note = "Visible"
            XCTAssertNotNil(first.previewImage)
            model.attach(first)
            model.attach(second)
            XCTAssertEqual(model.outgoingText, "[Image #1]\n\n[Image #2] Visible")
            model.remove(first)
            XCTAssertEqual(model.outgoingText, "[Image #1] Visible")
            model.remove(second)
            XCTAssertFalse(model.hasMessageContext)
            XCTAssertEqual(model.outgoingText, "")
        }
    }
}
