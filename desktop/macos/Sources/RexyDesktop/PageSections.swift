import SwiftUI

/// A visit owns its position. Scrolling must not invalidate the Library or rebuild the page.
@MainActor
final class PagePlace: ObservableObject {
    var offset = 0
    @Published private(set) var request = 0

    func jump(to offset: Int) {
        self.offset = offset
        request &+= 1
    }
}

struct PageSection: Identifiable {
    let id: Int
    let level: Int
    let title: String
    let number: Int

    static func outline(_ source: String) -> [Self] {
        var sections = [Self]()
        for part in PagePart.parse(source) {
            guard case .markdown(let body) = part.kind, body.first == "#" else { continue }
            let line = body.prefix(while: { !$0.isNewline })
            guard let match = line.wholeMatch(of: #/(#{1,6}) +(.+?)(?: +#+)? */#) else { continue }
            let title = match.2.trimmingCharacters(in: .whitespaces)
            guard !title.isEmpty else { continue }
            sections.append(Self(id: part.id, level: match.1.count, title: title, number: sections.count + 1))
        }
        return sections
    }
}

struct PageSections: View {
    let source: String
    let position: () -> Int
    let jump: (Int) -> Void
    @State private var showing = false

    var body: some View {
        Button { showing.toggle() } label: {
            Label("Sections", systemImage: "text.alignleft")
        }
        .fixedSize()
        .help("Jump to a heading on this page")
        .popover(isPresented: $showing) {
            SectionPicker(source: source, offset: position()) { offset in
                showing = false
                jump(offset)
            }
        }
    }
}

private struct SectionPicker: View {
    let source: String
    let offset: Int
    let choose: (Int) -> Void
    @State private var sections = [PageSection]()
    @State private var query = ""
    @State private var index = 0
    @FocusState private var focused: Bool

    var body: some View {
        let term = query.trimmingCharacters(in: .whitespaces)
        let matches = term.isEmpty ? sections : sections.filter { $0.title.localizedStandardContains(term) }
        let current = sections.last { $0.id <= offset }?.id
        VStack(spacing: 0) {
            SearchField(prompt: "Find a heading", icon: "magnifyingglass", query: $query, focused: $focused) { key in
                guard !matches.isEmpty else { return }
                if key == .return {
                    if matches.indices.contains(index) { choose(matches[index].id) }
                } else {
                    index = min(matches.count - 1, max(0, index + (key == .upArrow ? -1 : 1)))
                }
            }
            Hairline()
            if matches.isEmpty {
                Text(sections.isEmpty ? "Add headings to navigate this page." : "No matching headings")
                    .foregroundStyle(FlightDeck.muted).padding()
            } else {
                ScrollViewReader { reader in
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(Array(matches.enumerated()), id: \.element.id) { row, entry in
                                Button { choose(entry.id) } label: {
                                    HStack {
                                        Text("\(entry.number)").monospacedDigit().foregroundStyle(FlightDeck.muted)
                                        Text(verbatim: entry.title).lineLimit(1)
                                            .padding(.leading, CGFloat(entry.level - 1) * 8)
                                        Spacer()
                                        if entry.id == current {
                                            Image(systemName: "checkmark").foregroundStyle(FlightDeck.accent)
                                                .accessibilityLabel("Current section")
                                        }
                                    }
                                    .padding(.horizontal, 10).frame(height: 32).contentShape(Rectangle())
                                }
                                .buttonStyle(ControlStyle(size: .compact))
                                .background(row == index ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 6))
                                .accessibilityAddTraits(row == index ? .isSelected : [])
                                .help(entry.title)
                                .id(entry.id)
                            }
                        }
                    }
                    .frame(height: CGFloat(min(matches.count, 8)) * 32).padding(6)
                    .onChange(of: index, initial: true) {
                        if matches.indices.contains(index) { reader.scrollTo(matches[index].id) }
                    }
                }
            }
            Hairline()
            Button { choose(0) } label: {
                Label("Top of page", systemImage: "arrow.up.to.line")
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 10)
            }
            .buttonStyle(ControlStyle(size: .compact)).padding(6)
        }
        .font(FlightDeck.TypeScale.interface)
        .foregroundStyle(FlightDeck.text)
        .frame(width: 336)
        .background(FlightDeck.field)
        .onAppear {
            focused = true
            sections = PageSection.outline(source)
            index = sections.lastIndex { $0.id <= offset } ?? 0
        }
        .onChange(of: query) { index = 0 }
    }
}
