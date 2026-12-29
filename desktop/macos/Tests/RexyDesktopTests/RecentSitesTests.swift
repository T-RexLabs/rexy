import AppKit
import WebKit
import XCTest
@testable import RexyDesktop

final class RecentSitesTests: XCTestCase {
    @MainActor
    func testTabsAndOtherConversationsShareTheSettingsList() async throws {
        _ = NSApplication.shared
        let first = WorkspaceTabs()
        let other = WorkspaceTabs()
        defer { first.shutDown(); other.shutDown() }
        first.newBrowser()
        first.newBrowser()
        other.newBrowser()
        let lists = (first.items + other.items).compactMap { tab -> RecentSites? in
            guard case .browser(let browser) = tab.content else { return nil }
            return browser.recentSites
        }
        XCTAssertEqual(lists.count, 3)
        XCTAssertTrue(lists.allSatisfy { $0 === RecentSites.shared })
    }

    @MainActor
    func testClearRemovesSavedOriginsAndIgnoresLoadsAlreadyInProgress() async throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(["https://old.invalid"], forKey: "desktop.origins")
        let sites = RecentSites(defaults: defaults)
        let first = BrowserModel(store: .nonPersistent(), recentSites: sites)
        let other = BrowserModel(store: .nonPersistent(), recentSites: sites)
        defer { first.close(); other.close() }
        XCTAssertEqual(other.recentSites.origins, ["https://old.invalid"])
        let pending = other.recentSites.generation
        first.recentSites.clear()
        XCTAssertTrue(other.recentSites.origins.isEmpty)
        let old = try XCTUnwrap(URL(string: "https://old.invalid/path"))
        other.recentSites.record(old, startedIn: pending)
        XCTAssertNil(defaults.object(forKey: "desktop.origins"))
        let next = try XCTUnwrap(URL(string: "https://new.invalid:8080/path?q=private#section"))
        other.recentSites.record(next, startedIn: sites.generation)
        XCTAssertEqual(first.recentSites.origins, ["https://new.invalid:8080"])
        XCTAssertEqual(RecentSites(defaults: defaults).origins, first.recentSites.origins)
        sites.clear()
        XCTAssertTrue(first.recentSites.origins.isEmpty)
        XCTAssertTrue(other.recentSites.origins.isEmpty)
        XCTAssertTrue(RecentSites(defaults: defaults).origins.isEmpty)
    }

    @MainActor
    func testRecentSitesAreBoundedAndRespectTheRecordingPreference() async throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let sites = RecentSites(defaults: defaults)
        let urls = try (1...13).map { try XCTUnwrap(URL(string: "http://localhost:\(8000 + $0)")) }
        defaults.set(false, forKey: "desktop.originsEnabled")
        sites.record(urls[0], startedIn: sites.generation)
        XCTAssertTrue(sites.origins.isEmpty)
        defaults.set(true, forKey: "desktop.originsEnabled")
        for url in urls { sites.record(url, startedIn: sites.generation) }
        sites.record(urls[1], startedIn: sites.generation)
        for value in ["file:///tmp/x", "https://user@example.invalid/path"] {
            sites.record(try XCTUnwrap(URL(string: value)), startedIn: sites.generation)
        }
        XCTAssertEqual(sites.origins, [urls[1].absoluteString] + urls.dropFirst(2).reversed().map(\.absoluteString))
    }
}
