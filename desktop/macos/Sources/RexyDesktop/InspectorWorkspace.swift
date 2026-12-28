import SwiftUI

struct InspectorWorkspace: View {
    @EnvironmentObject private var model: DesktopModel
    let tabs: WorkspaceTabs

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 4) {
                        ForEach(tabs.items) { tab in tabButton(tab) }
                    }
                    .fixedSize(horizontal: true, vertical: false)
                    HStack {
                        tabButton(tabs.active)
                        Menu {
                            ForEach(tabs.items) { tab in
                                Button { tabs.select(tab) } label: {
                                    Label(tab.title, systemImage: tab.id == tabs.active.id ? "checkmark" : tab.symbol)
                                }
                            }
                        } label: {
                            Label("\(tabs.items.count) tabs", systemImage: "square.on.square")
                        }
                        .menuStyle(.borderlessButton).tint(FlightDeck.muted).fixedSize()
                        .help("Switch workspace tabs")
                    }
                }
                Spacer(minLength: 0)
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
                Button {
                    model.layout = model.layout == .workspace ? .split : .workspace
                } label: {
                    Image(systemName: model.layout == .workspace
                          ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right")
                }
                .buttonStyle(.plain)
                .help(model.layout == .workspace ? "Restore panels" : "Expand workspace")
            }
            .padding(.leading, 8)
            .padding(.trailing, 16)
            .frame(height: FlightDeck.Spacing.header).background(TitleDragArea())
            Hairline()
            content.id(tabs.active.id)
        }
        .background(FlightDeck.field)
    }

    private func tabButton(_ tab: WorkspaceTab) -> some View {
        let selected = tabs.active.id == tab.id
        return HStack(spacing: 5) {
            Button { tabs.select(tab) } label: {
                HStack(spacing: 6) {
                    Image(systemName: tab.symbol)
                        .foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
                    Text(tab.title).lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: 125)
                    if case .changes = tab.content, model.review.pending > 0 || !model.annotations.isEmpty {
                        Text("\(model.review.pending > 0 ? model.review.pending : model.annotations.count)").foregroundStyle(FlightDeck.accent)
                    }
                }
                .padding(.leading, 9)
                .frame(height: 32)
                .contentShape(Rectangle())
            }
            .accessibilityLabel(tab.title)
            .accessibilityAddTraits(selected ? .isSelected : [])
            .help(tab.location)
            Button { tabs.close(tab) } label: {
                Image(systemName: "xmark").font(.caption2).frame(width: 20, height: 28)
            }
            .help("Close \(tab.title)")
            .accessibilityLabel("Close \(tab.title)")
        }
        .buttonStyle(.plain)
        .foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
        .background(selected ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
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
        case .files(let url): FilePane(file: url)
        case .app: MacWindowPane(tabID: tabs.active.id, window: tabs.appWindow)
        case .changes: ChangesPane(tabs: tabs)
        }
    }
}
