import SwiftUI

struct InspectorWorkspace: View {
    @EnvironmentObject private var model: DesktopModel
    let tabs: WorkspaceTabs
    let headerHeight: CGFloat
    let headerInset: CGFloat
    @State private var hovered: UUID?
    @State private var leading = 0
    @GestureState private var dragging: (id: UUID, offset: CGFloat)?

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                if !tabs.items.isEmpty {
                    GeometryReader { proxy in
                        tabStrip(width: proxy.size.width)
                    }
                    .frame(maxWidth: CGFloat(tabs.items.count) * (TabWindow.maximum + TabWindow.spacing) - TabWindow.spacing, maxHeight: 35)
                    .layoutPriority(1)
                }
                if model.workspacePicker != nil {
                    HStack {
                        Text("New tab").font(FlightDeck.TypeScale.label)
                        Button { model.cancelWorkspacePicker() } label: { Image(systemName: "xmark") }
                            .iconControl("Cancel new tab")
                    }
                    .fixedSize()
                    .padding(.leading, 10).padding(.trailing, 3)
                    .frame(height: 35)
                    .background(FlightDeck.active, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                    .layoutPriority(2)
                } else {
                    Button { model.workspacePicker = WorkspacePicker(tabs) } label: { Image(systemName: "plus") }
                        .iconControl("Open in workspace")
                        .foregroundStyle(FlightDeck.muted)
                        .layoutPriority(2)
                }
                Spacer(minLength: 0)
                if !tabs.items.isEmpty {
                    PanelButton(icon: model.layout == .workspace
                                ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                                title: model.layout == .workspace ? "Restore panels" : "Expand workspace",
                                action: model.toggleWorkspaceFocus)
                        .layoutPriority(2)
                }
            }
            .font(FlightDeck.TypeScale.interface)
            .padding(.leading, headerInset + 11)
            .padding(.trailing, FlightDeck.Control.panelInset)
            .frame(height: headerHeight).background(TitleDragArea())
            Hairline()
            if let picker = model.workspacePicker {
                WorkspaceTools(picker: picker).id(picker.id)
            } else if !tabs.items.isEmpty {
                content.id(tabs.active.id)
                .overlay(alignment: .trailing) {
                    if model.layout == .workspace && model.review.showingDraft {
                        DraftReview().frame(width: 360)
                            .shadow(color: .black.opacity(0.25), radius: 8)
                    }
                }
            }
        }
        .background(FlightDeck.field)
    }

    private func tabStrip(width: CGFloat) -> some View {
        let items = tabs.items
        let active = items.firstIndex { $0.id == tabs.active.id } ?? 0
        let window = TabWindow(width: width, count: items.count, active: active, leading: leading)
        return HStack(spacing: TabWindow.spacing) {
            ForEach(items[window.visible]) { tab in
                tabButton(tab, in: window)
                    .offset(x: dragging?.id == tab.id ? dragging?.offset ?? 0 : 0)
                    .zIndex(dragging?.id == tab.id ? 1 : 0)
            }
            if window.visible.count < items.count {
                Menu {
                    WorkspaceTabList(model: model, shortcuts: false)
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "square.on.square")
                        Text("\(items.count)").monospacedDigit()
                        Image(systemName: "chevron.down").font(FlightDeck.TypeScale.caption)
                    }
                }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).tint(FlightDeck.muted)
                .frame(width: TabWindow.menuWidth)
                .accessibilityLabel("All \(items.count) tabs")
                .help("Show all tabs")
            }
        }
        .onChange(of: window.visible.lowerBound, initial: true) { leading = window.visible.lowerBound }
    }

    private func moveTab(_ tab: WorkspaceTab, in window: TabWindow) -> some Gesture {
        DragGesture(minimumDistance: 6, coordinateSpace: .global)
            .updating($dragging) { value, state, _ in
                state = (tab.id, value.translation.width)
            }
            .onEnded { value in
                guard let index = tabs.items.firstIndex(where: { $0.id == tab.id }),
                      window.visible.contains(index) else { return }
                let target = window.destination(from: index, translation: value.translation.width)
                guard tabs.items.indices.contains(target) else { return }
                tabs.reorder(tab.id, to: tabs.items[target].id)
            }
    }

    private func tabButton(_ tab: WorkspaceTab, in window: TabWindow) -> some View {
        let selected = model.workspacePicker == nil && tabs.active.id == tab.id
        let title = tabs.title(for: tab)
        let showClose = selected || hovered == tab.id
        return HStack(spacing: 0) {
            Button { model.workspacePicker = nil; tabs.select(tab) } label: {
                HStack(spacing: 8) {
                    if case .browser(let browser) = tab.content, let icon = browser.favicon {
                        Image(nsImage: icon).resizable().frame(width: 14, height: 14)
                    } else {
                        Image(systemName: tab.symbol)
                            .foregroundStyle(tab.symbol == "atom" ? FlightDeck.working : selected ? FlightDeck.text : FlightDeck.muted)
                    }
                    Text(verbatim: title).lineLimit(1).truncationMode(.middle)
                    if case .files(let url?) = tab.content,
                       model.repository?.changed.contains(url.resolvingSymlinksInPath().path) == true {
                        Circle().fill(FlightDeck.warning).frame(width: 6, height: 6).accessibilityLabel("Modified")
                    }
                    if tab.isChanges && model.review.pending > 0 {
                        Text("\(model.review.pending)").foregroundStyle(FlightDeck.accent)
                    }
                }
                .padding(.leading, 12)
                .padding(.trailing, showClose ? 0 : ControlStyle.Size.regular.side + 3)
                .frame(maxWidth: .infinity, minHeight: 35, alignment: .leading)
                .contentShape(Rectangle())
            }
            .highPriorityGesture(moveTab(tab, in: window))
            .simultaneousGesture(TapGesture(count: 2).onEnded { model.toggleWorkspaceFocus() })
            .accessibilityLabel(title)
            .accessibilityValue(tab.isChanges && model.review.pending > 0 ? "\(model.review.pending) pending" : "")
            .accessibilityAction(named: "Close tab") { model.requestClose(tab) }
            .accessibilityAddTraits(selected ? .isSelected : [])
            .help(tab.location)
            if showClose {
                Button { model.requestClose(tab) } label: {
                    Image(systemName: "xmark").font(FlightDeck.TypeScale.caption)
                }
                .iconControl("Close \(title)")
                .padding(.trailing, 3)
            }
        }
        .frame(width: window.tabWidth)
        .buttonStyle(.plain)
        .foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
        .background(selected || dragging?.id == tab.id ? FlightDeck.active :
                        hovered == tab.id ? FlightDeck.line.opacity(0.12) : .clear,
                    in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .onHover { inside in
            if inside { hovered = tab.id } else if hovered == tab.id { hovered = nil }
        }
        .overlay(MiddleClick { model.requestClose(tab) })
        .contextMenu {
            if let index = tabs.items.firstIndex(where: { $0.id == tab.id }) {
                if index > 0 {
                    let left = tabs.items[index - 1].id
                    Button("Move Tab Left") { tabs.reorder(tab.id, to: left) }
                }
                if index + 1 < tabs.items.count {
                    let right = tabs.items[index + 1].id
                    Button("Move Tab Right") { tabs.reorder(tab.id, to: right) }
                }
            }
            Divider()
            Button("Close Tab") { model.requestClose(tab) }
            if case .browser(let browser) = tab.content, let url = browser.webView.url,
               BrowserModel.allowed(url) {
                Button("Open Address in New Tab") { tabs.newBrowser(url) }
            }
            Button("Close Tabs to the Right") { tabs.closeToRight(of: tab) }
                .disabled(tabs.items.last?.id == tab.id)
            Button("Close Other Tabs") {
                tabs.select(tab)
                tabs.closeGroup(tabs.items.filter { $0.id != tab.id })
            }
        }
    }

    @ViewBuilder
    private var content: some View {
        switch tabs.active.content {
        case .browser(let browser): BrowserPane(tabID: tabs.active.id, browser: browser)
        case .files(let url): FilePane(tabID: tabs.active.id, file: url)
        case .terminal(let session): TerminalPane(session: session).id(ObjectIdentifier(session))
        case .attachments: ChatAttachmentsPane()
        case .app: MacWindowPane(tabID: tabs.active.id, window: tabs.appWindow)
        case .changes: ChangesPane(tabs: tabs)
        case .reading(let location): ReadingPane(location: location)
        }
    }
}
