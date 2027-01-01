import SwiftUI

struct BacklinkList: View {
    @Environment(\.dismiss) private var dismiss
    let tree: PageTree
    let page: PageProperties
    let follow: (LibraryItem) -> Void

    static func excerpt(_ text: String, filename: String) -> String {
        guard let link = text.range(of: filename, options: .caseInsensitive) else { return "" }
        let left = text[..<link.lowerBound].suffix(120)
        let right = text[link.upperBound...].prefix(120)
        let lead = left.range(of: "](", options: .backwards).map { String(left[..<$0.lowerBound]) } ?? String(left)
        let tail = right.firstIndex(of: ")").map { String(right[right.index(after: $0)...]) } ?? String(right)
        let context = lead.replacingOccurrences(of: "[", with: "") + tail
        return context.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    var body: some View {
        let sources = tree.backlinks(page.id)
        let missing = tree.broken[page.id] ?? []
        VStack(alignment: .leading, spacing: 10) {
            if !sources.isEmpty { Text("Linked from").font(FlightDeck.TypeScale.heading) }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(sources) { source in
                        Button {
                            dismiss()
                            follow(source)
                        } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: source.name).font(FlightDeck.TypeScale.label)
                                let context = Self.excerpt(source.text, filename: page.filename)
                                let excerpt = context.isEmpty ? page.asset.map { Self.excerpt(source.text, filename: $0) } : context
                                if let excerpt, !excerpt.isEmpty {
                                    Text(verbatim: excerpt).foregroundStyle(FlightDeck.muted).lineLimit(3)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(6).contentShape(Rectangle())
                        }
                        .buttonStyle(ControlStyle())
                    }
                    if !missing.isEmpty {
                        Label("Unavailable in this base", systemImage: "exclamationmark.triangle")
                            .foregroundStyle(FlightDeck.warning)
                        ForEach(missing.sorted(), id: \.self) { filename in
                            Text(verbatim: Self.excerpt(tree.pages[page.id]?.text ?? "", filename: filename))
                                .lineLimit(2)
                        }
                    }
                }
            }
            .frame(height: min(290, CGFloat(sources.count + missing.count) * 80 + (missing.isEmpty ? 0 : 28)))
        }
        .padding(14).frame(width: 350)
        .font(FlightDeck.TypeScale.interface)
        .foregroundStyle(FlightDeck.text)
        .background(FlightDeck.field)
    }
}
