import SwiftUI

struct OpenSentPage: View {
    @EnvironmentObject private var model: DesktopModel
    let citation: LibraryCitation
    let excerpt: String
    var title: String?
    @State private var failure: String?

    var body: some View {
        Button {
            let chat = model.activeChat
            Task {
                do {
                    let store = try model.libraryStore()
                    let item = try await Task.detached { try citation.resolve(in: store) }.value
                    guard model.activeChat == chat else { return }
                    failure = nil
                    model.openLibraryPage(item, base: citation.base,
                                          passage: LibraryPassage(citation: citation, excerpt: excerpt))
                } catch { failure = error.localizedDescription }
            }
        } label: {
            Label {
                Text(verbatim: title.map { "Source · " + $0 } ?? "Open passage").lineLimit(1)
            } icon: { Image(systemName: "book") }
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.inlineCode)
        }.buttonStyle(ControlStyle(size: .compact)).disabled(model.libraryEditing)
        if let failure { Text(failure).foregroundStyle(FlightDeck.warning) }
    }
}

struct OpenFiledPage: View {
    @EnvironmentObject private var model: DesktopModel
    let receipt: LibraryReceipt
    var fromSheet = false
    @Environment(\.dismiss) private var dismiss
    @State private var unavailable = false

    var body: some View {
        Button {
            let chat = model.activeChat
            Task {
                guard let store = try? model.libraryStore() else { unavailable = true; return }
                let item = await Task.detached { receipt.resolve(in: store) }.value
                guard chat == model.activeChat else { return }
                guard let item else { unavailable = true; return }
                unavailable = false
                if fromSheet { dismiss() }
                model.openLibraryPage(item, base: receipt.base)
            }
        } label: {
            Label(fromSheet ? "Open saved copy" : (receipt.appended ? "Appended to " : "Saved · ") + receipt.name,
                  systemImage: "arrow.up.right.square").lineLimit(1).font(FlightDeck.TypeScale.secondary)
        }.buttonStyle(ControlStyle()).disabled(model.libraryEditing).help("Open in Library")
        if unavailable { Text("The saved page is no longer available here.").foregroundStyle(FlightDeck.warning) }
    }
}

struct LibraryPassageView: View {
    let item: LibraryItem
    let passage: LibraryPassage
    let done: () -> Void

    var body: some View {
        let changed = item.page?.revision != passage.citation.revision
        let range = passage.citation.highlight(in: item, excerpt: passage.excerpt)
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Label(changed ? "Page changed since sending" : "Sent passage",
                      systemImage: changed ? "clock.arrow.circlepath" : "highlighter")
                    .foregroundStyle(changed ? FlightDeck.warning : FlightDeck.inlineCode)
                Spacer()
                Button("View page", action: done)
            }
            if range == nil {
                Text("No unique match on the current page. Original excerpt").foregroundStyle(FlightDeck.muted)
                Text(verbatim: passage.excerpt).lineLimit(5).textSelection(.enabled)
            }
            PassageText(text: item.text, highlight: range).id(range)
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// Display the actual Markdown so a match can include headings, links or fenced code.
private struct PassageText: NSViewRepresentable {
    let text: String
    let highlight: NSRange?

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        guard let view = scroll.documentView as? NSTextView else { return scroll }
        scroll.drawsBackground = false
        view.drawsBackground = false
        view.isEditable = false
        view.isSelectable = true
        view.textContainerInset = NSSize(width: 4, height: 10)
        view.string = text
        view.font = .systemFont(ofSize: NSFont.systemFontSize)
        view.textColor = NSColor(FlightDeck.text)
        if let highlight {
            view.textStorage?.addAttribute(.backgroundColor, value: NSColor(FlightDeck.accent.opacity(0.32)), range: highlight)
            DispatchQueue.main.async { [weak view] in view?.scrollRangeToVisible(highlight) }
        }
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {}
}
