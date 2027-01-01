import SwiftUI

@MainActor
final class PageWritingControls: ObservableObject {
    weak var view: PageTextView?
    @Published var linking = false
    private var target = NSRange()
    private var label = ""

    func startLink(trigger: NSRange? = nil) {
        guard let view else { return }
        target = trigger ?? view.selectedRange()
        label = trigger == nil ? (view.string as NSString).substring(with: target) : ""
        linking = true
    }

    func insert(_ choice: PageLinkChoice) {
        guard let view, NSMaxRange(target) <= view.string.utf16.count else { return }
        linking = false
        let replacement = choice.replacement(in: view.string, range: target, label: label)
        view.apply(PageEdit(range: target, text: replacement))
    }
}

struct PageWritingBar: View {
    @ObservedObject var controls: PageWritingControls
    let scope: LibraryScope?
    let page: UUID?

    var body: some View {
        HStack(spacing: 4) {
            command("Heading", "textformat.size.larger") { $0.prefix("## ") }
            command("Bold", "bold") { $0.wrap("**") }
            command("Italic", "italic") { $0.wrap("*") }
            command("Inline code", "chevron.left.forwardslash.chevron.right") { $0.wrap("`") }
            Divider().frame(height: 15)
            command("Bulleted list", "list.bullet") { $0.prefix("- ") }
            command("Checklist", "checklist") { $0.prefix("- [ ] ") }
            command("Quote", "text.quote") { $0.prefix("> ") }
            if let scope, let page {
                Divider().frame(height: 15)
                Button { controls.startLink() } label: {
                    Label("Link page", systemImage: "link").fixedSize()
                }
                .buttonStyle(ControlStyle(size: .compact))
                .help("Link a page in this base or type [[")
                .popover(isPresented: $controls.linking, arrowEdge: .bottom) {
                    PageLinkPicker(scope: scope, current: page, choose: controls.insert)
                }
                .onChange(of: controls.linking) {
                    if !controls.linking, let view = controls.view {
                        view.window?.makeFirstResponder(view)
                    }
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .foregroundStyle(FlightDeck.muted)
    }

    private func command(_ title: String, _ symbol: String, apply: @escaping (PageTextView) -> Void) -> some View {
        Button {
            if let view = controls.view { apply(view) }
        } label: {
            Image(systemName: symbol)
        }.iconControl(title, size: .compact)
    }
}

private struct PageLinkPicker: View {
    let scope: LibraryScope
    let current: UUID
    let choose: (PageLinkChoice) -> Void
    @State private var query = ""
    @State private var index = 0
    @FocusState private var focused: Bool

    var body: some View {
        let matches = PageLinkChoice.matches(in: scope, excluding: current, query: query)
        VStack(spacing: 0) {
            SearchField(prompt: "Find a page", icon: "magnifyingglass", query: $query, focused: $focused) { key in
                guard !matches.isEmpty else { return }
                if key == .return {
                    if matches.indices.contains(index) { choose(matches[index]) }
                } else {
                    index = min(matches.count - 1, max(0, index + (key == .upArrow ? -1 : 1)))
                }
            }
            Hairline()
            if matches.isEmpty {
                Text("No matching pages in \(scope.group.name)").foregroundStyle(FlightDeck.muted).padding()
            } else {
                ScrollViewReader { reader in
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(Array(matches.enumerated()), id: \.element.id) { offset, choice in
                                Button { choose(choice) } label: {
                                    HStack {
                                        Text(verbatim: choice.name).lineLimit(1)
                                        Spacer()
                                        Text(verbatim: choice.detail).lineLimit(1).truncationMode(.middle)
                                            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                                    }
                                    .padding(.horizontal, 10).frame(height: 32).contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .background(index == offset ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 6))
                                .accessibilityAddTraits(index == offset ? .isSelected : [])
                                .id(choice.id)
                            }
                        }
                    }
                    .frame(height: CGFloat(min(matches.count, 6)) * 32).padding(6)
                    .onChange(of: index) {
                        if matches.indices.contains(index) { reader.scrollTo(matches[index].id) }
                    }
                }
            }
        }
        .onChange(of: query) { index = 0 }
        .frame(width: 350)
        .foregroundStyle(FlightDeck.text)
        .background(FlightDeck.field)
    }
}
