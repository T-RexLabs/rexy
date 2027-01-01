import RexyClient
import SwiftUI

/// The owning conversation supplies the message. Tab history stores only its
/// event number and the first visible block, even when a tab is reopened.
@MainActor
@Observable
final class ReadingLocation {
    static let estimatedBlockHeight: CGFloat = 92
    let sequence: Int64
    @ObservationIgnored var block: Int?
    #if DEBUG
    @ObservationIgnored var measurement: ReadingMeasurement?
    @ObservationIgnored var resize: DesktopSpan?
    #endif
    var title: String
    private(set) var jumpID = UUID()
    var preparedThrough = 0
    var positioned = false
    var scrolling = false
    // Keep the measured line length across focus changes. The viewport
    // includes scroll bars and padding, the text column excludes both.
    struct SplitSize: Equatable {
        let viewport: CGFloat
        let column: CGFloat
    }
    @ObservationIgnored var splitSize: SplitSize?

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
    private static let outlineWidth: CGFloat = 224
    private static let maxColumn: CGFloat = 700
    @EnvironmentObject private var model: DesktopModel
    let location: ReadingLocation
    let document: ReplyDocument
    let fonts: FlightDeck.TypeScale.Conversation
    let text: String
    let operations: [Event]
    @State private var top: Int?
    @State private var copied = false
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
                    let width = geometry.size.width - (wide ? Self.outlineWidth + 1 : 0)
                    page(width: width)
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
        .task {
            // Let SwiftUI apply the initial scroll target before deciding
            // which neighbours to load. Otherwise we also build the top.
            await Task.yield()
            if !Task.isCancelled { location.positioned = true }
        }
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
        .frame(width: Self.outlineWidth)
        .background(FlightDeck.field)
    }

    // Each batch starts after the previous one. Stop advancing the
    // preparation cursor while the user is scrolling.
    private func prepare() async {
        // Yield one refresh interval to the split transition. Task.yield()
        // alone can schedule the entire first batch before the first paint.
        if location.preparedThrough == 0 {
            try? await Task.sleep(for: .milliseconds(16))
        }
        while location.preparedThrough < document.blocks.count {
            await Task.yield()
            guard !Task.isCancelled else { return }
            // Limit the first batch to one passage worth of blocks while
            // the workspace is still laying out the split.
            location.preparedThrough += location.preparedThrough == 0 ? 4 : 12
        }
    }

    private func page(width: CGFloat) -> some View {
        let expanded = model.layout == .workspace
        let split = expanded ? location.splitSize : nil
        let column = split?.column ?? Self.maxColumn
        let key = min(width, split?.viewport ?? width)
        @Bindable var location = location
        return ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: fonts.size) {
                    ReplyBlocks(document: document, fonts: fonts, model: model,
                                sequence: location.sequence, allowReview: false, reading: true,
                                reader: location, restoreBlock: restoreBlock, readerWidth: key)
                        .equatable()
                        // Cancel offscreen work during gestures. The viewport
                        // can still reveal any passage immediately.
                        .task(id: location.scrolling) {
                            if !location.scrolling { await prepare() }
                        }
                    if !document.sources.isEmpty {
                        ReplySources(sources: document.sources, operations: operations).textSelection(.enabled)
                    }
                }
                .font(fonts.body)
                .lineSpacing(fonts.lineSpacing + 1)
                .frame(maxWidth: column, alignment: .leading)
                .onGeometryChange(for: ReadingLocation.SplitSize.self) {
                    .init(viewport: width, column: $0.size.width)
                } action: { size in
                    if !expanded && size.column > 0 { location.splitSize = size }
                }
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
            .trackReading($location.scrolling)
            .onDisappear {
                location.positioned = false
                location.scrolling = false
                location.preparedThrough = 0
                location.splitSize = nil
            }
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
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @State private var visited = false
    @State private var selectable: Bool?

    var body: some View {
        let requested = range.contains(target)
        // Keep a bounded set of prepared passages around the opening
        // position. Rebuilding tables during the first gesture is expensive.
        let nearby = abs(range.lowerBound - target) < 32
        let keep = visited || requested || voiceOver ||
            (nearby && location.positioned && range.lowerBound < location.preparedThrough)
        let cached = keep ? nil : document.readerHeight(range, width: width)
        // Never rely on an estimate above a requested destination. A change
        // in height there would displace the heading during a gesture.
        if keep || (cached == nil && (range.lowerBound < target || range.lowerBound < location.preparedThrough)) {
            // The initial target is selectable before its geometry arrives.
            // Once it leaves the viewport, treat it like every other passage.
            let active = selectable ?? requested
            let moving = location.scrolling
            content()
                .environment(\.readerPreview, !active && !voiceOver)
                .onGeometryChange(for: Bool?.self) { proxy in
                    // Freeze selection while moving. The nil transition
                    // forces a fresh visibility check when motion ends.
                    guard !moving else { return nil }
                    let frame = proxy.frame(in: .scrollView)
                    let height = proxy.bounds(of: .scrollView)?.height ?? 0
                    return frame.maxY > 0 && frame.minY < height
                } action: { value in
                    guard let inView = value else { return }
                    if active != inView { selectable = inView }
                    // A later jump can move the preparation window. Keep
                    // visited tables, images and diagrams in their state.
                    if inView { visited = true }
                }
                .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
                    guard size.height > 0, size.width > 0 else { return }
                    // Preserve the destination when the user jumps again.
                    if requested { visited = true }
                    document.recordReaderHeight(size.height, range: range, width: width)
                    #if DEBUG
                    location.measurement?.laidOut(range, total: document.blocks.count)
                    #endif
                }
        } else {
            let positioned = location.positioned
            Color.clear.frame(height: cached ?? CGFloat(range.count) * ReadingLocation.estimatedBlockHeight)
                .onGeometryChange(for: Bool.self) { proxy in
                    guard positioned else { return false }
                    let frame = proxy.frame(in: .scrollView)
                    let height = proxy.bounds(of: .scrollView)?.height ?? 0
                    return frame.maxY >= -450 && frame.minY <= height + 450
                } action: { near in
                    if near { visited = true }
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
