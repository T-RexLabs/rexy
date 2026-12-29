import SwiftUI

struct InspectorWorkspace: View {
    @EnvironmentObject private var model: DesktopModel
    let tabs: WorkspaceTabs
    let headerHeight: CGFloat
    let headerInset: CGFloat
    @State private var hovered: UUID?
    @State private var tabWidth: CGFloat?

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                ScrollViewReader { reader in
                    ScrollView(.horizontal) {
                        HStack(spacing: 4) {
                            ForEach(tabs.items) { tab in tabButton(tab).id(tab.id) }
                        }
                        .background {
                            GeometryReader { proxy in
                                Color.clear.onChange(of: proxy.size.width, initial: true) { tabWidth = proxy.size.width }
                            }
                        }
                    }
                    .frame(maxWidth: tabWidth)
                    .scrollIndicators(.hidden)
                    .onChange(of: tabs.active.id, initial: true) { reader.scrollTo(tabs.active.id) }
                }
                Menu {
                    Button("Browser Tab") { tabs.newBrowser() }
                    Button("Files") { tabs.show(.files(nil)) }
                    Button("Open File…") { model.chooseFile() }
                    Button("App Window") { tabs.show(.app) }
                    Button("Changes") { tabs.show(.changes) }
                } label: { Image(systemName: "plus") }
                .menuStyle(.borderlessButton).tint(FlightDeck.muted)
                .menuIndicator(.hidden)
                .fixedSize()
                .help("Open in workspace")
                Spacer(minLength: 0)
                PanelButton(icon: model.layout == .workspace
                            ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                            title: model.layout == .workspace ? "Restore panels" : "Expand workspace",
                            action: model.toggleWorkspaceFocus)
            }
            .font(FlightDeck.TypeScale.interface)
            .padding(.leading, headerInset + 11)
            .padding(.trailing, 14)
            .frame(height: headerHeight).background(TitleDragArea())
            Hairline()
            content.id(tabs.active.id)
                .overlay(alignment: .trailing) {
                    if model.layout == .workspace && model.review.showingDraft {
                        DraftReview(tabs: tabs, inline: true).frame(width: 360)
                            .shadow(color: .black.opacity(0.25), radius: 8)
                    }
                }
        }
        .background(FlightDeck.field)
    }

    private func tabButton(_ tab: WorkspaceTab) -> some View {
        let selected = tabs.active.id == tab.id
        return HStack(spacing: 5) {
            Button { tabs.select(tab) } label: {
                HStack(spacing: 8) {
                    if case .browser(let browser) = tab.content, let icon = browser.favicon {
                        Image(nsImage: icon).resizable().frame(width: 14, height: 14)
                    } else {
                        Image(systemName: tab.symbol)
                            .foregroundStyle(tab.symbol == "atom" ? FlightDeck.working : selected ? FlightDeck.text : FlightDeck.muted)
                    }
                    Text(tab.title).lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: 140)
                    if case .files(let url?) = tab.content,
                       model.repository?.changed.contains(url.resolvingSymlinksInPath().path) == true {
                        Circle().fill(FlightDeck.warning).frame(width: 6, height: 6).accessibilityLabel("Modified")
                    }
                    if case .changes = tab.content, model.review.pending > 0 || !model.annotations.isEmpty {
                        Text("\(model.review.pending > 0 ? model.review.pending : model.annotations.count)").foregroundStyle(FlightDeck.accent)
                    }
                }
                .padding(.leading, 12)
                .frame(height: 35)
                .contentShape(Rectangle())
            }
            .accessibilityLabel(tab.title)
            .accessibilityAction(named: "Close tab") { tabs.close(tab) }
            .accessibilityAddTraits(selected ? .isSelected : [])
            .help(tab.location)
            Button { tabs.close(tab) } label: {
                Image(systemName: "xmark").font(FlightDeck.TypeScale.caption).frame(width: 20, height: 28)
            }
            .opacity(hovered == tab.id ? 1 : 0)
            .allowsHitTesting(hovered == tab.id)
            .help("Close \(tab.title)")
            .accessibilityLabel("Close \(tab.title)")
        }
        .buttonStyle(.plain)
        .foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
        .background(selected ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .onHover { inside in
            if inside { hovered = tab.id } else if hovered == tab.id { hovered = nil }
        }
        .overlay(MiddleClick { tabs.close(tab) })
        .simultaneousGesture(TapGesture(count: 2).onEnded {
            model.toggleWorkspaceFocus()
        })
        .draggable(tab.id.uuidString)
        .dropDestination(for: String.self) { values, _ in
            guard let first = values.first, let id = UUID(uuidString: first) else { return false }
            tabs.reorder(id, to: tab.id)
            return true
        }
        .contextMenu {
            Button("Close Tab") { tabs.close(tab) }
            if case .browser(let browser) = tab.content, let url = browser.webView.url,
               BrowserModel.allowed(url) {
                Button("Open Address in New Tab") { tabs.newBrowser(url) }
            }
            Button("Close Tabs to the Right") { tabs.closeToRight(of: tab) }
                .disabled(tabs.items.last?.id == tab.id)
            Button("Close Other Tabs") {
                tabs.select(tab)
                for other in tabs.items where other.id != tab.id { tabs.close(other) }
            }
        }
    }

    @ViewBuilder
    private var content: some View {
        switch tabs.active.content {
        case .browser(let browser): BrowserPane(tabID: tabs.active.id, browser: browser)
        case .files(let url): FilePane(tabID: tabs.active.id, file: url)
        case .app: MacWindowPane(tabID: tabs.active.id, window: tabs.appWindow)
        case .changes: ChangesPane(tabs: tabs)
        }
    }
}
