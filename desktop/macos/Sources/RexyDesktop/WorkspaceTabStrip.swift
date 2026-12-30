import SwiftUI

/// A contiguous group of whole tabs. Keep the leading tab stable while
/// switching within the group and move only enough to reveal the selection.
struct TabWindow: Equatable {
    let visible: Range<Int>
    let tabWidth: CGFloat

    static let spacing: CGFloat = 4
    static let maximum: CGFloat = 204
    static let menuWidth: CGFloat = 60

    init(width: CGFloat, count: Int, active: Int, leading: Int) {
        let minimum: CGFloat = 148
        let available = max(0, width)
        func capacity(_ space: CGFloat) -> Int {
            min(count, max(1, Int((space + Self.spacing) / (minimum + Self.spacing))))
        }
        let overflow = capacity(available) < count
        let space = overflow ? max(0, available - Self.menuWidth - Self.spacing) : available
        let size = capacity(space)
        let index = min(max(0, active), max(0, count - 1))
        let first = min(max(leading, index - size + 1), index, count - size)
        visible = first..<(first + size)
        let gaps = CGFloat(max(0, size - 1)) * Self.spacing
        tabWidth = min(Self.maximum, max(0, (space - gaps) / CGFloat(max(1, size))))
    }

    func destination(from index: Int, translation: CGFloat) -> Int {
        let shift = Int((translation / (tabWidth + Self.spacing)).rounded())
        return min(max(visible.lowerBound, index + shift), visible.upperBound - 1)
    }
}

/// The menu bar owns shortcuts. The overflow menu offers the same ordered list.
struct WorkspaceTabList: View {
    @ObservedObject var model: DesktopModel
    let shortcuts: Bool

    var body: some View {
        let tabs = model.tabs
        ForEach(Array(tabs.items.enumerated()), id: \.element.id) { index, tab in
            let title = tabs.title(for: tab)
            let button = Button {
                model.revealWorkspace()
                model.workspacePicker = nil
                tabs.select(tab)
            } label: {
                Label(title, systemImage: tab.id == tabs.active.id ? "checkmark" : tab.symbol)
            }
            if shortcuts && index < 9 {
                button.keyboardShortcut(KeyEquivalent(Character(String(index + 1))), modifiers: .command)
            } else {
                button
            }
        }
    }
}
