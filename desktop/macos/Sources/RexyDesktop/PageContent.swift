import SwiftUI
import RexyClient

/// Authoring shortcuts, checkboxes and relationships all ignore fenced examples.
struct PageFence {
    private var delimiter: Substring?

    var inside: Bool { delimiter != nil }

    mutating func consumes(_ line: Substring) -> Bool {
        let code = line.drop(while: { $0 == " " })
        if let delimiter {
            if code.hasPrefix(delimiter), code.dropFirst(delimiter.count).allSatisfy({ $0.isWhitespace || $0 == delimiter.first }) {
                self.delimiter = nil
            }
            return true
        }
        guard code.hasPrefix("```") || code.hasPrefix("~~~") else { return false }
        delimiter = code.prefix(while: { $0 == code.first })
        return true
    }
}

/// Positions refer to UTF-16 in the original file, including its line endings.
/// Only whole lines outside code can edit a task or embed another saved page.
struct PagePart: Identifiable {
    enum Kind: Equatable {
        case markdown(String)
        case task(String, Bool)
        case preview(UUID, asset: String?)
    }
    let id: Int
    let kind: Kind

    static func parse(_ source: String) -> [Self] {
        var parts = [Self]()
        var cursor = source.startIndex
        var start = cursor
        var offset = 0
        var section = 0
        var fence = PageFence()
        func emit() {
            let text = source[start..<cursor].trimmingCharacters(in: .newlines)
            if !text.isEmpty { parts.append(Self(id: section, kind: .markdown(text))) }
        }
        while cursor < source.endIndex {
            let line = source[cursor...].prefix(while: { !$0.isNewline })
            var end = line.endIndex
            if end != source.endIndex { end = source.index(after: end) }
            var part: Kind?
            var heading = false
            if fence.consumes(line) {
                offset += source[cursor..<end].utf16.count
                cursor = end
                continue
            }
            if line.hasPrefix("#") {
                heading = line.drop(while: { $0 == "#" }).first == " "
            } else if let task = line.wholeMatch(of: #/[-*] \[([ xX])\] (.+)/#) {
                part = .task(String(task.2), task.1 != " ")
            } else if let link = line.wholeMatch(of: #/\[.*\]\((?:\.\/)?([a-fA-F0-9-]{36})\.md#preview\)/#),
                      let id = UUID(uuidString: String(link.1)) {
                part = .preview(id, asset: nil)
            } else if let link = line.wholeMatch(of: #/!\[.*\]\(assets\/(([a-fA-F0-9-]{36})\.(?:png|jpeg|webp|gif))\)/#),
                      let id = UUID(uuidString: String(link.2)) {
                part = .preview(id, asset: String(link.1))
            }
            if heading || part != nil {
                emit()
                start = cursor
                section = offset
            }
            if let part { parts.append(Self(id: offset, kind: part)) }
            offset += source[cursor..<end].utf16.count
            cursor = end
            if part != nil {
                start = cursor
                section = offset
            }
        }
        emit()
        return parts
    }

    func toggle(in source: String) -> PageEdit? {
        guard case .task(let label, let checked) = kind,
              let start = Range(NSRange(location: id, length: 0), in: source)?.lowerBound else { return nil }
        let line = source[start...].prefix(while: { !$0.isNewline })
        guard let task = line.wholeMatch(of: #/[-*] \[([ xX])\] (.+)/#),
              task.2 == label, (task.1 != " ") == checked else { return nil }
        return PageEdit(range: NSRange(location: id + 3, length: 1), text: checked ? " " : "x")
    }
}

struct PageContent: View {
    let source: String
    let fonts: FlightDeck.TypeScale.Conversation
    let tree: PageTree
    @ObservedObject var place: PagePlace
    @Namespace private var viewport
    let open: (UUID) -> Void
    var toggle: ((PageEdit) -> Void)?
    @State private var parts = [PagePart]()
    @State private var rendered = [Int: ReplyDocument]()

    var body: some View {
        ScrollViewReader { reader in
            ScrollView {
                VStack(alignment: .leading, spacing: fonts.size) {
                    ForEach(parts) { part in
                        Group {
                            switch part.kind {
                            case .markdown:
                                if let document = rendered[part.id] {
                                    PageReadingBody(document: document, fonts: fonts, openPage: open)
                                }
                            case .task(let label, let checked):
                                Toggle(isOn: Binding(get: { checked }, set: { _ in
                                    if let edit = part.toggle(in: source) { toggle?(edit) }
                                })) {
                                    Text(verbatim: label).font(fonts.body).strikethrough(checked)
                                }
                                .toggleStyle(.checkbox).disabled(toggle == nil)
                            case .preview(let id, let asset):
                                if let item = tree.pages[id], item.page?.asset == asset {
                                    PageEmbed(item: item) { open(id) }
                                } else {
                                    Label("Unavailable in this base", systemImage: "link.badge.plus")
                                        .foregroundStyle(FlightDeck.muted)
                                }
                            }
                        }
                        .id(part.id)
                        .onGeometryChange(for: Bool.self) { proxy in
                            let frame = proxy.frame(in: .named(viewport))
                            return frame.minY <= 1 && frame.maxY > 1
                        } action: { atTop in
                            if atTop { place.offset = part.id }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .coordinateSpace(name: viewport)
            .measureScrolling(.libraryScroll)
            .onChange(of: place.request) {
                reveal(place.offset, in: reader)
            }
            .task(id: source) {
                let span = DesktopTelemetry.begin(.pagePreview)
                let restore = parts.isEmpty ? place.offset : 0
                parts = PagePart.parse(source)
                prepare()
                span?.end([.blocks: parts.count])
                if restore > 0 {
                    await Task.yield()
                    if !Task.isCancelled { reveal(restore, in: reader) }
                }
            }
            .onChange(of: fonts.size) { prepare() }
        }
    }

    private func reveal(_ offset: Int, in reader: ScrollViewProxy) {
        guard let part = parts.last(where: { $0.id <= offset }) ?? parts.first else { return }
        reader.scrollTo(part.id, anchor: .top)
        place.offset = part.id
    }

    private func prepare() {
        var result = [Int: ReplyDocument]()
        for part in parts {
            if case .markdown(let text) = part.kind {
                result[part.id] = ReplyDocument(text: text, fonts: fonts, project: nil, pageLinks: true)
            }
        }
        rendered = result
    }
}

private struct PageEmbed: View {
    @EnvironmentObject private var model: DesktopModel
    let item: LibraryItem
    let open: () -> Void
    @State private var image: NSImage?

    var body: some View {
        Button(action: open) {
            VStack(alignment: .leading, spacing: 8) {
                Label(item.name, systemImage: item.kind.symbol).font(FlightDeck.TypeScale.label)
                if item.kind == .image {
                    if let image {
                        Image(nsImage: image).resizable().scaledToFit()
                            .frame(maxWidth: image.size.width, maxHeight: min(240, image.size.height))
                    } else { Text("Image unavailable").foregroundStyle(FlightDeck.muted) }
                } else {
                    Text(verbatim: String(item.text.prefix(500))).lineLimit(4)
                        .multilineTextAlignment(.leading).foregroundStyle(FlightDeck.muted)
                }
            }
            .padding(12).frame(maxWidth: .infinity, alignment: .leading)
            .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 8))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .task(id: item.page?.revision) {
            image = nil
            if item.kind == .image, let data = try? await model.libraryImage(item, origin: nil), !Task.isCancelled {
                image = Annotation(tabID: UUID(), image: data, label: item.name).previewImage
            }
        }
    }
}
