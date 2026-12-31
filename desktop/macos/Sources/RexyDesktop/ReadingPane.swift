import RexyClient
import SwiftUI

/// The owning conversation supplies the message. Tab history stores only its
/// event number and the first visible block, even when a tab is reopened.
@MainActor
@Observable
final class ReadingLocation {
    let sequence: Int64
    @ObservationIgnored var block: Int?
    #if DEBUG
    @ObservationIgnored var measurement: ReadingMeasurement?
    @ObservationIgnored var resize: DesktopSpan?
    #endif
    var title: String
    private(set) var jumpID = UUID()
    var preparedThrough = 0

    func jump(to block: Int) {
        self.block = block
        jumpID = UUID()
    }

    init(_ sequence: Int64, block: Int? = nil) {
        self.sequence = sequence
        self.block = block
        self.title = "Reply \(sequence)"
    }

    // Restored tabs store no title. A bounded excerpt gives inactive tabs
    // a name without loading every complete reply into the formatting cache.
    func restoreTitle(from rows: [ConversationRow]) {
        guard let text = reply(in: rows)?.text else { return }
        let fonts = FlightDeck.TypeScale.Conversation(size: FlightDeck.TypeScale.Conversation.defaultSize)
        updateTitle(from: ReplyDocument(text: String(text.prefix(1024)), fonts: fonts, project: nil))
    }

    func updateTitle(from document: ReplyDocument) {
        if let heading = document.headings.first {
            title = String(heading.title.prefix(72))
        } else if case .paragraph(let value) = document.blocks.first,
                  let paragraph = document.formatted[value] {
            title = String(paragraph.characters.prefix(60).prefix { !$0.isNewline })
        }
    }

    func reply(in rows: [ConversationRow]) -> (text: String, operations: [Event])? {
        guard let index = rows.firstIndex(where: { $0.id == sequence }),
              rows[index].first.kind == "assistant",
              let text = rows[index].first.text, !text.isEmpty else { return nil }
        return (text, index > 0 ? rows[index - 1].operations : [])
    }
}

extension DesktopModel {
    func showPassage(_ sequence: Int64, section: Int?) {
        guard let chat = activeChat else { return }
        messageLocation = .init(session: chat.id, sequence: sequence, project: chat.url.path,
                                target: .reading(section: section))
    }

    func readReply(_ sequence: Int64, block: Int? = nil) {
        let location = ReadingLocation(sequence, block: block)
        guard location.reply(in: transcript.rows) != nil else { return }
        // Preserve the passage while splitting the window reflows the chat.
        if layout == .chat, let block { showPassage(sequence, section: block) }
        tabs.show(.reading(location))
        revealWorkspace()
    }
}

struct ReadingPane: View {
    static let pageInset: CGFloat = 28
    @EnvironmentObject private var model: DesktopModel
    @AppStorage("desktop.bodySize") private var bodySize = FlightDeck.TypeScale.Conversation.defaultSize
    let location: ReadingLocation

    var body: some View {
        if let reply = location.reply(in: model.transcript.rows) {
            let fonts = FlightDeck.TypeScale.Conversation(size: bodySize)
            let document = model.replyCache.document(reply.text, fonts: fonts, project: model.hasProject ? model.root : nil)
            ReadingPage(location: location, document: document, fonts: fonts, text: reply.text, operations: reply.operations)
        } else if model.loadingTranscript && !model.disconnected {
            ProgressView("Loading reply…").frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ContentUnavailableView("Reply unavailable", systemImage: "book.closed")
        }
    }
}

struct ReadingPage: View {
    @EnvironmentObject private var model: DesktopModel
    let location: ReadingLocation
    let document: ReplyDocument
    let fonts: FlightDeck.TypeScale.Conversation
    let text: String
    let operations: [Event]
    @State private var top: Int?
    @State private var copied = false
    @State private var scrolling = false
    @State private var restoreBlock: Int?

    init(location: ReadingLocation, document: ReplyDocument, fonts: FlightDeck.TypeScale.Conversation,
         text: String, operations: [Event]) {
        self.location = location
        self.document = document
        self.fonts = fonts
        self.text = text
        self.operations = operations
        let saved = location.block.flatMap { document.blocks.indices.contains($0) ? $0 : nil }
        _restoreBlock = State(initialValue: saved)
        _top = State(initialValue: saved)
    }

    private var current: Int? {
        document.headings.last { $0.id <= (top ?? 0) }?.id
    }

    var body: some View {
        GeometryReader { geometry in
            let wide = geometry.size.width >= 880 && document.headings.count > 1
            VStack(spacing: 0) {
                toolbar(wide: wide)
                Hairline()
                HStack(spacing: 0) {
                    if wide {
                        outline
                        FlightDeck.rule.frame(width: 1)
                    }
                    page(width: geometry.size.width)
                        .onChange(of: location.jumpID) {
                            if let block = location.block, document.blocks.indices.contains(block) {
                                restoreBlock = block
                                top = block
                            }
                        }
                }
            }
        }
        .background(FlightDeck.background)
        .onAppear {
            location.updateTitle(from: document)
            #if DEBUG
            if location.measurement == nil { location.measurement = ReadingMeasurement(target: restoreBlock) }
            #endif
        }
        #if DEBUG
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { _ in
            location.resize?.end([.cancelled: 0])
            location.resize = nil
        }
        .onDisappear {
            location.resize?.end([.cancelled: 1])
            location.resize = nil
            location.measurement?.interrupt()
            location.measurement = nil
        }
        #endif
    }

