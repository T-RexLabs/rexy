import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class ProjectRestorationTests: XCTestCase {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    var project: URL { root.appendingPathComponent("Project", isDirectory: true) }
    var link: URL { root.appendingPathComponent("Link", isDirectory: true) }

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: project)
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: root)
    }

    @MainActor
    private func waitForProject(_ model: DesktopModel) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now + .seconds(12)
        while model.connecting {
            if clock.now >= deadline { throw ClientError("Opening the project timed out.") }
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertNil(model.error)
    }

    @MainActor
    func testSidebarOrderSurvivesReloadAndPinningWithoutRevivingRemovedProjects() async throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let alpha = root.appendingPathComponent("Alpha", isDirectory: true)
        let zulu = root.appendingPathComponent("Zulu", isDirectory: true)
        let legacy = [alpha.path: ProjectHistory(), zulu.path: ProjectHistory()]
        defaults.set(try JSONEncoder().encode(legacy), forKey: DesktopModel.historyKey)
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        XCTAssertEqual(model.recent, [alpha, zulu])
        model.recent = [zulu, alpha]
        model.projects[alpha.path]?.favorite = true
        let restored = DesktopModel(historyDefaults: defaults)
        defer { restored.tabs.shutDown() }
        XCTAssertEqual(restored.sortedProjects, [alpha, zulu])
        restored.projects[alpha.path]?.favorite = false
        XCTAssertEqual(restored.sortedProjects, [zulu, alpha])
        XCTAssertEqual(DesktopModel.restoreOrder([zulu.path, link.path, zulu.path], projects: legacy), [zulu, alpha])
    }

    @MainActor
    func testAutomaticOpenSkipsExcludedChatsButExplicitArchiveSelectionWorks() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let binary = URL(fileURLWithPath: path)
        let state = root.appendingPathComponent("state")
        let key = Workspace.projectRoot(project).path
        let visible = UUID().uuidString
        let archived = UUID().uuidString
        let seed = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        seed.openProject(project, offline: true, requested: visible)
        try await waitForProject(seed)
        seed.select(archived)
        try await waitForProject(seed)
        seed.projects[key]?.archived.insert(archived)
        await seed.workspace?.close()

        let model = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        model.openProject(link, offline: true)
        try await waitForProject(model)
        do {
            XCTAssertEqual(model.sessionID, visible)
            XCTAssertTrue(model.openFirstMatch("", archived: true))
            try await waitForProject(model)
            XCTAssertEqual(model.sessionID, archived)
            model.projects[key]?.hidden.insert(visible)
            model.openProject(project, offline: true)
            try await waitForProject(model)
            let fresh = try XCTUnwrap(model.sessionID)
            XCTAssertFalse([visible, archived].contains(fresh))
            XCTAssertEqual(model.projects[key]?.visible(search: "", archive: false).map(\.id), [fresh])
            XCTAssertTrue(model.transcript.messages.isEmpty)
        } catch {
            await model.workspace?.close()
            throw error
        }
        await model.workspace?.close()
    }

    @MainActor
    func testLinkAndRealPathShareTheLiveProject() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        try Data().write(to: project.appendingPathComponent("note.txt"))
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"))
        model.openProject(link, offline: true)
        try await waitForProject(model)
        let live = try XCTUnwrap(model.workspace)
        do {
            let first = try XCTUnwrap(model.sessionID)
            XCTAssertEqual(model.root, Workspace.projectRoot(project))
            model.openProject(project, offline: true, requested: first)
            try await waitForProject(model)
            XCTAssertTrue(model.workspace === live)
            XCTAssertTrue(model.attachFiles([link.appendingPathComponent("note.txt")]))
            let tab = model.tabs.active.id
            model.draft = "Keep this"
            let second = UUID().uuidString
            model.openHistory(link, id: second)
            try await waitForProject(model)
            XCTAssertEqual(model.sessionID, second)
            XCTAssertTrue(model.draft.isEmpty)
            model.openProject(link, offline: true, requested: first)
            try await waitForProject(model)
            XCTAssertTrue(model.workspace === live)
            XCTAssertEqual(model.tabs.active.id, tab)
            XCTAssertEqual(model.draft, "Keep this")
            XCTAssertEqual(model.annotations.map(\.context), ["Project file: note.txt"])
            XCTAssertEqual(model.recent.filter { $0 == model.root || $0 == link }.count, 1)
        } catch {
            await live.close()
            throw error
        }
        await live.close()
    }

    @MainActor
    func testLinkedHistoryPreservesPreferencesAndExistingTabSnapshots() async throws {
        _ = NSApplication.shared
        let model = DesktopModel()
        defer { model.tabs.shutDown() }
        let resolved = Workspace.projectRoot(project)
        let first = UUID().uuidString
        let second = UUID().uuidString
        let rows = try JSONDecoder().decode([Session].self, from: Data("""
        [{"session":"\(first)"},{"session":"\(second)"}]
        """.utf8))
        var old = ProjectHistory()
        old.record(rows, active: first, provider: "offline")
        old.pinned.insert(first)
        old.archived.insert(second)
        old.favorite = true
        var current = ProjectHistory()
        current.projectName = "Existing label"
        model.projects[link.path] = old
        model.projects[resolved.path] = current
        model.recent = [link, resolved]
        let defaults = UserDefaults.standard
        let oldFirst = model.tabKey(first, project: link.path, connection: "offline")
        let oldSecond = model.tabKey(second, project: link.path, connection: "offline")
        let newFirst = model.tabKey(first, project: resolved.path, connection: "offline")
        let newSecond = model.tabKey(second, project: resolved.path, connection: "offline")
        defer {
            for key in [oldFirst, oldSecond, newFirst, newSecond] { defaults.removeObject(forKey: key) }
        }
        let snapshot = try JSONEncoder().encode(model.tabs.savedTabs(root: link))
        defaults.set(snapshot, forKey: oldFirst)
        defaults.set(snapshot, forKey: oldSecond)
        model.tabs.show(.changes)
        let newer = try JSONEncoder().encode(model.tabs.savedTabs(root: resolved))
        defaults.set(newer, forKey: newSecond)

        model.adoptLinkedHistory(link, project: resolved)
        let merged = try XCTUnwrap(model.projects[resolved.path])
        XCTAssertEqual(model.recent, [resolved])
        XCTAssertNil(model.projects[link.path])
        XCTAssertTrue(merged.pinned.contains(first))
        XCTAssertTrue(merged.archived.contains(second))
        XCTAssertTrue(merged.favorite)
        XCTAssertEqual(merged.projectName, "Existing label")
        XCTAssertEqual(defaults.data(forKey: newFirst), snapshot)
        XCTAssertEqual(defaults.data(forKey: newSecond), newer)
    }

    @MainActor
    func testTabLimitKeepsSelectionAndOrderForLinkedProject() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        let restored = WorkspaceTabs()
        defer { tabs.shutDown(); restored.shutDown() }
        for index in 1...31 {
            let file = project.appendingPathComponent("part-\(index).md")
            try Data().write(to: file)
            tabs.show(.files(file))
            if tabs.items.count == 32 {
                XCTAssertEqual(tabs.savedTabs(root: link).last?.selected, true)
            }
        }
        let original = tabs.items.map(\.id)
        for index in [34, 31, 32, 5] {
            tabs.select(tabs.items[index])
            let saved = tabs.savedTabs(root: link)
            XCTAssertEqual(saved.count, 32)
            XCTAssertEqual(saved.filter(\.selected).count, 1)
            restored.restore(saved, root: project)
            XCTAssertEqual(restored.active.title, tabs.active.title)
            let last = tabs.items[max(31, index)]
            XCTAssertEqual(restored.items.map(\.title), tabs.items.prefix(31).map(\.title) + [last.title])
            XCTAssertEqual(tabs.items.map(\.id), original)
        }
    }

    func testSavedFileIsUnavailableWhenItsParentBecomesASymlink() throws {
        let files = FileManager.default
        let folder = Workspace.projectRoot(project).appendingPathComponent("styles", isDirectory: true)
        let file = folder.appendingPathComponent("hero.css")
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        try Data().write(to: file)
        XCTAssertTrue(WorkspaceReference.isAvailable(file))
        let outside = root.appendingPathComponent("moved", isDirectory: true)
        try files.moveItem(at: folder, to: outside)
        XCTAssertFalse(WorkspaceReference.isAvailable(file))
        try files.createSymbolicLink(at: folder, withDestinationURL: outside)
        XCTAssertFalse(WorkspaceReference.isAvailable(file))
    }

    @MainActor
    func testUnavailableFileSelectionFallsForwardThenBackWithoutBlankTabs() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let kept = project.appendingPathComponent("kept.md")
        let gone = project.appendingPathComponent("gone.md")
        let replaced = project.appendingPathComponent("replaced.md")
        let outside = root.appendingPathComponent("outside.md")
        for file in [kept, gone, replaced, outside] { try Data().write(to: file) }
        for file in [gone, kept, replaced] { tabs.show(.files(file)) }
        let lastMissing = tabs.savedTabs(root: link)
        tabs.show(.files(gone))
        let firstMissing = tabs.savedTabs(root: link)
        try FileManager.default.removeItem(at: gone)
        try FileManager.default.removeItem(at: replaced)
        try FileManager.default.createSymbolicLink(at: replaced, withDestinationURL: outside)
        for snapshot in [firstMissing, lastMissing] {
            tabs.restore(snapshot, root: project)
            XCTAssertEqual(tabs.items.map(\.title), ["Browser", "Files", "App Window", "Changes", "kept.md"])
            XCTAssertEqual(tabs.active.title, "kept.md")
            XCTAssertEqual(tabs.savedTabs(root: project).filter { $0.kind == "file" }.count, 2)
        }
        let ids = tabs.items.map(\.id)
        tabs.restore(lastMissing.filter { $0.value == "gone.md" }, root: project)
        XCTAssertEqual(tabs.items.map(\.id), ids)
        XCTAssertEqual(tabs.active.title, "kept.md")
    }

    @MainActor
    func testOnlyExplicitFilesPaneRestoresAndLegacyDuplicatesCoalesce() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let outside = root.appendingPathComponent("outside.md")
        try Data().write(to: outside)
        tabs.show(.files(outside))
        let snapshot = tabs.savedTabs(root: project)
        XCTAssertEqual(snapshot.filter { $0.kind == "file" }.count, 1)
        var duplicate = try XCTUnwrap(snapshot.first { $0.kind == "file" })
        duplicate.selected = true
        tabs.restore(snapshot + [duplicate], root: project)
        XCTAssertEqual(tabs.items.map(\.title), ["Browser", "Files", "App Window", "Changes"])
        XCTAssertEqual(tabs.active.title, "Files")
    }

    @MainActor
    func testSavedPathsResolveLinksAndExcludeOutsideFiles() async throws {
        let inside = link.appendingPathComponent("part.md")
        try Data().write(to: inside)
        XCTAssertEqual(SavedTab(WorkspaceTab(content: .files(inside)), root: project).value, "part.md")
        let outside = root.appendingPathComponent("private.txt")
        try Data().write(to: outside)
        let escape = project.appendingPathComponent("escape")
        try FileManager.default.createSymbolicLink(at: escape, withDestinationURL: outside)
        XCTAssertNil(SavedTab(WorkspaceTab(content: .files(escape)), root: link).value)
    }
}
