import SwiftUI

@MainActor
final class PageWritingControls: ObservableObject {
    weak var view: PageTextView?
    @Published var linking = false
    @Published var choosingBlock = false
    var embedding = false
    private var original = ""

    func startBlock(trigger: NSRange? = nil) {
        startLink(trigger: trigger, block: true)
    }

    func insertBlock(_ command: PageInsert) {
        guard let view, view.string == original else { linking = false; return }
        if command == .link || command == .embed {
            embedding = command == .embed
            choosingBlock = false
            return
        }
        linking = false
        if let edit = command.replacement(in: original, range: target, selected: label) { view.apply(edit) }
    }

    private var target = NSRange()
    private var label = ""

    func startLink(trigger: NSRange? = nil, block: Bool = false) {
        guard let view else { return }
        original = view.string
        embedding = false
        choosingBlock = block
        target = trigger ?? view.selectedRange()
        label = trigger == nil ? (view.string as NSString).substring(with: target) : ""
        linking = true
    }

    func insert(_ choice: PageLinkChoice, item: LibraryItem? = nil) {
        guard let view, view.string == original, NSMaxRange(target) <= view.string.utf16.count else {
            linking = false
            return
        }
        linking = false
        if embedding, let item, let page = item.page {
            let embed = page.asset == nil ? LibraryItem.markdownLink(label: item.name, filename: page.filename + "#preview")
                : page.imageLink.trimmingCharacters(in: .newlines)
            view.apply(.block(in: view.string, range: target, prefix: embed, content: "", suffix: ""))
            return
        }
        let replacement = choice.replacement(in: view.string, range: target, label: label)
        view.apply(PageEdit(range: target, text: replacement))
    }
}

struct PageWritingBar: View {
    @ObservedObject var controls: PageWritingControls
    let scope: LibraryScope?
    let page: UUID?
    let create: (String) -> LibraryItem?
    let selected: Bool

    var body: some View {
        HStack(spacing: 4) {
            Button { controls.startBlock() } label: { Image(systemName: "plus") }
                .iconControl("Insert block or type / on a blank line", size: .compact)
                .popover(isPresented: $controls.linking, arrowEdge: .bottom) {
                    if controls.choosingBlock {
                        BlockPicker(inBase: scope != nil, choose: controls.insertBlock)
                    } else if let scope, let page {
                        PageLinkPicker(scope: scope, current: page, embed: controls.embedding,
                                       create: create) { choice in
                            controls.insert(choice, item: scope.tree.pages[choice.id])
                        }
                    }
                }
                .onChange(of: controls.linking) {
                    if !controls.linking, let view = controls.view {
                        view.window?.makeFirstResponder(view)
                    }
                }
            Divider().frame(height: 15)
            Menu {
                Button("Body") { style(0) }
                Divider()
                ForEach(1...6, id: \.self) { level in
                    Button("Heading \(level)") { style(level) }
                }
            } label: {
                Label("Style", systemImage: "textformat")
            }
            .fixedSize()
            .menuStyle(.borderlessButton)
            .help("Paragraph style")
            .accessibilityLabel("Paragraph style")
            command("Bold", "bold") { $0.wrap("**") }
            command("Italic", "italic") { $0.wrap("*") }
            command("Inline code", "chevron.left.forwardslash.chevron.right") { $0.wrap("`") }
            Divider().frame(height: 15)
            command("Bulleted list", "list.bullet") { $0.prefix("- ") }
            command("Checklist", "checklist") { $0.prefix("- [ ] ") }
            command("Quote", "text.quote") { $0.prefix("> ") }
            if scope != nil {
                Button { controls.startLink() } label: { Image(systemName: "link") }
                    .iconControl("Link page or type [[", size: .compact)
            }
            if selected {
                Divider().frame(height: 15)
                command("Strikethrough", "strikethrough") { $0.wrap("~~") }
                command("Code block", "text.square") { view in
                    let range = view.selectedRange()
                    let text = (view.string as NSString).substring(with: range)
                    if let edit = PageInsert.code.replacement(in: view.string, range: range, selected: text) {
                        view.apply(edit)
                    }
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .foregroundStyle(FlightDeck.muted)
    }

    private func style(_ level: Int) {
        guard let view = controls.view else { return }
        if let edit = PageEdit.heading(view.string, view.selectedRange(), level: level) { view.apply(edit) }
        else { view.window?.makeFirstResponder(view) }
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
    let embed: Bool
    let create: (String) -> LibraryItem?
    let choose: (PageLinkChoice) -> Void
    @State private var query = ""
    @State private var index = 0
    @FocusState private var focused: Bool

    var body: some View {
        let matches = PageLinkChoice.matches(in: scope, excluding: current, query: query)
        let name = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let canCreate = !embed && !name.isEmpty && name.count <= 100 && !name.contains(where: \.isNewline) &&
            !scope.members.contains { $0.name.localizedCaseInsensitiveCompare(name) == .orderedSame }
        let count = matches.count + (canCreate ? 1 : 0)
        VStack(spacing: 0) {
            SearchField(prompt: embed ? "Insert from this base" : "Find or create a page", icon: "magnifyingglass", query: $query, focused: $focused) { key in
                guard count > 0 else { return }
                if key == .return {
                    if matches.indices.contains(index) { choose(matches[index]) }
                    else if canCreate { createLink(name) }
                } else {
                    index = min(count - 1, max(0, index + (key == .upArrow ? -1 : 1)))
                }
            }
            Hairline()
            if count == 0 {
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
            if canCreate {
                Button { createLink(name) } label: {
                    Label("Create “\(name)”", systemImage: "plus").lineLimit(1)
                        .padding(.horizontal, 10).frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .background(index == matches.count ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 6))
                .padding(6)
            }
        }
        .onAppear { focused = true }
        .onChange(of: query) { index = 0 }
        .frame(width: 350)
        .foregroundStyle(FlightDeck.text)
        .background(FlightDeck.field)
    }

    private func createLink(_ name: String) {
        guard let item = create(name), let page = item.page else { return }
        choose(PageLinkChoice(id: page.id, name: item.name, detail: scope.group.name, filename: page.filename))
    }
}
