import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class ProjectRestorationTests: XCTestCase {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    var project: URL { root.appendingPathComponent("Project", isDirectory: true) }
    var link: URL { root.appendingPathComponent("Link", isDirectory: true) }

    func testRebuiltDevelopmentAppRequiresExplicitConnectionTest() throws {
        let original = Data([1])
        XCTAssertThrowsError(try ProviderKeys.checkRestore(build: nil, saved: nil))
        XCTAssertThrowsError(try ProviderKeys.checkRestore(build: Data(), saved: Data()))
        try ProviderKeys.checkRestore(build: original, saved: original)
        XCTAssertThrowsError(try ProviderKeys.checkRestore(build: original, saved: nil))
        XCTAssertThrowsError(try ProviderKeys.checkRestore(build: Data([2]), saved: original))
    }

    func testPersistentAccessSurvivesSwitchingBuildsButNeverTransfersToAnotherItem() throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let slot = "openai-test"
        let original = Data([1])
        let update = Data([2])
        let pointer = "desktop.keyItem." + slot
        let generation = UUID().uuidString
        defaults.set(generation, forKey: pointer)
        defaults.set(original, forKey: "desktop.keyBuild." + slot)
        ProviderKeys.confirm(slot, defaults: defaults, build: update)
        XCTAssertEqual(defaults.data(forKey: "desktop.keyBuild." + slot), original)
        XCTAssertTrue(ProviderKeys.canRestore(slot, defaults: defaults, build: original))
        XCTAssertTrue(ProviderKeys.canRestore(slot, defaults: defaults, build: update))
        XCTAssertFalse(ProviderKeys.canRestore(slot, defaults: defaults, build: Data([3])))
        XCTAssertFalse(ProviderKeys.canRestore("openai", defaults: defaults, build: update))
        defaults.set(UUID().uuidString, forKey: pointer)
        XCTAssertFalse(ProviderKeys.canRestore(slot, defaults: defaults, build: update))
        defaults.set(generation, forKey: pointer)
        ProviderKeys.disableRestore(slot, defaults: defaults, build: update)
        XCTAssertFalse(ProviderKeys.canRestore(slot, defaults: defaults, build: update))
        XCTAssertTrue(ProviderKeys.canRestore(slot, defaults: defaults, build: original))
    }

    func testRebuildHistoryIsBoundedAndDisablingOriginalLeavesUpdatesAlone() throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let slot = "openai"
        for id: UInt8 in 1...9 {
            ProviderKeys.confirm(slot, defaults: defaults, build: Data([id]))
        }
        XCTAssertFalse(ProviderKeys.canRestore(slot, defaults: defaults, build: Data([2])))
        XCTAssertTrue(ProviderKeys.canRestore(slot, defaults: defaults, build: Data([1])))
        ProviderKeys.disableRestore(slot, defaults: defaults, build: Data([1]))
        XCTAssertFalse(ProviderKeys.canRestore(slot, defaults: defaults, build: Data([1])))
        XCTAssertTrue(ProviderKeys.canRestore(slot, defaults: defaults, build: Data([9])))
        XCTAssertFalse(ProviderKeys.canRestore(slot, defaults: defaults, build: nil))
    }

    func testReplacingAKeyChangesTheItemAndRetiresOnlyThePreviousGeneration() throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let slot = "openai-test"
        let marker = "desktop.keyBuild." + slot
        defaults.set("model", forKey: "desktop.model." + slot)
        defaults.set(Data([1]), forKey: marker)
        ProviderKeys.confirm(slot, defaults: defaults, build: Data([3]))
        var keys: Set<String> = [slot, "openai"]
        try ProviderKeys.replace(slot, defaults: defaults, add: { account in
            XCTAssertNotEqual(account, slot)
            XCTAssertTrue(keys.insert(account).inserted)
        }, delete: { account in
            XCTAssertEqual(keys.count, 3)
            XCTAssertEqual(account, slot)
            XCTAssertNotEqual(try ProviderKeys.item(slot, defaults: defaults), slot)
            keys.remove(account)
        })
        let current = try ProviderKeys.item(slot, defaults: defaults)
        XCTAssertEqual(keys, [current, "openai"])
        XCTAssertNil(defaults.data(forKey: marker))
        XCTAssertNil(defaults.dictionary(forKey: "desktop.keyOtherBuilds." + slot))

        defaults.set(Data([2]), forKey: marker)
        ProviderKeys.confirm(slot, defaults: defaults, build: Data([3]))
        XCTAssertThrowsError(try ProviderKeys.replace(slot, defaults: defaults, add: { _ in
            throw CancellationError()
        }, delete: { _ in XCTFail("Must preserve the current item on failure") }))
        XCTAssertThrowsError(try ProviderKeys.replace(slot, defaults: defaults, add: { keys.insert($0) }, delete: {
            if $0 == current { throw CancellationError() }
            keys.remove($0)
        }))
        XCTAssertEqual(try ProviderKeys.item(slot, defaults: defaults), current)
        XCTAssertEqual(defaults.data(forKey: marker), Data([2]))
        XCTAssertTrue(ProviderKeys.canRestore(slot, defaults: defaults, build: Data([3])))
        XCTAssertEqual(keys, [current, "openai"])
        defaults.set("bad", forKey: "desktop.keyItem." + slot)
        XCTAssertThrowsError(try ProviderKeys.item(slot, defaults: defaults))
    }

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
        while model.connecting || model.organizing {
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
            let scope = ConversationSearchScope(model, query: "", filters: .init(archive: true))
            model.openSearchResult(try XCTUnwrap(scope.results().first))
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
        for index in 1...35 {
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
            XCTAssertEqual(tabs.items.map(\.title), ["kept.md"])
            XCTAssertEqual(tabs.active.title, "kept.md")
            XCTAssertEqual(tabs.savedTabs(root: project).filter { $0.kind == "file" }.count, 1)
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
        tabs.newBrowser()
        tabs.show(.files(nil))
        tabs.show(.app)
        tabs.show(.changes)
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

extension ProjectRestorationTests {
    #if canImport(SwiftTerm)
    @MainActor
    func testMovingChatEndsItsShellButKeepsTheAttachedSnapshot() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        model.useProject(project, movingChat: false)
        try await waitForProject(model)
        model.runCommand(.terminal)
        let session = try XCTUnwrap(model.tabs.activeTerminal)
        session.start(executable: "/bin/sh")
        let pin = try XCTUnwrap(Annotation.terminal(tabID: model.tabs.active.id, title: session.title,
                                                    selection: true, text: "status=ok"))
        model.attach(pin)
        model.moveToChats()
        try await waitForProject(model)
        XCTAssertFalse(model.hasProject)
        XCTAssertTrue(session.stopped)
        XCTAssertTrue(model.tabs.items.isEmpty)
        XCTAssertEqual(model.annotations.first?.text, pin.text)
        XCTAssertFalse(DesktopCommand.terminalScreen.info(model).enabled)
        await model.workspace?.close()
    }
    #endif

    @MainActor
    func testExplicitMoveKeepsTitleAndDoesNotResumeDestinationDraft() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        model.useProject(project, movingChat: false)
        try await waitForProject(model)
        let other = try XCTUnwrap(model.sessionID)
        model.draft = "Existing project draft"
        model.newChat()
        try await waitForProject(model)
        XCTAssertTrue(model.pristine)
        model.useProject(project, movingChat: true, showFiles: true)
        try await waitForProject(model)
        XCTAssertNotEqual(model.sessionID, other)
        XCTAssertTrue(model.draft.isEmpty)
        XCTAssertEqual(model.tabs.items.count, 1)
        XCTAssertEqual(model.layout, .split)
        XCTAssertEqual(model.draftStatus(other).text, "Existing project draft")

        let id = try XCTUnwrap(model.sessionID)
        model.draft = "Compare two trail maps"
        let server = try XCTUnwrap(model.workspace)
        try await server.rename(id, title: "Map comparison")
        model.sessions = try await server.sessions()
        XCTAssertEqual(model.title, "Map comparison")
        model.moveToChats()
        try await waitForProject(model)
        XCTAssertFalse(model.hasProject)
        XCTAssertTrue(model.tabs.items.isEmpty)
        XCTAssertEqual(model.title, "Map comparison")
        XCTAssertEqual(model.draft, "Compare two trail maps")
        model.moveConversation(to: project)
        try await waitForProject(model)
        XCTAssertEqual(model.title, "Map comparison")
        XCTAssertEqual(model.draftStatus(other).text, "Existing project draft")
        XCTAssertFalse(model.review.enabled)
        await model.workspace?.close()
        model.tabs.shutDown()
    }

    @MainActor
    func testDraftLabelsAndMovedRequestDetails() {
        var draft = ComposerDraft(text: " \n  First line   \nSecond line", annotations: [], options: ComposerOptions(),
                                  suggestActions: false, includePrevious: true)
        XCTAssertEqual(draft.sidebarTitle, "First line")
        let file = Annotation(tabID: UUID(), file: project.appendingPathComponent("site.css"), path: "site.css")
        draft = ComposerDraft(text: "", annotations: [file], options: ComposerOptions(),
                              suggestActions: false, includePrevious: true)
        XCTAssertEqual(draft.sidebarTitle, "site.css")
        let text = "Check the page\n\nhttp://localhost · Web <main> in 727 × 737 · CSS px.\nNote: Check spacing."
        XCTAssertEqual(UserMessage.summary(text, offline: false), "Check the page\n\nCheck spacing.")
        XCTAssertNil(UserMessage.summary("Plain question", offline: false))
    }

    @MainActor
    func testStandaloneDraftMovesToProjectsAndBackWithoutLosingBrowser() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        model.newChat()
        try await waitForProject(model)
        XCTAssertFalse(model.hasProject)
        XCTAssertTrue(model.localDraft)
        XCTAssertTrue(model.tabs.items.isEmpty)
        let chat = try XCTUnwrap(model.sessionID)
        model.newChat()
        try await waitForProject(model)
        XCTAssertEqual(model.sessionID, chat)
        model.newBrowser()
        let tab = model.tabs.active.id
        model.annotations = [Annotation(tabID: tab, control: "Heading")]
        model.draft = "Plan a home page"
        model.setGoal("Improve readability")
        model.options.plan = true
        let second = root.appendingPathComponent("Second", isDirectory: true)
        try FileManager.default.createDirectory(at: second, withIntermediateDirectories: false)
        for folder in [project, second, try XCTUnwrap(model.chatsURL)] {
            let from = try XCTUnwrap(model.root)
            let original = try XCTUnwrap(model.sessionID)
            model.moveConversation(to: folder)
            try await waitForProject(model)
            XCTAssertEqual(model.root, Workspace.projectRoot(folder))
            XCTAssertEqual(model.draft, "Plan a home page")
            XCTAssertEqual(model.options, ComposerOptions(goal: "Improve readability", plan: true))
            XCTAssertEqual(model.tabs.active.id, tab)
            XCTAssertEqual(model.annotations.map(\.tabID), [tab])
            XCTAssertEqual(model.projects[from.path]?.relocated?.contains(original), true)
        }
        XCTAssertFalse(model.hasProject)
        XCTAssertEqual(model.layout, .split)
        await model.workspace?.close()
        model.tabs.shutDown()
    }

    @MainActor
    func testMovedMessagesSurviveRelaunchAndProjectSwitchRetainsDraft() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let state = root.appendingPathComponent("state")
        let binary = URL(fileURLWithPath: path)
        let model = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        model.openProject(project, offline: true)
        try await waitForProject(model)
        model.draft = "Remember the teal banner"
        model.send()
        let deadline = ContinuousClock.now + .seconds(12)
        while model.transcript.messages.count < 2 || model.sending {
            guard ContinuousClock.now < deadline else { throw ClientError("No offline response") }
            try await Task.sleep(for: .milliseconds(50))
        }
        model.draft = "Finish later"
        let id = try XCTUnwrap(model.sessionID)
        model.newChat()
        try await waitForProject(model)
        XCTAssertTrue(model.draft.isEmpty)
        model.openHistory(project, id: id)
        try await waitForProject(model)
        XCTAssertEqual(model.draft, "Finish later")
        model.draft = ""
        model.moveToChats()
        try await waitForProject(model)
        XCTAssertEqual(model.previous.first?.lines.first?.text, "Remember the teal banner")
        let moved = try XCTUnwrap(model.sessionID)
        let target = try XCTUnwrap(model.root)
        await model.workspace?.close()
        let resumed = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        resumed.openHistory(target, id: moved)
        try await waitForProject(resumed)
        XCTAssertFalse(resumed.hasProject)
        XCTAssertEqual(resumed.previous.first?.lines.count, 2)
        XCTAssertTrue(resumed.previous.first?.lines.last?.text.contains("teal banner") == true)
        await resumed.workspace?.close()
    }
}

