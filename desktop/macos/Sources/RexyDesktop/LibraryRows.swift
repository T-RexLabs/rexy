import SwiftUI

struct LibraryRows: NSViewRepresentable {
    let rows: [LibraryItem]
    let scope: LibraryScope?
    let grid: Bool
    let origins: [String: SidebarChat]
    let staged: Set<String>
    let stamp: UUID
    let open: (LibraryItem) -> Void
    let membership: (LibraryItem, KnowledgeCollection) -> Void
    @ObservedObject var state: LibraryLocation
    @EnvironmentObject private var model: DesktopModel

    func makeNSView(context: Context) -> LibraryScrollView { LibraryScrollView() }

    func updateNSView(_ scroll: LibraryScrollView, context: Context) {
        scroll.display(rows: rows, grid: grid, location: state, stamp: stamp, selected: state.selection, staged: staged) {
            [model] cell, item in
            cell.configure(item, subtitle: subtitle(item), grid: grid, staged: staged.contains(item.id),
                           group: scope?.group, location: state, origin: origins[item.origin], model: model,
                           open: open, membership: membership)
        }
    }

    private func subtitle(_ item: LibraryItem) -> String {
        if let tree = scope?.tree, let page = item.page, tree.pages[page.id] != nil {
            let path = tree.ancestors(page.id).map(\.name)
            if !path.isEmpty { return path.joined(separator: " / ") }
            if page.parent != nil { return "Parent unavailable" }
            let count = tree.subpages(page.id).count
            if count > 0 { return count == 1 ? "1 subpage" : "\(count) subpages" }
        }
        return item.isNote ? "Library note" : item.project + (item.saved == nil ? " · Linked" : " · Saved")
    }
}

/// Reuse native controls during scrolling. Only media previews need the asynchronous SwiftUI renderer.
final class LibraryCell: NSView {
    private let titleLabel = NSTextField(labelWithString: "")
    private let subtitleLabel = NSTextField(labelWithString: "")
    private let details = NSTextField(labelWithString: "")
    private let excerpt = NSTextField(wrappingLabelWithString: "")
    private let symbol = NSImageView()
    private let openButton = LibraryOpenButton()
    private let checkbox = NSButton(checkboxWithTitle: "", target: nil, action: nil)
    private let actionButton = NSButton()
    private var preview: NSHostingView<AnyView>?
    private var openItem: (() -> Void)?
    private var toggle: ((Bool) -> Void)?
    private var changeMembership: (() -> Void)?
    private var grid = false

    required init?(coder: NSCoder) { nil }

    override init(frame: NSRect) {
        super.init(frame: frame)
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        wantsLayer = true
        layer?.cornerRadius = 10
        for label in [titleLabel, subtitleLabel, details, excerpt] {
            label.font = .systemFont(ofSize: label === titleLabel ? 13 : 12)
            label.textColor = NSColor(label === titleLabel ? FlightDeck.text : FlightDeck.muted)
            label.lineBreakMode = label === excerpt ? .byWordWrapping : .byTruncatingMiddle
            label.maximumNumberOfLines = label === excerpt ? 4 : 1
            label.setAccessibilityElement(false)
            addSubview(label)
        }
        symbol.contentTintColor = NSColor(FlightDeck.inlineCode)
        symbol.setAccessibilityElement(false)
        addSubview(symbol)
        for button in [openButton, checkbox, actionButton] {
            button.target = self
            addSubview(button)
        }
        openButton.title = ""
        openButton.isBordered = false
        openButton.action = #selector(showItem)
        checkbox.action = #selector(selectItem)
        actionButton.isBordered = false
        actionButton.title = ""
        actionButton.imagePosition = .imageOnly
        openButton.wantsLayer = true
        openButton.layer?.cornerRadius = 7
        actionButton.contentTintColor = NSColor(FlightDeck.text)
        actionButton.action = #selector(change)
    }

