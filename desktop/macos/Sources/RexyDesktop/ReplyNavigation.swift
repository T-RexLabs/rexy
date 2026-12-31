import SwiftUI

/// The chat header follows the passage crossing the upper part of the viewport.
/// No transcript-wide offset is published while scrolling inside a section.
@MainActor
@Observable
final class ReplyNavigation {
    struct Passage {
        let chat: SidebarChat
        let anchor: ReplyAnchor
        let document: ReplyDocument
    }
    enum Position {
        case outside, reading, upcoming

        static func measure(frame: CGRect, height: CGFloat, first: Bool) -> Self {
            let line = min(110, height * 0.25)
            if frame.minY <= line && frame.maxY > line { return .reading }
            // A whole answer can fit below the question without crossing the line.
            if first && frame.minY > line && frame.minY < height / 2 { return .upcoming }
            return .outside
        }
    }

    private var reading: Passage?
    private var upcoming: Passage?
    var current: Passage? { reading ?? upcoming }

    // In the last viewport several destinations can share one scroll offset.
    // Prefer an explicit jump until manual scrolling clears the target.
    func selectedBlock(for passage: Passage, target: DesktopModel.MessageLocation?) -> Int {
        guard let target, target.session == passage.chat.id, target.project == passage.chat.url.path,
              target.sequence == passage.anchor.message, case .reading(let block?) = target.target,
              passage.document.blocks.indices.contains(block) else { return passage.anchor.block }
        return block
    }

    func update(_ passage: Passage, position: Position) {
        func matches(_ other: Passage?) -> Bool {
            other?.chat == passage.chat && other?.anchor == passage.anchor && other?.document === passage.document
        }
        if position == .reading { reading = passage }
        else if matches(reading) { reading = nil }
        if position == .upcoming { upcoming = passage }
        else if matches(upcoming) { upcoming = nil }
    }
}

struct TrackSection: ViewModifier {
    let navigation: ReplyNavigation
    let chat: SidebarChat
    let document: ReplyDocument
    let anchor: ReplyAnchor

    func body(content: Content) -> some View {
        let passage = ReplyNavigation.Passage(chat: chat, anchor: anchor, document: document)
        content
            .onGeometryChange(for: ReplyNavigation.Position.self) { proxy in
                .measure(frame: proxy.frame(in: .scrollView),
                         height: proxy.bounds(of: .scrollView)?.height ?? 0, first: anchor.block == 0)
            } action: { position in
                navigation.update(passage, position: position)
            }
            .onDisappear { navigation.update(passage, position: .outside) }
    }
}

struct SectionsMenu: View {
    let document: ReplyDocument
    let current: Int?
    var compact = false
    var showsTitle = false
    let jump: (Int) -> Void

    var body: some View {
        let title = document.headings.first { $0.id == current }?.label
        Menu {
            Button("Top") { jump(0) }
            Divider()
            ForEach(document.headings) { heading in
                Button { jump(heading.id) } label: {
                    let name = (heading.nested ? " " : "") + heading.label
                    if current == heading.id {
                        Label { Text(verbatim: name) } icon: { Image(systemName: "checkmark") }
                    } else {
                        Text(verbatim: name)
                    }
                }
            }
        } label: {
            HStack(spacing: 6) {
                if compact {
                    Label("Sections", systemImage: "list.bullet.indent").labelStyle(.iconOnly)
                } else {
                    Image(systemName: "list.bullet.indent").accessibilityHidden(true)
                    Text(verbatim: showsTitle ? title ?? "Sections" : "Sections")
                        .lineLimit(1).truncationMode(.middle)
                }
            }
            .frame(minHeight: 28)
            .contentShape(Rectangle())
        }
        .menuStyle(.borderlessButton).tint(FlightDeck.muted)
        .accessibilityLabel("Sections")
        .accessibilityValue(Text(verbatim: title ?? "Top"))
        .help(title.map { "Sections · " + $0 } ?? "Jump to a section in this reply")
    }
}

struct ReadingButton: View {
    @EnvironmentObject private var model: DesktopModel
    let sequence: Int64
    var block: Int?
    var compact = true

    var body: some View {
        Button {
            model.readReply(sequence, block: block)
        } label: {
            if compact {
                Image(systemName: "book")
            } else {
                Label("Reading view", systemImage: "book")
            }
        }
        .buttonStyle(ControlStyle())
        .accessibilityLabel("Reading view")
        .help("Open this reply in Reading view")
    }
}

struct ReplyHeaderActions: View {
    @EnvironmentObject private var model: DesktopModel
    let navigation: ReplyNavigation
    let width: CGFloat

    var body: some View {
        if let passage = navigation.current, passage.chat == model.activeChat {
            let anchor = passage.anchor
            let selected = navigation.selectedBlock(for: passage, target: model.messageLocation)
            if passage.document.offersNavigation {
                let heading = passage.document.headings.last { $0.id <= selected }?.id
                SectionsMenu(document: passage.document, current: heading, compact: width < 440) { block in
                    model.showPassage(anchor.message, section: block)
                }
                .fixedSize()
            }
            ReadingButton(sequence: anchor.message, block: passage.document.offersNavigation ? selected : nil,
                          compact: width < 600)
                .fixedSize()
        }
    }
}