extension ProjectRestorationTests {
    @MainActor
    func testEarlierQuotesAreLocalEditableAndDoNotReplaceAnOversizedDraft() {
        let model = DesktopModel()
        let line = EarlierChat.Line(user: true, text: "First choice\nKeep this")
        func history(_ count: Int) -> [EarlierChat] {
            [EarlierChat(id: "one", path: "A", name: "One", title: "Test", pending: 0,
                         lines: Array(repeating: line, count: count))]
        }
        XCTAssertFalse(EarlierChat.hasOmissions(history(8)))
        XCTAssertTrue(EarlierChat.hasOmissions(history(9)))
        model.draft = "Continue"
        model.quoteEarlier(line)
        XCTAssertEqual(model.draft, "Continue\n\n> First choice\n> Keep this\n\n")
        model.draft = String(repeating: "a", count: 4095)
        model.quoteEarlier(line)
        XCTAssertEqual(model.draft.utf8.count, 4095)
        XCTAssertNotNil(model.error)
    }

    func testEarlierContextIsBoundedAndOnlyItsExactEchoIsCollapsed() {
        let line = EarlierChat.Line(user: true, text: String(repeating: "åb", count: 900))
        let chat = EarlierChat(id: "one", path: "A", name: "One", title: "Test", pending: 0, lines: [line])
        let earlier = [chat]
        XCTAssertTrue(EarlierChat.hasOmissions(earlier))
        let excerpt = EarlierChat.excerpt(earlier)
        XCTAssertLessThanOrEqual(excerpt.utf8.count, 1800)
        XCTAssertFalse(excerpt.contains("\u{FFFD}"))
        let prompt = "Continue" + EarlierChat.marker + excerpt
        XCTAssertEqual(EarlierChat.visibleText(prompt, prior: earlier), "Continue")
        XCTAssertEqual(EarlierChat.visibleText(prompt, prior: []), prompt)
        XCTAssertEqual(EarlierChat.visibleText(prompt + "?", prior: earlier), prompt + "?")
    }