    func configure(_ item: LibraryItem, subtitle: String, grid: Bool, staged: Bool,
                   group: KnowledgeCollection?, location: LibraryLocation, origin: SidebarChat?, model: DesktopModel,
                   open: @escaping (LibraryItem) -> Void, membership: @escaping (LibraryItem, KnowledgeCollection) -> Void) {
        self.grid = grid
        layer?.backgroundColor = grid ? NSColor(FlightDeck.field).cgColor : nil
        titleLabel.stringValue = item.name
        subtitleLabel.stringValue = subtitle
        symbol.image = NSImage(systemSymbolName: staged ? "checkmark.circle.fill" : item.kind.symbol, accessibilityDescription: nil)
        var info = [String]()
        if !grid, let date = item.modified ?? item.saved { info.append(date.formatted(date: .abbreviated, time: .omitted)) }
        if group != nil && !grid { info.append(item.kind == .image ? "Attach only" : item.text.isEmpty ? "Empty" : "Ready") }
        details.alignment = .right
        details.stringValue = info.joined(separator: "    ")
        openButton.setAccessibilityLabel(([item.name, subtitle] + info).joined(separator: ", "))
        openItem = { open(item) }
        let adding = location.adding
        checkbox.isHidden = group == nil || adding || item.kind == .image || item.text.isEmpty
        if !checkbox.isHidden {
            let digest = item.digest
            checkbox.setAccessibilityLabel("Select " + item.name)
            checkbox.state = location.selection.contains(digest) ? .on : .off
            toggle = { on in
                if on { location.selection.insert(digest) } else { location.selection.remove(digest) }
            }
        } else { toggle = nil }
        actionButton.isHidden = group == nil
        if let group {
            let label = adding ? "Add source" : "Remove from knowledge base"
            actionButton.image = NSImage(systemSymbolName: adding ? "plus.circle" : "minus.circle", accessibilityDescription: label)
            actionButton.toolTip = label
            actionButton.setAccessibilityLabel(label)
            changeMembership = { membership(item, group) }
        } else { changeMembership = nil }

        setAccessibilityChildren([openButton, checkbox, actionButton].filter { !$0.isHidden })
        preview?.removeFromSuperview()
        preview = nil
        excerpt.stringValue = grid ? String(item.text.prefix(120)) : ""
        if grid && (item.kind == .image || item.kind == .diagram) {
            let host = NSHostingView(rootView: AnyView(LibraryThumbnail(item: item, origin: origin).environmentObject(model)))
            host.sizingOptions = []
            addSubview(host, positioned: .below, relativeTo: openButton)
            preview = host
            excerpt.stringValue = ""
        }
        needsLayout = true
    }

    override func layout() {
        super.layout()
        let width = bounds.width
        let left: CGFloat = checkbox.isHidden ? 12 : 40
        let right = width - (actionButton.isHidden ? 12 : 40)
        let y: CGFloat = grid ? 30 : floor(bounds.midY)
        let tail = details.stringValue.isEmpty ? 0 : min(ceil(details.intrinsicContentSize.width) + 10, width * 0.35)
        let textWidth = max(0, right - left - 34 - tail)
        titleLabel.frame = NSRect(x: left + 24, y: y, width: textWidth, height: 18)
        subtitleLabel.frame = NSRect(x: left + 24, y: y - 19, width: textWidth, height: 16)
        details.frame = NSRect(x: right - tail, y: y - 9, width: tail, height: 18)
        symbol.frame = NSRect(x: left, y: y - 9, width: 16, height: 18)
        checkbox.frame = NSRect(x: 10, y: y - 10, width: 20, height: 20)
        actionButton.frame = NSRect(x: width - 36, y: y - 14, width: 28, height: 28)
        excerpt.frame = NSRect(x: 14, y: 62, width: max(0, width - 28), height: 94)
        preview?.frame = excerpt.frame
        openButton.frame = NSRect(x: left - 6, y: 0, width: max(0, right - left + 12), height: bounds.height)
    }

    @objc private func showItem() { openItem?() }
    @objc private func selectItem() { toggle?(checkbox.state == .on) }
    @objc private func change() { changeMembership?() }
}

private final class LibraryOpenButton: NSButton {
    private var area: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let area { removeTrackingArea(area) }
        let tracking = NSTrackingArea(rect: .zero, options: [.activeInKeyWindow, .mouseEnteredAndExited, .inVisibleRect],
                                      owner: self, userInfo: nil)
        addTrackingArea(tracking)
        area = tracking
        layer?.backgroundColor = nil
    }

    override func mouseEntered(with event: NSEvent) {
        layer?.backgroundColor = NSColor(FlightDeck.line).withAlphaComponent(0.16).cgColor
    }

    override func mouseExited(with event: NSEvent) { layer?.backgroundColor = nil }
}
