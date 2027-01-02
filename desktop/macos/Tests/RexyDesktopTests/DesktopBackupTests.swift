import Foundation
import RexyClient
import SQLite3
import XCTest
@testable import RexyDesktop

final class DesktopBackupTests: XCTestCase {
    private let files = FileManager.default
    private let suite = UUID().uuidString
    private var store: DesktopBackup!
    private var root: URL { store.root }
    private var defaults: UserDefaults { store.defaults }
    private var sessions: URL { root.appendingPathComponent("Sessions") }

    override func setUpWithError() throws {
        let directory = files.temporaryDirectory.appendingPathComponent(suite)
        store = DesktopBackup(root: directory, build: 4, defaults: try XCTUnwrap(UserDefaults(suiteName: suite)))
        try files.createDirectory(at: sessions, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        defaults.removePersistentDomain(forName: suite)
        try files.removeItem(at: root)
    }

    func testInterruptedRestoreIncludesDraftsMovesAndLibraryButLeavesCredentialsAndSettingsAlone() throws {
        let page = sessions.appendingPathComponent("Library/page.md")
        let move = root.appendingPathComponent("ConversationMoves/move.json")
        let config = root.appendingPathComponent("Providers/private")
        let draft = DraftArchive.location(sessions: sessions, defaults: defaults)
        for file in [page, move, config, draft] {
            try files.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        }
        let content = try JSONEncoder().encode(DraftArchive())
        try content.write(to: draft)
        try Data("first".utf8).write(to: page)
        try Data("{}".utf8).write(to: move)
        try Data("excluded".utf8).write(to: config)
        defaults.set("one", forKey: "desktop.tabs.chat")
        defaults.set("private", forKey: "desktop.keyBuild.openai")
        defaults.set(["openai": [Data([2])]], forKey: "desktop.keyOtherBuilds.openai")
        let copy = try store.create()
        let folder = store.backups.appendingPathComponent(copy.id.uuidString)
        XCTAssertFalse(files.fileExists(atPath: folder.appendingPathComponent("Providers").path))
        let preferences = try Data(contentsOf: folder.appendingPathComponent("Preferences.plist"))
        let values = try XCTUnwrap(PropertyListSerialization.propertyList(from: preferences, format: nil) as? [String: Any])
        XCTAssertNil(values["desktop.keyBuild.openai"])
        XCTAssertNil(values["desktop.keyOtherBuilds.openai"])
        try Data("new".utf8).write(to: page)
        try files.removeItem(at: draft)
        try files.removeItem(at: move)
        defaults.set("new", forKey: "desktop.keyBuild.openai")
        defaults.set("two", forKey: "desktop.tabs.chat")
        defaults.set(true, forKey: "desktop.knowledge.later")
        XCTAssertThrowsError(try store.restore(copy.id) { throw CancellationError() })
        let reopened = DesktopBackup(root: root, build: 4, defaults: defaults)
        XCTAssertTrue(reopened.requiresRecovery)
        XCTAssertThrowsError(try reopened.create())
        try reopened.finishRestore()
        XCTAssertFalse(reopened.requiresRecovery)
        XCTAssertEqual(try Data(contentsOf: draft), content)
        XCTAssertEqual(try String(contentsOf: page), "first")
        XCTAssertTrue(files.fileExists(atPath: move.path))
        XCTAssertEqual(try String(contentsOf: config), "excluded")
        XCTAssertEqual(defaults.string(forKey: "desktop.keyBuild.openai"), "new")
        XCTAssertEqual(defaults.string(forKey: "desktop.tabs.chat"), "one")
        XCTAssertNil(defaults.object(forKey: "desktop.knowledge.later"))
        let safety = try XCTUnwrap(store.records().first(where: { $0.safety }))
        try store.restore(safety.id)
        XCTAssertEqual(try String(contentsOf: page), "new")
        XCTAssertEqual(defaults.string(forKey: "desktop.tabs.chat"), "two")
        XCTAssertFalse(files.fileExists(atPath: move.path))
    }

    func testDamagedJournalCanBeReplacedWithoutLosingSafetyCopy() throws {
        let record = try store.create()
        XCTAssertThrowsError(try store.restore(record.id) { throw CancellationError() })
        try Data().write(to: root.appendingPathComponent("Restore.pending/Preferences.plist"))
        XCTAssertThrowsError(try store.finishRestore())
        XCTAssertTrue(store.interrupted)
        try store.restore(record.id)
        XCTAssertFalse(store.interrupted)
        XCTAssertEqual(try store.records().filter(\.safety).count, 1)
    }

    func testDamagedDataAndNewerBuildCannotReplaceLiveData() throws {
        let file = sessions.appendingPathComponent("note")
        try Data("original".utf8).write(to: file)
        let copy = try store.create()
        let older = DesktopBackup(root: root, build: 3, defaults: defaults)
        XCTAssertThrowsError(try older.restore(copy.id))
        defaults.set(4, forKey: "desktop.dataBuild")
        XCTAssertTrue(older.requiresRecovery)
        let folder = store.backups.appendingPathComponent(copy.id.uuidString)
        let note = folder.appendingPathComponent("Sessions/note")
        try Data("Finder".utf8).write(to: folder.appendingPathComponent("Sessions/.DS_Store"))
        try store.verify(copy.id)
        try Data().write(to: note)
        XCTAssertThrowsError(try store.restore(copy.id))
        try files.removeItem(at: note)
        try files.createSymbolicLink(at: note, withDestinationURL: file)
        XCTAssertThrowsError(try store.restore(copy.id))
        try Data().write(to: folder.appendingPathComponent("Manifest.json"))
        XCTAssertThrowsError(try store.verify(copy.id))
        XCTAssertEqual(try store.records().map(\.build), [0])
        XCTAssertFalse(store.interrupted)
        XCTAssertEqual(try String(contentsOf: file), "original")
    }

    func testWALAndCommandDatabasesAreVerifiedWithoutModifyingSnapshot() throws {
        let database = sessions.appendingPathComponent("workspace.sqlite3")
        var handle: OpaquePointer?
        XCTAssertEqual(sqlite3_open(database.path, &handle), SQLITE_OK)
        defer { sqlite3_close(handle) }
        let sql = "PRAGMA journal_mode=WAL; CREATE TABLE messages (id INTEGER); INSERT INTO messages VALUES (1)"
        XCTAssertEqual(sqlite3_exec(handle, sql, nil, nil, nil), SQLITE_OK)
        let record = try store.create()
        try store.verify(record.id)
        try store.verify(record.id)
        let broken = sessions.appendingPathComponent("workspace.sqlite3-commands")
        try Data("damaged".utf8).write(to: broken)
        XCTAssertThrowsError(try store.create())
        let safety = try store.create(safety: true)
        XCTAssertThrowsError(try store.restore(safety.id))
        XCTAssertFalse(store.interrupted)
    }

    func testMalformedProjectIndexCannotPassAsAnEmptyWorkspace() throws {
        let good = try store.create()
        defaults.set(Data("{".utf8), forKey: "desktop.projectIndex.v1")
        XCTAssertThrowsError(try DesktopBackup.projectIndex(defaults.object(forKey: "desktop.projectIndex.v1")))
        XCTAssertThrowsError(try store.create())
        try store.restore(good.id)
        XCTAssertNil(defaults.object(forKey: "desktop.projectIndex.v1"))
        let damaged = try XCTUnwrap(store.records().first(where: { $0.safety }))
        XCTAssertThrowsError(try store.verify(damaged.id))
    }

    func testRecoveredPredecessorHistoryReopensWithoutReplayingThePrompt() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let binary = environment["REXY_TEST_SERVER"] else { throw XCTSkip("Set REXY_TEST_SERVER") }
        let project = root.appendingPathComponent("Project")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        let session = UUID().uuidString
        let prompt = try Prompt("backup marker")
        let predecessor = environment["REXY_PREVIOUS_TEST_SERVER"] ?? binary
        let first = try await Workspace.connect(binary: URL(fileURLWithPath: predecessor), root: project,
                                                state: sessions, offline: true)
        try await first.open(session)
        try await first.send(prompt, to: session)
        var history = Transcript()
        for _ in 0..<100 {
            history.receive(try await first.events(session, after: history.cursor))
            if history.messages.contains(where: { $0.kind == "assistant" }) { break }
            try await Task.sleep(for: .milliseconds(50))
        }
        await first.close()
        XCTAssertTrue(history.messages.contains { $0.kind == "assistant" })
        let copy = try store.create()
        try files.moveItem(at: sessions, to: root.appendingPathComponent("Aside"))
        try store.restore(copy.id)
        let current = try await Workspace.connect(binary: URL(fileURLWithPath: binary), root: project,
                                                  state: sessions, offline: true)
        try await current.open(session)
        var restored = Transcript()
        restored.receive(try await current.events(session, after: 0))
        await current.close()
        XCTAssertEqual(restored.messages.map(\.messageId), history.messages.map(\.messageId))
        XCTAssertEqual(restored.messages.map(\.text), history.messages.map(\.text))
    }

