import RexyClient
import SwiftUI

struct DiffReview: View {
    @EnvironmentObject private var model: DesktopModel
    let review: ReviewModel

    var body: some View {
        VStack(spacing: 0) {
            if review.waiting != nil {
                HStack {
                    ProgressView().controlSize(.small)
                    Text("Waiting for Rexy’s proposal…")
                    Spacer()
                }
                .padding(12)
                .foregroundStyle(FlightDeck.working)
            }
            if review.items.isEmpty {
                ContentUnavailableView("No proposals yet", systemImage: "arrow.triangle.branch",
                    description: Text("Use Propose changes with an attached annotation. Check chat if Rexy needs more information."))
            } else {
                list
                Divider()
                if let current = review.current {
                    details(current)
                    Divider()
                    if review.loading {
                        ProgressView("Loading saved diff…")
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else if let diff = review.diff {
                        DiffContent(diff: diff).id(current.id)
                    } else {
                        Spacer()
                    }
                    Divider()
                    footer(current)
                }
            }
        }
    }

    private var list: some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(spacing: 3) {
                    ForEach(review.items) { edit in
                        Button { model.showEdits(edit) } label: {
                            HStack {
                                Text("#\(edit.id)").foregroundStyle(FlightDeck.muted)
                                Text(verbatim: edit.path).lineLimit(1).truncationMode(.middle)
                                Spacer()
                                Text(edit.state.label).foregroundStyle(edit.state.color)
                            }
                            .padding(.horizontal, 10)
                            .frame(height: 29)
                            .background(edit.id == review.selected ? FlightDeck.selection : .clear,
                                        in: RoundedRectangle(cornerRadius: 6))
                            .contentShape(Rectangle())
                        }
                        .id(edit.id)
                        .accessibilityAddTraits(edit.id == review.selected ? .isSelected : [])
                    }
                }
                .buttonStyle(.plain)
                .disabled(review.deciding)
            }
            .onChange(of: review.selected, initial: true) { reader.scrollTo(review.selected ?? -1) }
        }
        .frame(height: CGFloat(min(4, review.items.count)) * 32)
        .padding(8)
    }

    private func details(_ edit: EditSummary) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Image(systemName: "doc.text")
                Text(verbatim: edit.path).font(.headline).lineLimit(1).truncationMode(.middle).help(edit.path)
                Spacer()
                if let diff = review.diff {
                    Text("+\(diff.additions)").foregroundStyle(FlightDeck.success)
                    Text("−\(diff.deletions)").foregroundStyle(FlightDeck.error)
                }
            }
            if let source = review.sources[edit.id],
               let event = model.transcript.messages.first(where: { $0.sequence == source }) {
                Text(verbatim: event.text ?? "").lineLimit(2)
                    .foregroundStyle(FlightDeck.muted).help(event.text ?? "")
            }
            if edit.state == .stale {
                Text("The file changed after this proposal. Request a fresh diff before applying.")
                    .foregroundStyle(FlightDeck.warning)
            } else if edit.state == .interrupted {
                Text("Check the working files before continuing. Some changes may already be present.")
                    .foregroundStyle(FlightDeck.warning)
            }
            if let detail = edit.detail { Text(detail).lineLimit(3).help(detail) }
        }
        .padding(12)
    }

    private func footer(_ edit: EditSummary) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let issue = review.issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            }
            HStack {
                Text(edit.state.label).foregroundStyle(edit.state.color)
                Text(String(edit.digest.prefix(8))).font(.caption.monospaced())
                    .foregroundStyle(FlightDeck.muted).help(edit.digest)
                Spacer()
                if review.deciding {
                    ProgressView().controlSize(.small)
                } else if review.issue != nil {
                    Button("Reload diff") { model.showEdits(edit) }
                } else if let snapshot = review.displayed, review.canDecide(snapshot) {
                    Button("Reject") {
                        Task { await model.decide(snapshot, approve: false) }
                    }
                    Button("Approve & Apply") {
                        Task { await model.decide(snapshot, approve: true) }
                    }
                    .buttonStyle(.borderedProminent)
                    .help("Apply the entire displayed proposal to the project")
                } else if edit.state == .applied {
                    Button("Open preview") {
                        if let tab = model.tabs.items.first(where: {
                            if case .browser = $0.content { return true }
                            return false
                        }) {
                            model.tabs.select(tab)
                        } else {
                            model.newBrowser()
                        }
                    }
                }
            }
            .disabled(model.sending || model.connecting)
        }
        .padding(12)
    }
}

extension EditState {
    var color: Color {
        switch self {
        case .pending: FlightDeck.accent
        case .applying: FlightDeck.working
        case .applied: FlightDeck.success
        case .rejected: FlightDeck.muted
        case .stale: FlightDeck.warning
        case .interrupted: FlightDeck.error
        }
    }
}

private struct DiffContent: View {
    let diff: UnifiedDiff

    var body: some View {
        GeometryReader { proxy in
            ScrollView([.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(diff.lines) { line in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            number(line.old)
                            number(line.new)
                            Text(verbatim: visible(line.text))
                                .fixedSize()
                                .textSelection(.enabled)
                                .foregroundStyle(foreground(line.style))
                        }
                        .padding(.vertical, 3)
                        .padding(.trailing, 10)
                        .frame(minWidth: proxy.size.width, alignment: .leading)
                        .background(background(line.style))
                    }
                }
                .font(.system(size: 12, design: .monospaced))
            }
        }
        .background(FlightDeck.background)
    }

    // Render control characters explicitly so a bidi override cannot reverse the visible code.
    private func visible(_ text: String) -> String {
        var result = ""
        for scalar in text.unicodeScalars {
            switch scalar.value {
            case 9: result += "    "
            case 0...31, 127...159, 0x061C, 0x200B...0x200F, 0x2028...0x202E, 0x2066...0x2069:
                result += "⟨U+\(String(scalar.value, radix: 16, uppercase: true))⟩"
            default: result.unicodeScalars.append(scalar)
            }
        }
        return result
    }

    private func number(_ number: Int?) -> some View {
        Text(number.map { String($0) } ?? "").frame(width: 45, alignment: .trailing)
            .foregroundStyle(FlightDeck.line)
    }

    private func foreground(_ style: DiffLine.Style) -> Color {
        switch style {
        case .added: FlightDeck.success
        case .removed: FlightDeck.error
        case .hunk: FlightDeck.working
        case .file: FlightDeck.emphasis
        case .context: FlightDeck.text
        }
    }

    private func background(_ style: DiffLine.Style) -> Color {
        switch style {
        case .added: FlightDeck.addedBackground
        case .removed: FlightDeck.removedBackground
        case .file, .hunk: FlightDeck.panel
        case .context: .clear
        }
    }
}
