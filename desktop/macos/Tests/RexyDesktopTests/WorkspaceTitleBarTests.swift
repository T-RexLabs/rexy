import AppKit
import SwiftUI
import XCTest
@testable import RexyDesktop

final class WorkspaceTitleBarTests: XCTestCase {
    @MainActor
    func testNativeButtonsShareTheHeaderCenterAndTheToolbarPassesClicksThrough() throws {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1458, height: 880),
                              styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        window.titleVisibility = .hidden
        let content = try XCTUnwrap(window.contentView)
        content.addSubview(WorkspaceTitleBar.Anchor())

        for width in [1458, 970] {
            window.setContentSize(NSSize(width: width, height: 880))
            window.layoutIfNeeded()
            let top = window.frame.height
            let height = WorkspaceTitleBar.height(for: top - window.contentLayoutRect.maxY)
            let center = top - height / 2
            for kind: NSWindow.ButtonType in [.closeButton, .miniaturizeButton, .zoomButton] {
                let button = try XCTUnwrap(window.standardWindowButton(kind))
                let frame = button.convert(button.bounds, to: nil)
                XCTAssertEqual(frame.midY, center, accuracy: 1)
                XCTAssertLessThan(frame.maxX, WorkspaceTitleBar.leading)
            }

            let columns = WorkspaceColumns(width: CGFloat(width), showsSidebar: true, split: true,
                                           sidebarWidth: nil, chatWidth: nil)
            let root = try XCTUnwrap(content.superview)
            for x in [columns.sidebar - 28, columns.sidebar + 1 + columns.chat - 28, CGFloat(width) - 28] {
                let hit = root.hitTest(NSPoint(x: x, y: center))
                XCTAssertTrue(hit === content)
            }
        }
    }

    @MainActor
    func testPanelButtonsFollowTheirRespectivePaneEdges() throws {
        _ = NSApplication.shared
        let model = DesktopModel(server: URL(fileURLWithPath: "/unused"))
        defer { model.tabs.shutDown() }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1458, height: 880),
                              styleMask: [.titled, .closable, .resizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        model.newBrowser()
        var frames: [String: CGRect] = [:]
        let workspace = WorkspaceWindow().environmentObject(model)
            .overlayPreferenceValue(PanelButton.Bounds.self) { bounds in
                GeometryReader { proxy in
                    let _ = frames = bounds.mapValues { proxy[$0] }
                    Color.clear
                }
            }
            .ignoresSafeArea()
        func render(width: CGFloat) {
            frames.removeAll()
            let host = NSHostingView(rootView: workspace)
            window.contentView = host
            window.setContentSize(NSSize(width: width, height: 880))
            window.layoutIfNeeded()
            host.layoutSubtreeIfNeeded()
        }

        for width: CGFloat in [1458, 970] {
            render(width: width)
            let columns = WorkspaceColumns(width: width, showsSidebar: true, split: true,
                                           sidebarWidth: nil, chatWidth: nil)
            let sidebar = try XCTUnwrap(frames["Hide sidebar"])
            let toggle = try XCTUnwrap(frames["Hide workspace"])
            let expand = try XCTUnwrap(frames["Expand workspace"])
            XCTAssertEqual(sidebar.midX, columns.sidebar - 28, accuracy: 1)
            XCTAssertEqual(toggle.midX, columns.sidebar + 1 + columns.chat - 28, accuracy: 1)
            XCTAssertEqual(expand.midX, width - 28, accuracy: 1)
            XCTAssertEqual(sidebar.midY, toggle.midY, accuracy: 1)
            XCTAssertEqual(sidebar.midY, expand.midY, accuracy: 1)
        }

        model.toggleSidebar()
        model.toggleWorkspace()
        render(width: 970)
        let showSidebar = try XCTUnwrap(frames["Show sidebar"])
        let showWorkspace = try XCTUnwrap(frames["Show workspace"])
        XCTAssertEqual(showSidebar.minX, WorkspaceTitleBar.leading, accuracy: 1)
        XCTAssertEqual(showWorkspace.midX, 970 - 28, accuracy: 1)
        XCTAssertEqual(frames.count, 2)

        model.toggleWorkspace()
        model.toggleWorkspaceFocus()
        render(width: 970)
        let restore = try XCTUnwrap(frames["Restore panels"])
        XCTAssertEqual(restore.midX, 970 - 28, accuracy: 1)
        XCTAssertEqual(frames.count, 1)
    }
}
