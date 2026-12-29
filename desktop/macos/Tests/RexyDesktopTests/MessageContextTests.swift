import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class MessageContextTests: XCTestCase {
    @MainActor
    private func withProject(_ check: (DesktopModel, URL) throws -> Void) async throws {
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
            try check(model, Workspace.projectRoot(project))
        } catch {
            await model.workspace?.close()
            throw error
        }
        await model.workspace?.close()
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
            model.runCommand(.reviewContext)
            XCTAssertTrue(model.review.showingDraft)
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
