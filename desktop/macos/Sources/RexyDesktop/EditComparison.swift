import RexyClient
import SwiftUI

/// The two saved patches can have different bases. They are read-only and
/// opening either one must go through the normal live review check.
struct EditComparison: View {
    let first: ChangeHistory.Row
    let second: ChangeHistory.Row
    let review: ReviewModel
    let close: () -> Void
    @EnvironmentObject private var model: DesktopModel
    @State private var diffs: [Int64: UnifiedDiff] = [:]
    @State private var failure: String?
    @State private var attempt = UUID()

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Button(action: close) { Label("History", systemImage: "chevron.left") }
                    .buttonStyle(ControlStyle()).fixedSize()
                Text(verbatim: first.edit.path).lineLimit(1).truncationMode(.middle)
                    .font(FlightDeck.TypeScale.interface.weight(.medium))
            }
            Text("Saved diffs against their original files. Open an edit to check it against the project.")
                .foregroundStyle(FlightDeck.muted).fixedSize(horizontal: false, vertical: true)
            if let failure {
                Text(failure).foregroundStyle(FlightDeck.warning)
                Button("Retry") { attempt = UUID() }
                Spacer()
            } else if let left = diffs[first.id], let right = diffs[second.id] {
                GeometryReader { frame in
                    let layout = frame.size.width >= 720
                        ? AnyLayout(HStackLayout(alignment: .top, spacing: 12))
                        : AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
                    layout {
                        version(first, left, wide: frame.size.width >= 720)
                        version(second, right, wide: frame.size.width >= 720)
                    }
                }
            } else {
                ProgressView("Loading saved diffs…").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .padding(12)
        .task(id: attempt) {
            failure = nil
            guard let server = model.workspace, let session = model.sessionID, !model.disconnected else {
                failure = "Reconnect to load saved changes."
                return
            }
            do {
                var result = [Int64: UnifiedDiff]()
                for row in [first, second] {
                    let text = try await server.savedDiff(session, edit: row.edit)
                    try Task.checkCancellation()
                    result[row.id] = await Task.detached { UnifiedDiff(text) }.value
                }
                try Task.checkCancellation()
                diffs = result
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }

    private func version(_ row: ChangeHistory.Row, _ diff: UnifiedDiff, wide: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("#\(row.id)").monospacedDigit()
                Text(review.status(row.edit)).foregroundStyle(row.edit.state.color)
                Spacer()
                Text("+\(diff.additions)").foregroundStyle(FlightDeck.success)
                Text("−\(diff.deletions)").foregroundStyle(FlightDeck.error)
                Button("Open #\(row.id)") { model.showEdits(row.edit) }
                    .disabled(review.deciding || model.disconnected)
            }
            if wide || !row.caption.isEmpty {
                Text(verbatim: row.caption.replacingOccurrences(of: "\n\n", with: " · "))
                    .lineLimit(2, reservesSpace: wide).foregroundStyle(FlightDeck.muted).help(row.caption)
            }
            Hairline()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(diff.lines) { line in
                        Text(verbatim: line.text).font(FlightDeck.TypeScale.code)
                            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            .padding(.horizontal, 6).padding(.vertical, 2)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(tint(line.style))
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(10)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 8))
    }

    private func tint(_ style: DiffLine.Style) -> Color {
        switch style {
        case .added: FlightDeck.success.opacity(0.13)
        case .removed: FlightDeck.error.opacity(0.13)
        case .hunk: FlightDeck.panel
        default: .clear
        }
    }
}
