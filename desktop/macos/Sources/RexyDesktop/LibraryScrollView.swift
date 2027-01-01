import AppKit

/// Retain the top item and offset while a document or another catalog is open.
final class LibraryPosition {
    var anchor: String?
    var offset: CGFloat = 0
}

private final class LibraryCanvas: NSView {
    override var isFlipped: Bool { true }
}

/// Both layouts have fixed row heights. Recycle the controls leaving the
/// viewport immediately, including during the first pass through a long list.
final class LibraryScrollView: NSScrollView {
    private let canvas = LibraryCanvas()
    private var cells = [Int: LibraryCell]()
    private var rows = [LibraryItem]()
    private var grid = false
    private var stamp: UUID?
    private var selected = Set<String>()
    private var staged = Set<String>()
    private var render: ((LibraryCell, LibraryItem) -> Void)?
    private var position: LibraryPosition?
    private var columns = 1
    private var viewport = NSSize.zero
    private var restoring = false
    private var stride: CGFloat { grid ? 191 : 61 }
    private var gap: CGFloat { grid ? 14 : 2 }

    override init(frame: NSRect) {
        super.init(frame: frame)
        drawsBackground = false
        hasVerticalScroller = true
        horizontalScrollElasticity = .none
        documentView = canvas
        #if DEBUG
        NotificationCenter.default.addObserver(self, selector: #selector(beginScroll),
                                               name: NSScrollView.willStartLiveScrollNotification, object: self)
        NotificationCenter.default.addObserver(self, selector: #selector(endScroll),
                                               name: NSScrollView.didEndLiveScrollNotification, object: self)
        #endif
        contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(scrolled),
                                               name: NSView.boundsDidChangeNotification, object: contentView)
    }

    required init?(coder: NSCoder) { nil }

    #if DEBUG
    @objc private func beginScroll() { DesktopTelemetry.current?.scrolling(.libraryScroll, active: true) }
    @objc private func endScroll() { DesktopTelemetry.current?.scrolling(.libraryScroll, active: false) }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil { endScroll() }
        super.viewWillMove(toWindow: newWindow)
    }
    #endif

    func display(rows: [LibraryItem], grid: Bool, location: LibraryLocation, stamp: UUID,
                 selected: Set<String>, staged: Set<String>, render: @escaping (LibraryCell, LibraryItem) -> Void) {
        self.render = render
        let changed = self.stamp != stamp || self.grid != grid || position !== location.position
        let update = self.selected != selected || self.staged != staged
        self.selected = selected
        self.staged = staged
        if changed {
            restoring = true
            self.rows = rows
            self.stamp = stamp
            self.grid = grid
            position = location.position
            viewport = .zero
            needsLayout = true
        } else if update && !restoring {
            for (index, cell) in cells { render(cell, rows[index]) }
        }
    }

    override func layout() {
        super.layout()
        guard contentSize.width > 44, !rows.isEmpty, viewport != contentSize else { return }
        restoring = true
        viewport = contentSize
        columns = grid ? max(1, Int((viewport.width - 44 + gap) / (200 + gap))) : 1
        let count = (rows.count + columns - 1) / columns
        canvas.frame.size = NSSize(width: viewport.width, height: CGFloat(count) * stride - gap + 12)
        let anchor = position?.anchor.flatMap { id in rows.firstIndex { $0.id == id } }
        let offset = anchor == nil ? 0 : min(position?.offset ?? 0, stride - 1)
        let y = CGFloat((anchor ?? 0) / columns) * stride + offset
        contentView.scroll(to: NSPoint(x: 0, y: min(y, max(0, canvas.frame.height - viewport.height))))
        reflectScrolledClipView(contentView)
        restoring = false
        // A linked chat item can arrive after the saved catalog. Preserve
        // its position until it arrives or the reader scrolls elsewhere.
        showRows(refresh: true, record: anchor != nil || position?.anchor == nil)
    }

    @objc private func scrolled() {
        guard !restoring, viewport == contentSize else { return }
        showRows(refresh: false)
    }

    private func showRows(refresh: Bool, record: Bool = true) {
        let y = max(0, contentView.bounds.minY)
        let top = Int(y / stride)
        guard rows.indices.contains(top * columns) else { return }
        if record {
            position?.anchor = rows[top * columns].id
            position?.offset = y - CGFloat(top) * stride
        }

        // Keep a spare row on either edge. A pixel scroll inside the same
        // row changes only the clip origin and never reconfigures a cell.
        let capacity = (Int(ceil(viewport.height / stride)) + 3) * columns
        let first = max(0, min((top - 1) * columns, rows.count - capacity))
        let last = min(rows.count, first + capacity)
        let range = first..<last
        if !refresh, cells.count == range.count, cells[first] != nil, cells[last - 1] != nil { return }

        var spare = [LibraryCell]()
        for index in cells.keys where !range.contains(index) {
            if let cell = cells.removeValue(forKey: index) {
                if let focused = window?.firstResponder as? NSView, focused.isDescendant(of: cell) {
                    window?.makeFirstResponder(self)
                }
                spare.append(cell)
            }
        }
        let step = (viewport.width - 44 + gap) / CGFloat(columns)
        for index in range {
            if !refresh && cells[index] != nil { continue }
            let cell = cells[index] ?? spare.popLast() ?? LibraryCell()
            if cell.superview == nil { canvas.addSubview(cell) }
            cells[index] = cell
            render?(cell, rows[index])
            cell.frame = NSRect(x: 22 + CGFloat(index % columns) * step, y: CGFloat(index / columns) * stride,
                                width: step - gap, height: stride - gap)
        }
        for cell in spare { cell.removeFromSuperview() }
        canvas.setAccessibilityChildren(range.compactMap { cells[$0] })
    }
}
