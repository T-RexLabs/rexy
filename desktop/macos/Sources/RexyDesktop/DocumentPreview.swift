import QuickLookUI
import SwiftUI

/// Quick Look keeps the original formatting. Office text uses the same bounded
/// local reader as attachments, without creating an attachment or authorizing a send.
struct DocumentPreview: View {
    @EnvironmentObject private var model: DesktopModel
    let file: URL
    let project: URL
    let item: ReplyResource
    @State private var expanded = false
    @State private var textMode = false
    @State private var snapshot: FileSnapshot?
    @State private var failed = false

    @ViewBuilder private var modes: some View {
        if ["docx", "xlsx", "pptx"].contains(file.pathExtension.lowercased()) {
            Picker("Preview", selection: $textMode) {
                Text("Layout").tag(false)
                Text("Text").tag(true)
            }
            .labelsHidden().pickerStyle(.segmented).fixedSize()
        }
    }

    var body: some View {
        VStack(spacing: 6) {
            HStack {
                modes
                Spacer()
                Button { expanded = true } label: { Image(systemName: "arrow.up.left.and.arrow.down.right") }
                    .iconControl("Expand document")
            }.padding(.horizontal, 10)
            if !expanded { preview }
            else { Color.clear }
        }
        .sheet(isPresented: $expanded) {
            PreviewSheet(title: file.lastPathComponent) { modes } content: { preview }
        }
        .task(id: textMode) {
            guard textMode, snapshot == nil else { return }
            failed = false
            let span = DesktopTelemetry.begin(.documentText)
            defer { span?.end([.cancelled: Task.isCancelled || failed ? 1 : 0]) }
            guard item.resolve(project: project, current: model.hasProject ? model.root : nil) == file else { failed = true; return }
            let result = await Task.detached(priority: .userInitiated) { [file] in
                try? FileSnapshot.read(file, imagesAllowed: false)
            }.value
            guard !Task.isCancelled else { return }
            snapshot = result
            failed = result == nil
        }
    }

    @ViewBuilder private var preview: some View {
        if !textMode {
            ProjectPreview(file: file)
        } else if let snapshot {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text(snapshot.kind).foregroundStyle(FlightDeck.muted)
                    if snapshot.options.count > 1 {
                        Picker("Section", selection: Binding(get: { snapshot.selected }, set: { self.snapshot?.selected = $0 })) {
                            ForEach(snapshot.options.indices, id: \.self) { i in
                                Text(verbatim: snapshot.options[i].title).tag(i)
                            }
                        }.labelsHidden()
                    }
                }
                .font(FlightDeck.TypeScale.secondary)
                ScrollView {
                    Text(verbatim: snapshot.preview)
                        .font(FlightDeck.TypeScale.interface)
                        .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                }.id(snapshot.selected)
            }.padding(12)
        } else if failed {
            Text("No readable text. Try Layout.").foregroundStyle(FlightDeck.muted)
                .frame(maxHeight: .infinity)
        } else {
            ProgressView().frame(maxHeight: .infinity)
        }
    }
}

private struct ProjectPreview: NSViewRepresentable {
    let file: URL

    func makeNSView(context: Context) -> NSView {
        guard let view = QLPreviewView(frame: CGRect(x: 0, y: 0, width: 480, height: 320), style: .normal) else {
            return NSTextField(labelWithString: "Preview unavailable on this Mac.")
        }
        view.autostarts = false
        view.previewItem = file as NSURL
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {}

    static func dismantleNSView(_ view: NSView, coordinator: ()) {
        (view as? QLPreviewView)?.close()
    }
}