    func testMovedFileNoteIsAnExcerptWithoutADestinationFileBinding() {
        let file = project.appendingPathComponent("hero.css")
        var note = Annotation(tabID: UUID(), file: file, path: "hero.css", lines: 1...1, excerpt: "color: teal")
        note.note = "Match this color"
        let carried = note.leavingProject()
        XCTAssertNil(carried.file)
        XCTAssertNil(carried.lines)
        XCTAssertEqual(carried.note, note.note)
        XCTAssertTrue(carried.text.contains("color: teal"))
        XCTAssertFalse(carried.text.contains(project.path))
        XCTAssertEqual(carried.leavingProject().context, carried.context)
    }

    @MainActor
    func testProjectPreviewIsOptInAndDropsPathsAndCredentials() async throws {
        let url = try XCTUnwrap(URL(string: "http://localhost:4567/test?q=private#fragment"))
        XCTAssertEqual(RecentSites.origin(url), "http://localhost:4567")
        XCTAssertNil(RecentSites.origin(try XCTUnwrap(URL(string: "https://user:pass@example.org"))))
    }
}

extension ProjectRestorationTests {
    @MainActor
    func testMissingKeyRecoveryUsesDestinationProfileAndClearsOnCancel() async throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        model.setupProvider(for: project, recovery: ("openai-chat-check", "Missing key"))
        XCTAssertTrue(model.settingUpProject)
        XCTAssertEqual(model.preferredProvider, .openai)
        XCTAssertEqual(model.connectionName(for: .openai), "chat-check")
        XCTAssertEqual(model.connectionName(for: .anthropic), "")
        model.finishSetup()
        XCTAssertNil(model.connectionRecovery)
        XCTAssertNil(model.error)
        XCTAssertEqual(model.connectionName(for: .openai), "")
    }

    func testPlanAndGoalRequireARequestAndKeepTheFullInstructionsAvailable() {
        let options = ComposerOptions(goal: "Plan a book swap", plan: true)
        XCTAssertEqual(options.applying(to: "  "), "  ")
        let message = options.applying(to: "How do I start?")
        XCTAssertTrue(message.contains("Conversation goal: Plan a book swap"))
        XCTAssertTrue(message.contains("step-by-step plan"))
        XCTAssertEqual(ComposerOptions.caption(message + "\n" + DesktopAction.instructions),
                       "How do I start?\n\nConversation goal: Plan a book swap\n\nPlan requested")
        XCTAssertNil(ComposerOptions.caption("My plan is ready."))
    }

    @MainActor
    func testStandaloneImportIsolatesFailuresAndPreservesReadyFiles() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        model.newChat()
        try await waitForProject(model)
        let file = project.appendingPathComponent("brief.txt")
        let content = "Read https://example.com and summarize it"
        try Data(content.utf8).write(to: file)
        let symbolic = project.appendingPathComponent("indirect.txt")
        try FileManager.default.createSymbolicLink(at: symbolic, withDestinationURL: file)
        let secret = project.appendingPathComponent(".env")
        let binary = project.appendingPathComponent("binary")
        let big = project.appendingPathComponent("large")
        try Data("test".utf8).write(to: secret)
        try Data([0, 1]).write(to: binary)
        try Data(repeating: 65, count: 4097).write(to: big)
        func stage(_ urls: [URL]) async throws {
            XCTAssertTrue(model.prepareFiles(urls))
            let request = try XCTUnwrap(model.fileImport)
            XCTAssertTrue(model.hasUnresolvedFiles)
            await model.importFiles(request)
            XCTAssertNil(model.fileImport)
        }
        let broken = project.appendingPathComponent("broken.docx")
        try Data("invalid".utf8).write(to: broken)
        try await stage([symbolic, project, secret, binary, file, broken, file])
        XCTAssertEqual(model.annotations.count, 1)
        XCTAssertEqual(model.tabs.pendingFiles.count, 5)
        let failed = try XCTUnwrap(model.tabs.pendingFiles.last)
        XCTAssertEqual(failed.url, broken)
        XCTAssertTrue(failed.issue?.contains("Office document") == true)
        XCTAssertFalse(failed.issue?.contains("ZIP") == true)
        XCTAssertTrue(model.hasUnresolvedFiles)
        model.tabs.pendingFiles = []
        model.annotations = []
        try await stage([big])
        let originalChat = try XCTUnwrap(model.activeChat)
        let section = try XCTUnwrap(model.tabs.pendingFiles.first?.snapshot)
        XCTAssertTrue(section.needsSelection)
        XCTAssertEqual(section.options.map(\.text).joined(), String(repeating: "A", count: 4097))
        XCTAssertEqual(section.options.count, 2)
        XCTAssertTrue(model.annotations.isEmpty)
        model.tabs.pendingFiles = []
        model.draft = String(repeating: "a", count: 4090)
        try await stage([file])
        XCTAssertTrue(model.hasUnresolvedFiles)
        XCTAssertTrue(model.annotations.isEmpty)
        model.tabs.pendingFiles = []
        model.tabs.close(model.tabs.active)
        model.draft = ""
        try await stage([file])
        XCTAssertFalse(model.hasUnresolvedFiles)
        XCTAssertEqual(model.message, "Attached file: brief.txt\n" + content + "\n[End of attachment]")
        XCTAssertNil(DesktopAction.requestedPage(in: model.message))
        XCTAssertTrue(model.tabs.items.isEmpty)
        let chats = try XCTUnwrap(model.chatsURL)
        let original = try XCTUnwrap(model.sessionID)
        model.useProject(project, movingChat: false)
        try await waitForProject(model)
        XCTAssertTrue(model.annotations.isEmpty)
        XCTAssertNotEqual(model.projects[chats.path]?.relocated?.contains(original), true)
        model.openHistory(chats, id: original)
        try await waitForProject(model)
        XCTAssertEqual(model.message, "Attached file: brief.txt\n" + content + "\n[End of attachment]")
        model.useProject(project, movingChat: true)
        try await waitForProject(model)
        XCTAssertTrue(model.attachFiles([file], openTabs: false))
        XCTAssertEqual(model.annotations.last?.context, "Project file: brief.txt")
        XCTAssertThrowsError(try model.commitImport([section], for: originalChat))
        let external = root.appendingPathComponent("external.txt")
        try Data("Outside".utf8).write(to: external)
        try await stage([file, external])
        XCTAssertFalse(model.hasUnresolvedFiles)
        XCTAssertEqual(model.annotations.filter { $0.file != nil }.count, 1)
        XCTAssertTrue(model.message.contains("Attached file: external.txt\nOutside"))
        XCTAssertFalse(model.message.contains(root.path))
        XCTAssertTrue(model.tabs.items.isEmpty)
        await model.workspace?.close()
        model.tabs.shutDown()
    }

    @MainActor
    func testDeleteClearsActiveChatAndDraftAndCannotRestoreAfterRelaunch() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        model.openProject(project, offline: true)
        try await waitForProject(model)
        let url = try XCTUnwrap(model.root)
        let id = try XCTUnwrap(model.sessionID)
        model.setGoal("Test the draft")
        model.options.plan = true
        model.draft = "Existing draft"
        XCTAssertTrue(model.checkpointDrafts())
        model.saveTabs()
        let tab = model.tabKey(id, project: url.path, connection: "offline")
        model.deleteConversation(.init(url: url, id: id, connection: "offline"))
        try await waitForProject(model)
        XCTAssertNotEqual(model.sessionID, id)
        XCTAssertEqual(model.options, ComposerOptions())
        XCTAssertNil(defaults.string(forKey: tab + ".goal"))
        XCTAssertNil(UserDefaults.standard.data(forKey: tab))
        XCTAssertNil(model.composerDraft(id, in: url, connection: "offline"))
        XCTAssertFalse(model.sessions.contains { $0.id == id })
        let server = try XCTUnwrap(model.workspace)
        let catalog = try await server.sessions()
        XCTAssertFalse(catalog.contains { $0.id == id })
        await server.close()
        model.tabs.shutDown()
        let restored = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                    historyDefaults: defaults)
        restored.openProject(project, offline: true)
        try await waitForProject(restored)
        XCTAssertFalse(restored.projects[url.path]?.rows.contains { $0.id == id } == true)
        XCTAssertNil(restored.composerDraft(id, in: url, connection: "offline"))
        XCTAssertNotEqual(restored.sessionID, id)
        await restored.workspace?.close()
        restored.tabs.shutDown()
    }
}

