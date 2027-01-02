import Foundation
import XCTest
@testable import RexyDesktop

final class DesktopInstallationTests: XCTestCase {
    let environment = ["REXY_DESKTOP_SERVER": "/tmp/dev-server", "REXY_DESKTOP_HIGHLIGHT": "/tmp/dev-highlight"]

    func testUnbundledDevelopmentOverrides() throws {
        let local = DesktopInstallation(bundle: URL(fileURLWithPath: "/tmp/debug"), info: [:], environment: environment)
        XCTAssertEqual(try local.server().path, "/tmp/dev-server")
        XCTAssertEqual(local.highlighter.path, "/tmp/dev-highlight")
    }

    func testInstalledAppRequiresItsOwnHelpers() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let app = root.appendingPathComponent("Rexy Desktop.app")
        let helpers = app.appendingPathComponent("Contents/Helpers")
        try files.createDirectory(at: helpers, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let info = ["CFBundleShortVersionString": "1.2.3", "CFBundleVersion": "23"]
        let install = DesktopInstallation(bundle: app, info: info, environment: environment)
        XCTAssertEqual(install.description, "Rexy Desktop 1.2.3 (build 23)")
        XCTAssertEqual(install.highlighter, helpers.appendingPathComponent("rexy-highlight"))
        let server = helpers.appendingPathComponent("rexy-server")
        for name in ["rexy-server", "rexy-task-checker", "rexy-lua-runner"] {
            XCTAssertThrowsError(try install.server()) {
                XCTAssertTrue($0.localizedDescription.contains(name))
                XCTAssertTrue($0.localizedDescription.contains("replace Rexy.app"))
            }
            let file = helpers.appendingPathComponent(name)
            try Data().write(to: file)
            XCTAssertThrowsError(try install.server())
            try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
        }
        XCTAssertEqual(try install.server(), server)
        try files.removeItem(at: server)
        try files.createSymbolicLink(at: server, withDestinationURL: helpers.appendingPathComponent("rexy-task-checker"))
        XCTAssertThrowsError(try install.server())
    }
}
