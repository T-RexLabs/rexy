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