    func testAnotherInstanceCannotStartDuringRecovery() throws {
        let lock = try DesktopDataLock(root: root)
        try withExtendedLifetime(lock) { XCTAssertThrowsError(try DesktopDataLock(root: root)) }
    }

    func testTrustRequiresConfirmationForThisSlotAndAccount() throws {
        let build = Data([1])
        let slot = "openai-test"
        let key = "desktop.keyBuild." + slot
        XCTAssertThrowsError(try ProviderKeys.checkRestore(build: build, saved: defaults.data(forKey: key)))
        ProviderKeys.confirm(slot, defaults: defaults, build: build)
        try ProviderKeys.checkRestore(build: build, saved: defaults.data(forKey: key))
        XCTAssertNil(defaults.data(forKey: "desktop.keyBuild.openai"))
        XCTAssertThrowsError(try ProviderKeys.checkRestore(build: Data([2]), saved: defaults.data(forKey: key)))
        XCTAssertEqual(defaults.data(forKey: key), build)
        try DesktopAccount.requireSame("one", as: "one")
        try DesktopAccount.requireSame("one", as: nil, firstSignIn: true)
        XCTAssertThrowsError(try DesktopAccount.requireSame("one", as: nil))
        XCTAssertThrowsError(try DesktopAccount.requireSame(nil, as: nil, firstSignIn: true))
        XCTAssertThrowsError(try DesktopAccount.requireSame("two", as: "one", firstSignIn: true))
        XCTAssertThrowsError(try DesktopAccount.requireSame(nil, as: nil))
        XCTAssertThrowsError(try DesktopAccount.requireSame("two", as: "one"))
    }
}
