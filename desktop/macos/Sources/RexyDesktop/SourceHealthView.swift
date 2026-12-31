import SwiftUI

struct SourceHealthView: View {
    @EnvironmentObject private var model: DesktopModel
    let base: KnowledgeCollection?
    let close: () -> Void
    let edit: (SourceIssue, LibraryItem) -> Void
    @State private var report: LibraryHealth?
    @State private var error: String?
    @State private var checking = false
    @State private var request = UUID()

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Button(action: close) { Label("Back", systemImage: "chevron.left") }
                    .buttonStyle(ControlStyle())
                Text("Source health").font(FlightDeck.TypeScale.title)
                Spacer()
                if checking { ProgressView().controlSize(.small) }
                Button("Check again") { request = UUID() }.disabled(checking)
            }
            HStack {
                Text(verbatim: base?.name ?? "All saved pages").lineLimit(1)
                if let report {
                    Text("· \(report.count) checked").foregroundStyle(FlightDeck.muted)
                }
            }
            Hairline()
            if let error { Text(verbatim: error).foregroundStyle(FlightDeck.warning).textSelection(.enabled) }
            if let report, report.issues.isEmpty {
                ContentUnavailableView("No issues found", systemImage: "checkmark.circle",
                    description: Text("Checked saved pages, properties, page links and images."))
            } else if let report {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 14) {
                        ForEach(report.issues) { issue in
                            row(issue)
                            Hairline()
                        }
                    }
                }.disabled(checking)
            }
            if report == nil { Spacer(minLength: 0) }
        }
        .padding(22)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .task(id: request) {
            checking = true
            error = nil
            defer { checking = false }
            do {
                let store = try model.libraryStore()
                let id = base?.id
                let worker = Task.detached { try store.health(base: id) }
                report = try await withTaskCancellationHandler { try await worker.value } onCancel: { worker.cancel() }
            } catch {
                report = nil
                self.error = error.localizedDescription
            }
        }
    }

    private func row(_ issue: SourceIssue) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if issue.item != nil {
                Text(verbatim: issue.name).font(FlightDeck.TypeScale.heading).textSelection(.enabled)
            }
            Text(issue.kind.rawValue).foregroundStyle(issue.kind == .draft ? FlightDeck.inlineCode : FlightDeck.warning)
            Text(verbatim: issue.detail).foregroundStyle(FlightDeck.muted).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 16) {
                switch issue.kind {
                case .draft: Button("Recover draft") { open(issue) }
                case .cycle, .parent:
                    if issue.item?.kind != .image { Button("Edit properties") { open(issue) } }
                case .link: Button("Edit link") { open(issue) }
                case .page, .image: Button("Restore from backup…") { restore(issue) }
                default: EmptyView()
                }
                if let url = issue.file {
                    Button("Show in Finder") {
                        if FileManager.default.fileExists(atPath: url.path) {
                            NSWorkspace.shared.activateFileViewerSelecting([url])
                        } else {
                            NSWorkspace.shared.open(url.deletingLastPathComponent())
                        }
                    }
                }
            }.buttonStyle(ControlStyle()).foregroundStyle(FlightDeck.inlineCode)
        }
    }

    private func open(_ issue: SourceIssue) {
        guard let item = issue.item, let store = try? model.libraryStore(),
              base == nil || (try? store.collections().contains { $0.id == base?.id && $0.contains(item) }) == true else {
            error = "This source changed. Check again."
            return
        }
        if issue.kind == .draft, let record = try? store.recovery(item) {
            edit(issue, store.entry(item.digest) ?? record.original)
            return
        }
        guard let current = store.entry(item.digest), current.saved == item.saved, current.page == item.page else {
            error = "This source changed. Check again."
            return
        }
        edit(issue, current)
    }

    private func restore(_ issue: SourceIssue) {
        let picker = NSOpenPanel()
        picker.prompt = "Restore"
        picker.message = "Choose \(issue.file?.lastPathComponent ?? "the missing file") from your backup. This restores the file in all bases that share it."
        guard picker.runModal() == .OK, let url = picker.url else { return }
        do {
            try model.libraryStore().restoreMissing(issue, base: base?.id, from: url)
            request = UUID()
        } catch { self.error = error.localizedDescription }
    }
}
