import AppKit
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
                        DiffContent(diff: diff, path: current.path, digest: current.digest, review: review).id(current.digest)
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
                                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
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
                let original = event.text ?? ""
                let caption = model.offline ? ReviewRequest.offlineCaption(original) : nil
                Text(verbatim: caption ?? original).lineLimit(2)
                    .foregroundStyle(FlightDeck.muted).help(original)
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
                    .foregroundStyle(FlightDeck.muted)
                    .textSelection(.enabled).help(edit.digest)
                    .contextMenu {
                        Button("Copy Full Digest") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(edit.digest, forType: .string)
                        }
                    }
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
                    .accessibilityLabel("Approve and apply changes to \(edit.path)")
                } else if let next = review.items.first(where: { $0.state == .pending && $0.id != edit.id }) {
                    Button("Next pending") { model.showEdits(next) }
                        .disabled(review.loading)
                } else if edit.state == .applied {
                    Button("Reload preview") {
                        if let tab = model.tabs.items.first(where: {
                            if case .browser = $0.content { return true }
                            return false
                        }) {
                            model.tabs.select(tab)
                            if case .browser(let browser) = tab.content, browser.pageLoaded {
                                browser.webView.reload()
                            }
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
    let path: String
    let digest: String
    @EnvironmentObject private var model: DesktopModel
    @Bindable var review: ReviewModel
    @State private var pairs: [DiffPair]?
    @State private var syntax: Syntax?
    @State private var hunk = 0

    var body: some View {
        ScrollViewReader { reader in
            VStack(spacing: 0) {
                HStack {
                    Picker("Diff layout", selection: $review.split) {
                        Text("Unified").tag(false)
                        Text("Split").tag(true)
                    }
                    .labelsHidden().pickerStyle(.segmented).fixedSize().disabled(pairs == nil)
                    Spacer()
                    if diff.hunks.count > 1 {
                        Text("Change \(hunk + 1) of \(diff.hunks.count)").monospacedDigit()
                        Button { hunk -= 1 } label: { Image(systemName: "chevron.up") }
                            .disabled(hunk == 0).help("Previous change")
                        Button { hunk += 1 } label: { Image(systemName: "chevron.down") }
                            .disabled(hunk + 1 >= diff.hunks.count).help("Next change")
                    }
                }
                .padding(8)
                .onChange(of: hunk) {
                        if diff.hunks.indices.contains(hunk) {
                            reader.scrollTo(diff.hunks[hunk], anchor: .topLeading)
                        }
                    }
                if review.split, let pairs { comparison(pairs) } else { lines }
            }
        }
        .task {
            let raw = diff.lines
            let aligned = await Task.detached(priority: .userInitiated) { DiffPair.align(raw) }.value
            guard !Task.isCancelled else { return }
            pairs = aligned
            let ext = URL(fileURLWithPath: path).pathExtension.lowercased()
            let parsed = await Syntax.parseDiff(diff, extension: ext, binary: CodeLine.helper)
            if !Task.isCancelled { syntax = parsed }
        }
    }

    private var lines: some View {
        GeometryReader { proxy in
            ScrollView([.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(diff.lines) { line in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            comment(line)
                            number(line.old)
                            number(line.new)
                            let rendered = visible(line.text)
                            CodeLine(line: rendered, tokens: rendered == line.text ? syntax?.lines[line.id] : nil)
                                .fixedSize()
                                .foregroundStyle(foreground(line.style))
                        }
                        .padding(.vertical, 3)
                        .padding(.trailing, 10)
                        .frame(minWidth: proxy.size.width, alignment: .leading)
                        .background(background(line.style))
                        .id(line.id)
                    }
                }
                .font(.system(size: 12, design: .monospaced))
            }
            .defaultScrollAnchor(.topLeading)
        }
        .background(FlightDeck.background)
    }

    private func comparison(_ pairs: [DiffPair]) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Text("Before").frame(maxWidth: .infinity)
                Text("Proposed").frame(maxWidth: .infinity)
            }.font(.caption).foregroundStyle(FlightDeck.muted).padding(.bottom, 6)
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(pairs) { pair in
                        HStack(alignment: .top, spacing: 0) {
                            cell(pair.before, after: false)
                            cell(pair.after, after: true)
                        }.id(pair.id)
                    }
                }
                .font(.system(size: 12, design: .monospaced))
            }
        }
        .background(FlightDeck.background)
    }

    private func cell(_ line: DiffLine?, after: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 3) {
            if let line {
                comment(line)
                number(after ? line.new : line.old)
                let rendered = visible(line.text)
                CodeLine(line: rendered, tokens: rendered == line.text ? syntax?.lines[line.id] : nil)
                    .foregroundStyle(foreground(line.style))
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                Color.clear.frame(height: 1)
            }
        }
        .padding(.vertical, 3)
        .padding(.trailing, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(line.map { background($0.style) } ?? .clear)
    }

    @ViewBuilder private func comment(_ line: DiffLine) -> some View {
        if let n = line.new ?? line.old {
            let side = line.new == nil ? "Before" : "Proposed"
            let location = "\(side) L\(n)"
            let context = "Review \(path) · \(digest) · \(location)\n" + visible(line.text)
            let saved = model.annotations.first { $0.context == context }
            Button {
                var note = saved ?? Annotation(tabID: model.tabs.active.id, control: context)
                note.localLabel = "Review · \(location)"
                model.editor = note
            } label: {
                Image(systemName: saved == nil ? "plus.bubble" : "bubble.left.fill")
                    .foregroundStyle(saved == nil ? FlightDeck.muted : FlightDeck.accent)
                    .frame(width: 22, height: 18).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(saved?.note ?? "Comment on \(location)")
            .accessibilityLabel("Comment on \(location)")
        } else {
            Color.clear.frame(width: 22, height: 1)
        }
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
        Text(number.map { String($0) } ?? "").frame(width: 39, alignment: .trailing)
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