extension ProjectRestorationTests {
    @MainActor
    func testBackgroundMoveAndLocalSearchWithIdenticalIDsAcrossProjects() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else { throw XCTSkip("No server") }
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let state = root.appendingPathComponent("state")
        let binary = URL(fileURLWithPath: path)
        let model = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        let second = root.appendingPathComponent("Second", isDirectory: true)
        try FileManager.default.createDirectory(at: second, withIntermediateDirectories: false)
        let id = UUID().uuidString
        model.openProject(project, offline: true, requested: id)
        try await waitForProject(model)
        let origin = try XCTUnwrap(model.root)
        model.draft = "This is the first sentence. Find the saffron pattern."
        model.send()
        let deadline = ContinuousClock.now + .seconds(12)
        while model.transcript.messages.count < 2 || model.sending {
            guard ContinuousClock.now < deadline else { throw ClientError("No offline response") }
            try await Task.sleep(for: .milliseconds(50))
        }
        model.draft = "unpublished note"
        model.options.plan = true
        model.openProject(second, offline: true, requested: id)
        try await waitForProject(model)
        let active = try XCTUnwrap(model.root)
        model.draft = "unchanged"
        let source = SidebarChat(url: origin, id: id, connection: "offline")
        model.rename(source, to: "Better title")
        XCTAssertEqual(model.projects[origin.path]?.rows.first?.name, "Better title")
        let scope = ConversationSearchScope(model, query: "saffron", filters: .init())
        XCTAssertTrue(scope.candidates.contains { $0.id == source })
        let match = try await model.searchMessages(source, term: scope.term)
        let hit = try XCTUnwrap(match)
        let results = scope.results(messages: [source: hit])
        XCTAssertEqual(results.map(\.id), [source])
        XCTAssertNotNil(model.draftMatch(id, term: "unpublished", project: origin))
        let drafts = ConversationSearchScope(model, query: "unpublished", filters: .init(field: .drafts))
        XCTAssertEqual(drafts.results().map(\.id), [source])
        XCTAssertFalse(drafts.searchesMessages)
        let titles = ConversationSearchScope(model, query: "better", filters: .init(field: .titles))
        XCTAssertEqual(titles.results().map(\.id), [source])
        XCTAssertFalse(titles.searchesMessages)
        let onlyActive = ConversationSearchScope(model, query: "saffron", filters: .init(project: active))
        XCTAssertTrue(onlyActive.candidates.allSatisfy { $0.id.url == active })
        XCTAssertTrue(onlyActive.results(messages: [source: hit]).isEmpty)
        model.openSearchResult(try XCTUnwrap(results.first))
        try await waitForProject(model)
        XCTAssertEqual(model.root, origin)
        XCTAssertEqual(model.messageLocation?.sequence, hit.sequence)
        XCTAssertEqual(model.sessions.first?.title, "Better title")
        model.openHistory(active, id: id)
        try await waitForProject(model)
        model.moveBackground(source, to: active)
        try await waitForProject(model)
        XCTAssertEqual(model.root, active)
        XCTAssertEqual(model.sessionID, id)
        XCTAssertEqual(model.draft, "unchanged")
        XCTAssertEqual(model.projects[origin.path]?.relocated, [id])
        let moved = try XCTUnwrap(model.projects[active.path]?.rows.first(where: { $0.id != id }))
        XCTAssertEqual(moved.name, "Better title")
        XCTAssertTrue(model.prepareToQuit { _ in .alertFirstButtonReturn })
        await model.workspace?.close()
        let resumed = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        resumed.resumeLastConversation()
        try await waitForProject(resumed)
        XCTAssertEqual(resumed.sessionID, id)
        XCTAssertEqual(resumed.draft, "unchanged")
        XCTAssertEqual(resumed.draftStatus(moved.id).text, "unpublished note")
        let movedChat = SidebarChat(url: active, id: moved.id, connection: "offline")
        let earlier = try await resumed.searchMessages(movedChat, term: "saffron")
        XCTAssertEqual(earlier?.sequence, -2)
        resumed.openHistory(active, id: moved.id)
        try await waitForProject(resumed)
        XCTAssertEqual(resumed.title, "Better title")
        XCTAssertEqual(resumed.previous.first?.lines.count, 2)
        XCTAssertEqual(resumed.draft, "unpublished note")
        XCTAssertTrue(resumed.options.plan)
        XCTAssertTrue(resumed.transcript.messages.isEmpty)
        XCTAssertFalse(resumed.review.enabled)
        resumed.openHistory(active, id: id)
        try await waitForProject(resumed)
        resumed.deleteConversation(.init(url: active, id: moved.id, connection: "offline"))
        try await waitForProject(resumed)
        XCTAssertEqual(resumed.sessionID, id)
        XCTAssertEqual(resumed.draft, "unchanged")
        XCTAssertTrue(try resumed.earlierChats(moved.id).isEmpty)
        XCTAssertNil(resumed.composerDraft(moved.id, in: active, connection: "offline"))
        let server = try XCTUnwrap(resumed.workspace)
        let remaining = try await server.sessions()
        XCTAssertTrue(remaining.contains { $0.id == id })
        XCTAssertFalse(remaining.contains { $0.id == moved.id })
        do {
            _ = try await StoredMessages.read(binary: binary, sessions: state, project: origin,
                                              connection: "offline", id: id, after: 0)
            XCTFail("The original transcript survived deletion")
        } catch is ClientError {}
        await resumed.workspace?.close()
    }

    @MainActor
    func testRelaunchRestoresStandaloneAttachmentWithoutSubmittingIt() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else { throw XCTSkip("No server") }
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let state = root.appendingPathComponent("state")
        let binary = URL(fileURLWithPath: path)
        let model = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        model.newChat()
        try await waitForProject(model)
        model.draft = "Unsent"
        model.setGoal("Finish this")
        model.options.plan = true
        let attachment = Annotation(tabID: UUID(), image: "sample", label: "Local image")
        model.attach(attachment)
        XCTAssertTrue(model.prepareToQuit { _ in .alertFirstButtonReturn })
        let file = DraftArchive.location(sessions: state, defaults: defaults)
        let attributes = try FileManager.default.attributesOfItem(atPath: file.path)
        XCTAssertEqual(attributes[.posixPermissions] as? Int, 0o600)
        await model.workspace?.close()
        let resumed = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        resumed.resumeLastConversation()
        try await waitForProject(resumed)
        XCTAssertEqual(resumed.sessionID, model.sessionID)
        XCTAssertTrue(resumed.localDraft)
        XCTAssertEqual(resumed.options, model.options)
        XCTAssertEqual(resumed.annotations.first?.id, attachment.id)
        XCTAssertEqual(resumed.annotations.first?.image, "sample")
        XCTAssertEqual(resumed.message, model.message)
        XCTAssertTrue(resumed.transcript.messages.isEmpty)

        // Setup in another folder can leave an unusable default. Keep the
        // standalone draft local if that connection cannot be verified.
        defaults.set("unknown-provider", forKey: "desktop.defaultConnection")
        resumed.connectUnassignedDraft(in: try XCTUnwrap(resumed.root), id: try XCTUnwrap(resumed.sessionID))
        XCTAssertTrue(resumed.connecting)
        try await waitForProject(resumed)
        XCTAssertTrue(resumed.localDraft)
        XCTAssertFalse(resumed.showingProviders)
        XCTAssertEqual(resumed.sessionID, model.sessionID)
        XCTAssertEqual(resumed.message, model.message)
        XCTAssertTrue(resumed.transcript.messages.isEmpty)
        resumed.options.plan = false
        resumed.annotations = []
        resumed.draft = ""
        XCTAssertTrue(resumed.prepareToQuit { _ in .alertFirstButtonReturn })
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        await resumed.workspace?.close()
    }
}

