import SwiftUI

struct InspectorWorkspace: View {
    @EnvironmentObject private var model: DesktopModel
    let tabs: WorkspaceTabs

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                ScrollViewReader { reader in
                    ScrollView(.horizontal) {
                        HStack(spacing: 3) {
                            ForEach(tabs.items) { tab in
                                tabButton(tab).id(tab.id)
                            }
                        }
                    }
                    .frame(height: 32)
                    .scrollIndicators(.hidden)
                    .onChange(of: tabs.active.id, initial: true) {
                        reader.scrollTo(tabs.active.id, anchor: .center)
                    }
                }
                Menu {
                    Button("Browser Tab") { tabs.newBrowser() }
                    Button("Files") { tabs.show(.files(nil)) }
                    Button("Open File…") { model.chooseFile() }
                    Button("App Window") { tabs.show(.app) }
                    Button("Changes") { tabs.show(.changes) }
                } label: { Image(systemName: "plus") }
                .menuStyle(.borderlessButton)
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
            .frame(height: 52)
            Divider()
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
                    Text(tab.title).lineLimit(1).frame(maxWidth: 140)
                    if case .changes = tab.content, model.review.pending > 0 || !model.annotations.isEmpty {
                        Text("\(model.review.pending > 0 ? model.review.pending : model.annotations.count)").foregroundStyle(FlightDeck.accent)
                    }
                }
                .padding(.leading, 9)
                .frame(height: 32)
                .contentShape(Rectangle())
            }
            .accessibilityAddTraits(selected ? .isSelected : [])
            .help(tab.title)
            Button { tabs.close(tab) } label: {
                Image(systemName: "xmark").font(.caption2).frame(width: 20, height: 28)
            }
            .help("Close \(tab.title)")
            .accessibilityLabel("Close \(tab.title)")
        }
        .buttonStyle(.plain)
        .foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
        .background(selected ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 8))
        .contextMenu {
            Button("Close Tab") { tabs.close(tab) }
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
