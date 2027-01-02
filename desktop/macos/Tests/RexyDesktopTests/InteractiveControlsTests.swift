import AppKit
import SwiftUI
import XCTest
@testable import RexyDesktop

final class InteractiveControlsTests: XCTestCase {
    @MainActor
    func testIconTargetDoesNotShrinkToTheSymbolOrChangeWhenDisabled() {
        _ = NSApplication.shared
        for enabled in [true, false] {
            for (size, side) in [(ControlStyle.Size.regular, CGFloat(28)), (.compact, CGFloat(24))] {
                let button = Button {} label: { Image(systemName: "xmark").frame(width: 10, height: 10) }
                    .iconControl("Close", size: size)
                    .disabled(!enabled)
                let host = NSHostingView(rootView: button)
                XCTAssertEqual(host.fittingSize, NSSize(width: side, height: side))
            }
        }
        let large = Button {} label: { Color.clear.frame(width: 36, height: 34) }
            .buttonStyle(ControlStyle())
        XCTAssertEqual(NSHostingView(rootView: large).fittingSize, NSSize(width: 36, height: 34))
    }

    @MainActor
    func testWorkspaceToolbarReservesTheSameHeightWithAndWithoutActions() {
        _ = NSApplication.shared
        for clear in [true, false] {
            let toolbar = HStack {
                Text("Find by name")
                Spacer()
                if clear {
                    Button {} label: { Image(systemName: "xmark.circle.fill") }.iconControl("Clear search")
                }
            }.paneToolbar().frame(width: 320)
            XCTAssertEqual(NSHostingView(rootView: toolbar).fittingSize.height, 48)
        }
    }

    @MainActor
    func testEmptyPaneWrapsGuidanceAndStacksActionsBeforeItNeedsToScroll() {
        _ = NSApplication.shared
        let guidance = EmptyPane(title: "No edits yet", icon: "doc",
                                 detail: "Move an element in the browser and attach it to try an offline proposal.") {
            Button("Go to chat") {}
            Button("Connect provider") {}
        }
        let wide = NSHostingView(rootView: guidance.frame(width: 420)).fittingSize
        let narrow = NSHostingView(rootView: guidance.frame(width: 230)).fittingSize
        XCTAssertGreaterThan(narrow.height, wide.height)
        let short = NSHostingView(rootView: guidance.centered.frame(width: 230, height: 110))
        XCTAssertEqual(short.fittingSize, NSSize(width: 230, height: 110))
    }

    @MainActor
    func testFilterGroupsWrapTogetherWhenTheSidebarLeavesTooLittleRoom() {
        _ = NSApplication.shared
        func height(_ width: CGFloat) -> CGFloat {
            let layout = SearchFilterLayout(trailing: true) {
                Color.clear.frame(width: 320, height: 26)
                Color.clear.frame(width: 180, height: 28)
            }.frame(width: width)
            return NSHostingView(rootView: layout).fittingSize.height
        }
        XCTAssertEqual(height(520), 28)
        XCTAssertEqual(height(500), 54 + FlightDeck.Spacing.small)
    }

    @MainActor
    func testCollapsedHeaderAndExpandedContentUseSeparateTargets() {
        _ = NSApplication.shared
        func measure(_ open: Bool) -> NSSize {
            let disclosure = DisclosureGroup(isExpanded: .constant(open)) {
                Button {} label: { Color.clear.frame(width: 28, height: 42) }
                    .buttonStyle(ControlStyle())
            } label: { Text("Details") }
            .disclosureGroupStyle(SectionDisclosureStyle())
            .frame(width: 320)
            return NSHostingView(rootView: disclosure).fittingSize
        }
        let closed = measure(false)
        XCTAssertGreaterThanOrEqual(closed.height, 28)
        XCTAssertEqual(measure(true).height, closed.height + 42)
    }
}