extension ProjectRestorationTests {
    func testBackgroundChangesRemainWithOriginalConnectionWhileAwaitingOpen() throws {
        let session = try JSONDecoder().decode(Session.self, from: Data(#"{"session":"original","title":"Old"}"#.utf8))
        var history = ProjectHistory()
        history.connection = "openai-first"
        history.record([session], active: session.id, provider: "openai")
        let row = try XCTUnwrap(history.rows.first)
        history.setTitle("Edited", for: session.id)
        history.receive(row, as: "destination")
        history.connection = "openai-second"
        history.record([session], active: session.id, provider: "openai")
        XCTAssertEqual(history.rows.map(\.name), ["Old"])
        XCTAssertNil(history.pendingTitle(session.id, connection: "openai-second"))
        history = try JSONDecoder().decode(ProjectHistory.self, from: JSONEncoder().encode(history))
        history.connection = "openai-first"
        history.record([session], active: session.id, provider: "openai")
        XCTAssertEqual(history.rows.map(\.name), ["Old", "Edited"])
        XCTAssertTrue(history.isIncoming("destination"))
    }
}

extension ProjectRestorationTests {
    @MainActor
    func testBulkDeleteSkipsSelectedChatsWhenChoosingReplacement() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        model.openProject(project, offline: true)
        try await waitForProject(model)
        let keep = try XCTUnwrap(model.activeChat)
        model.draft = "Keep this draft"
        model.startInCurrentProject()
        try await waitForProject(model)
        let first = try XCTUnwrap(model.activeChat)
        model.draft = "First"
        model.startInCurrentProject()
        try await waitForProject(model)
        let second = try XCTUnwrap(model.activeChat)
        model.draft = "Second"
        model.deleteConversations([first, second])
        try await waitForProject(model)
        XCTAssertEqual(model.activeChat, keep)
        XCTAssertEqual(model.draft, "Keep this draft")
        let remaining = try await model.workspace?.sessions()
        let ids = try XCTUnwrap(remaining).map(\.id)
        XCTAssertTrue(ids.contains(keep.id))
        XCTAssertFalse(ids.contains(first.id))
        XCTAssertFalse(ids.contains(second.id))
        await model.workspace?.close()
        model.tabs.shutDown()
    }
}

extension ProjectRestorationTests {
    @MainActor
    func testBulkDeleteAfterRoundTripWithLostSidebarHistory() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else { throw XCTSkip("No server") }
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let state = root.appendingPathComponent("state")
        let binary = URL(fileURLWithPath: path)
        let model = DesktopModel(server: binary, sessionsDirectory: state, historyDefaults: defaults)
        let other = root.appendingPathComponent("Other", isDirectory: true)
        try FileManager.default.createDirectory(at: other, withIntermediateDirectories: false)
        model.openProject(project, offline: true)
        try await waitForProject(model)
        let first = try XCTUnwrap(model.activeChat)
        for folder in [other, project] {
            model.draft = "Test visit to " + folder.lastPathComponent
            model.send()
            let deadline = ContinuousClock.now + .seconds(12)
            while model.transcript.messages.count < 2 || model.sending {
                guard ContinuousClock.now < deadline else { throw ClientError("No offline response") }
                try await Task.sleep(for: .milliseconds(50))
            }
            model.moveConversation(to: folder)
            try await waitForProject(model)
        }
        let last = try XCTUnwrap(model.activeChat)
        let saved = try model.earlierChats(last.id)
        XCTAssertEqual(saved.count, 2)
        let middle = try XCTUnwrap(saved.last)
        model.projects[middle.path] = nil
        model.projects[first.url.path]?.relocated = nil
        let history = try XCTUnwrap(model.projects[first.url.path])
        let visits = try await model.deletionVisits(for: [last], in: history)
        XCTAssertFalse(visits.contains(first), "An unselected visible original must survive")
        let mismatch = EarlierChat(id: middle.id, path: middle.path, name: middle.name, title: middle.title,
                                   pending: 0, lines: [.init(user: true, text: "Not the same transcript")])
        try model.writeEarlier([saved[0], mismatch], to: last.id, connection: last.connection)
        do {
            _ = try await model.deletionVisits(for: [first, last], in: history)
            XCTFail("Unverified history must stop the batch")
        } catch is ClientError {}
        try model.writeEarlier(saved, to: last.id, connection: last.connection)
        model.deleteConversations([first, last])
        try await waitForProject(model)
        let ids = try await model.workspace?.sessions().map(\.id)
        XCTAssertFalse(try XCTUnwrap(ids).contains { $0 == first.id || $0 == last.id })
        XCTAssertTrue(try model.earlierChats(last.id).isEmpty)
        XCTAssertTrue(try model.earlierChats(middle.id).isEmpty)
        do {
            _ = try await StoredMessages.read(binary: binary, sessions: state, project: other,
                                              connection: "offline", id: middle.id, after: 0)
            XCTFail("Unlisted middle visit survived deletion")
        } catch is ClientError {}
        await model.workspace?.close()
        model.tabs.shutDown()
    }
}