    private func toolbar(wide: Bool) -> some View {
        HStack(spacing: 16) {
            if !wide && document.headings.count > 1 {
                let menu = SectionsMenu(document: document, current: current, showsTitle: true, jump: jump)
                ViewThatFits(in: .horizontal) {
                    menu.fixedSize()
                    menu
                }
                .layoutPriority(-1)
            } else {
                Text("Reading view").font(FlightDeck.TypeScale.label)
            }
            Spacer(minLength: 0)
            Button {
                model.showPassage(location.sequence, section: current)
                model.revealConversation()
            } label: { Label("Show in chat", systemImage: "bubble.left") }
            .help("Show the original reply in chat")
            Button {
                NSPasteboard.general.clearContents()
                copied = NSPasteboard.general.setString(text, forType: .string)
            } label: {
                Image(systemName: copied ? "checkmark" : "square.on.square")
            }
            .accessibilityLabel(copied ? "Copied reply" : "Copy full reply")
            .help("Copy the full reply as Markdown")
            .task(id: copied) {
                guard copied else { return }
                try? await Task.sleep(for: .seconds(2))
                copied = false
            }
        }
        .buttonStyle(ControlStyle())
        .font(FlightDeck.TypeScale.interface)
        .foregroundStyle(FlightDeck.muted)
        .padding(.horizontal, FlightDeck.Spacing.panel)
        .frame(height: FlightDeck.Spacing.footer)
        .background(FlightDeck.field)
    }

    private func jump(_ id: Int) { location.jump(to: id) }

    private var outline: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 4) {
                Button("Sections") { jump(0) }
                    .font(FlightDeck.TypeScale.label)
                    .padding(8)
                    .help("Back to top")
                ForEach(document.headings) { heading in
                    let selected = current == heading.id
                    Button { jump(heading.id) } label: {
                        Text(verbatim: heading.label)
                            .padding(.leading, heading.nested ? 12 : 0)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(8)
                            .background(selected ? FlightDeck.active : .clear,
                                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                            .contentShape(Rectangle())
                    }
                    .foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
                    .accessibilityAddTraits(selected ? .isSelected : [])
                }
            }
            .buttonStyle(.plain)
            .font(FlightDeck.TypeScale.interface)
            .padding(FlightDeck.Spacing.row)
        }
        .frame(width: 224)
        .background(FlightDeck.field)
    }

    // Only the unmeasured placeholders observe this cursor. Each pass
    // starts after the previous one, so slow frames cannot queue up work.
    private func prepare() async {
        while location.preparedThrough < document.blocks.count {
            await Task.yield()
            guard !Task.isCancelled else { return }
            location.preparedThrough += 12
        }
    }

    private func page(width: CGFloat) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: fonts.size) {
                    ReplyBlocks(document: document, fonts: fonts, model: model,
                                sequence: location.sequence, allowReview: false, reading: true,
                                reader: location, restoreBlock: restoreBlock, readerWidth: width)
                        .equatable()
                        // Cancel offscreen work during gestures. The viewport
                        // can still reveal any passage immediately.
                        .task(id: scrolling) {
                            if !scrolling { await prepare() }
                        }
                    if !document.sources.isEmpty {
                        ReplySources(sources: document.sources, operations: operations)
                    }
                }
                .font(fonts.body)
                .lineSpacing(fonts.lineSpacing + 1)
                .textSelection(.enabled)
                .frame(maxWidth: 700, alignment: .leading)
                .padding(.horizontal, 24)
                .padding(.bottom, ReadingPane.pageInset)
                .frame(maxWidth: .infinity)
                .onGeometryChange(for: Bool.self) { $0.size.width > 0 } action: { ready in
                    if ready, let restoreBlock, restoreBlock > 0 {
                        proxy.scrollTo(restoreBlock, anchor: .top)
                    }
                }
            }
            .scrollPosition(id: $top, anchor: .top)
            .measureScrolling(.readerScroll)
            .trackReading($scrolling)
            .onDisappear { location.preparedThrough = 0 }
        }
    }
}

struct ReaderPassage<Content: View>: View {
    let range: Range<Int>
    let target: Int
    let location: ReadingLocation
    let document: ReplyDocument
    let width: CGFloat
    @ViewBuilder let content: () -> Content
    @State private var mounted = false

    var body: some View {
        let cached = document.readerHeight(range, width: width)
        // Never rely on an estimate above a requested destination. A change
        // in height there would displace the heading during a gesture.
        if mounted || range.contains(target) ||
            (cached == nil && range.lowerBound < target) || range.lowerBound < location.preparedThrough {
            content()
                .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
                    guard size.height > 0, size.width > 0 else { return }
                    if !mounted { mounted = true }
                    document.recordReaderHeight(size.height, range: range, width: width)
                    #if DEBUG
                    location.measurement?.laidOut(range, total: document.blocks.count)
                    #endif
                }
        } else {
            Color.clear.frame(height: cached ?? CGFloat(range.count) * 92)
                .onGeometryChange(for: Bool.self) { proxy in
                    let frame = proxy.frame(in: .scrollView)
                    let height = proxy.bounds(of: .scrollView)?.height ?? 0
                    return frame.maxY >= -450 && frame.minY <= height + 450
                } action: { near in
                    if near { mounted = true }
                }
                #if DEBUG
                .onGeometryChange(for: Bool.self) { $0.size.width > 0 } action: { ready in
                    if ready, cached != nil {
                        location.measurement?.laidOut(range, total: document.blocks.count, cached: true)
                    }
                }
                #endif
        }
    }
}
