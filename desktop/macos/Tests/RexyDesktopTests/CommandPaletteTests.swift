import AppKit
import SwiftUI
import XCTest
@testable import RexyDesktop

final class CommandPaletteTests: XCTestCase {
    func testListNavigationLeavesTypingAndOtherShortcutsAlone() {
        XCTAssertEqual(ListNavigation.action("p", modifiers: .control), .upArrow)
        XCTAssertEqual(ListNavigation.action("n", modifiers: .control), .downArrow)
        XCTAssertEqual(ListNavigation.action(.return, modifiers: []), .return)
        XCTAssertEqual(ListNavigation.action(.downArrow, modifiers: .numericPad), .downArrow)
        XCTAssertNil(ListNavigation.action("n", modifiers: []))
        XCTAssertNil(ListNavigation.action("p", modifiers: [.control, .shift]))
        XCTAssertNil(ListNavigation.action("n", modifiers: .command))
    }

    @MainActor
    func testPaletteFiltersUnavailableCommandsAndMatchesIntent() throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        let ids = PaletteRow.rows(model, query: "").map(\.id)
        XCTAssertEqual(ids.count, Set(ids).count)
        XCTAssertEqual(ids.first, .openProject)
        XCTAssertTrue(Set(ids).isDisjoint(with: [.palette, .changes, .files, .projectNotes, .openFile, .find, .reopen,
                                                 .annotate, .pause, .resume, .retry]))
        XCTAssertEqual(PaletteRow.rows(model, query: "  brws ").first?.id, .browser)
        XCTAssertEqual(PaletteRow.rows(model, query: "open WEB").first?.id, .browser)
        XCTAssertTrue(PaletteRow.rows(model, query: "zzzzzz").isEmpty)
        XCTAssertEqual(DesktopCommand.palette.info(model).keys, "⇧⌘P")
        XCTAssertEqual(DesktopCommand.search.info(model).keys, "⌘K")
        XCTAssertNil(DesktopCommand.attach.info(model).shortcut)
        model.runCommand(.palette)
        XCTAssertEqual(model.searchMode, .commands)
        model.searchMode = nil
        model.runCommand(.search)
        XCTAssertNil(model.searchMode)
        XCTAssertTrue(model.showingSearch)
        XCTAssertTrue(model.recentCommands.isEmpty)
    }

    @MainActor
    func testCommandsFollowPageAndRestoreOnlyOnce() throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        model.runCommand(.browser, remember: true)
        XCTAssertEqual(model.tabs.items.count, 1)
        let page = try XCTUnwrap(model.commandBrowser)
        XCTAssertFalse(DesktopCommand.annotate.info(model).enabled)
        page.pageLoaded = true
        XCTAssertEqual(PaletteRow.rows(model, query: "").first?.id, .annotate)
        model.runCommand(.phone)
        XCTAssertFalse(DesktopCommand.phone.info(model).enabled)
        XCTAssertTrue(DesktopCommand.desktop.info(model).enabled)
        page.loading = true
        model.runCommand(.desktop, remember: true)
        XCTAssertEqual(page.width, .phone)
        XCTAssertEqual(model.recentCommands, [.browser])
        page.loading = false
        page.pageLoaded = false
        page.address = "localhost:3000/cedar"
        model.runCommand(.close)
        XCTAssertEqual(PaletteRow.rows(model, query: "restore").first?.id, .reopen)
        model.runCommand(.reopen, remember: true)
        XCTAssertEqual(model.commandBrowser?.address, "localhost:3000/cedar")
        XCTAssertFalse(PaletteRow.rows(model, query: "").contains { $0.id == .reopen })
        model.runCommand(.reopen)
        XCTAssertEqual(model.tabs.items.count, 1)
    }

    @MainActor
    func testRecentCommandsPersistOnlyIdentifiersAndUseCurrentLabels() throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        let original = DesktopCommand.sidebar.info(model).title
        model.runCommand(.sidebar, remember: true)
        XCTAssertNotEqual(PaletteRow.rows(model, query: "").first { $0.id == .sidebar }?.info.title, original)
        model.runCommand(.appWindow, remember: true)
        model.runCommand(.sidebar, remember: true)
        let restored = DesktopModel(historyDefaults: defaults)
        defer { restored.tabs.shutDown() }
        XCTAssertEqual(restored.recentCommands, [.sidebar, .appWindow])
        XCTAssertEqual(PaletteRow.rows(restored, query: "").filter { $0.section == "Recent" }.map(\.id),
                       [.sidebar, .appWindow])
        for command: DesktopCommand in [.browser, .address, .close, .reopen, .workspace] {
            restored.runCommand(command, remember: true)
        }
        XCTAssertEqual(defaults.stringArray(forKey: "desktop.recentCommands.v1"),
                       ["workspace", "reopen", "close", "address", "browser"])
    }
}
