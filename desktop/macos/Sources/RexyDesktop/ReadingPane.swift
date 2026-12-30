import RexyClient
import SwiftUI

/// The owning conversation supplies the message. Tab history stores only its
/// event number and the first visible block, even when a tab is reopened.
@MainActor
@Observable
final class ReadingLocation {
    let sequence: Int64
    @ObservationIgnored var block: Int?
    var title: String

    init(_ sequence: Int64, block: Int? = nil) {
        self.sequence = sequence
        self.block = block
        self.title = "Reply \(sequence)"
    }

    func reply(in rows: [ConversationRow]) -> (text: String, operations: [Event])? {
        guard let index = rows.firstIndex(where: { $0.id == sequence }),
              rows[index].first.kind == "assistant",
              let text = rows[index].first.text, !text.isEmpty else { return nil }
        return (text, index > 0 ? rows[index - 1].operations : [])
    }
}

extension DesktopModel {
    func readReply(_ sequence: Int64) {
        let location = ReadingLocation(sequence)
        guard location.reply(in: transcript.rows) != nil else { return }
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

private struct ReadingPage: View {
    @EnvironmentObject private var model: DesktopModel
    let location: ReadingLocation
    let document: ReplyDocument
    let fonts: FlightDeck.TypeScale.Conversation
    let text: String
    let operations: [Event]
    @State private var top: Int?
    @State private var copied = false
    @State private var restored = false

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
                    ScrollViewReader { reader in
                        page.task {
                            // Cross-project replay can mount the pane before it has a viewport.
                            // Ignore the initial top block until the saved target has been laid out.
                            let saved = location.block
                            await Task.yield()
                            guard !Task.isCancelled else { return }
                            if let saved, document.blocks.indices.contains(saved) {
                                top = saved
                                reader.scrollTo(saved, anchor: .top)
                            }
                            restored = true
                        }
                    }
                }
            }
        }
        .background(FlightDeck.background)
        .onAppear {
            if let heading = document.headings.first {
                location.title = String(heading.title.prefix(72))
            }
        }
    }

    private func toolbar(wide: Bool) -> some View {
        HStack(spacing: 16) {
            if !wide && !document.headings.isEmpty {
                Menu {
                    Button("Top") { top = 0 }
                    Divider()
                    ForEach(document.headings) { heading in
                        Button { top = heading.id } label: { Text(verbatim: heading.title) }
                    }
                } label: {
                    Label("Contents", systemImage: "list.bullet.indent")
                }
                .menuStyle(.borderlessButton).fixedSize()
            } else {
                Text("Reading view").font(FlightDeck.TypeScale.label)
            }
            Spacer(minLength: 0)
            Button {
                guard let session = model.sessionID, let root = model.root else { return }
                model.messageLocation = .init(session: session, sequence: location.sequence,
                                              project: root.path, target: .reading(section: current))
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

    private var outline: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 4) {
                Button("Contents") { top = 0 }
                    .font(FlightDeck.TypeScale.label)
                    .padding(8)
                    .help("Back to top")
                ForEach(document.headings) { heading in
                    let selected = current == heading.id
                    Button { top = heading.id } label: {
                        Text(verbatim: heading.title)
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

    private var page: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: fonts.size) {
                ReplyBlocks(document: document, fonts: fonts, model: model,
                            sequence: location.sequence, allowReview: false, reading: true)
                    .equatable()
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
        }
        .scrollPosition(id: $top, anchor: .top)
        .onChange(of: top) {
            if restored, let top { location.block = top }
        }
    }
}
