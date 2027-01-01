import PDFKit
import SwiftUI

/// A document stays on one executor. Only the requested raster crosses to the UI.
actor PDFPages {
    private var document: PDFDocument?

    struct Page {
        let image: CGImage
        let index: Int
        let count: Int
    }

    func text(at index: Int) -> String? {
        guard let document, document.allowsCopying, !Task.isCancelled,
              let text = document.page(at: index)?.string, text.utf8.count <= FileSnapshot.textLimit,
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return text
    }

    func render(_ url: URL, index: Int, enlarged: Bool) -> Page? {
        guard !Task.isCancelled else { return nil }
        if document == nil { document = PDFDocument(url: url) }
        guard let document, !document.isLocked, document.pageCount > 0 else { return nil }
        let current = min(max(0, index), document.pageCount - 1)
        let size = enlarged ? CGSize(width: 2200, height: 2600) : CGSize(width: 1280, height: 560)
        guard let page = document.page(at: current),
              let image = page.thumbnail(of: size, for: .cropBox)
                  .cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        return Page(image: image, index: current, count: document.pageCount)
    }
}

struct PDFPagePreview: View {
    let file: URL
    let state: ReplyInspection
    @State private var pages = PDFPages()
    @State private var count = 0
    @State private var expanded = false
    @State private var textMode = false

    @ViewBuilder private var navigation: some View {
        if count > 1 {
            PDFNavigation(page: Binding(get: { state.page }, set: { state.page = $0 }), count: count)
        }
    }

    var body: some View {
        VStack {
            // Avoid rasterizing the same page twice while the sheet is visible.
            if expanded { Color.clear }
            else {
                PDFRaster(file: file, pages: pages, state: state, count: $count, expanded: false) {
                    textMode = false
                    expanded = true
                }
            }
            navigation
        }
        .padding(.bottom, 8)
        .sheet(isPresented: $expanded) {
            PreviewSheet(title: file.lastPathComponent) {
                Picker("Preview", selection: $textMode) {
                    Text("Page").tag(false)
                    Text("Text").tag(true)
                }.labelsHidden().pickerStyle(.segmented).fixedSize()
                navigation
            } content: {
                if textMode {
                    PDFText(pages: pages, index: state.page, name: file.lastPathComponent) { expanded = false }
                        .id(state.page)
                } else {
                    PDFRaster(file: file, pages: pages, state: state, count: $count, expanded: true) {}
                }
            }
        }
    }
}

private struct PDFText: View {
    let pages: PDFPages
    let index: Int
    let name: String
    let added: () -> Void
    @State private var text: String?
    @State private var loaded = false

    var body: some View {
        VStack(spacing: 10) {
            if let text {
                PassagePreview(name: "\(name) · Page \(index + 1)", text: text, added: added)
            } else if loaded {
                Text("No selectable text on this page.").foregroundStyle(FlightDeck.muted)
            } else {
                ProgressView()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            let span = DesktopTelemetry.begin(.documentText)
            let result = await pages.text(at: index)
            span?.end([.cancelled: Task.isCancelled || result == nil ? 1 : 0])
            guard !Task.isCancelled else { return }
            text = result
            loaded = true
        }
    }
}

private struct PDFRaster: View {
    let file: URL
    let pages: PDFPages
    let state: ReplyInspection
    @Binding var count: Int
    let expanded: Bool
    let enlarge: () -> Void
    @State private var result: PDFPages.Page?
    @State private var failed = false

    var body: some View {
        let index = state.page
        VStack(spacing: 10) {
            if let result, result.index == index {
                let label = "Page \(index + 1) of \(count)"
                if expanded {
                    PictureInspection(image: result.image, title: "\(file.lastPathComponent) · Page \(index + 1)")
                        .id(index)
                } else {
                    Button(action: enlarge) {
                        Image(result.image, scale: 2, label: Text(verbatim: label)).resizable().scaledToFit()
                            .overlay(alignment: .bottomTrailing) {
                                Image(systemName: "arrow.up.left.and.arrow.down.right")
                                    .padding(6).background(FlightDeck.background, in: Circle()).padding(4)
                            }
                    }
                    .buttonStyle(.plain).help("Expand PDF").accessibilityLabel("Expand PDF, \(label)")
                }
            } else if failed {
                Text("Cannot preview this PDF.").foregroundStyle(FlightDeck.muted)
            } else {
                ProgressView()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: index) {
            guard result?.index != index else { return }
            failed = false
            let span = DesktopTelemetry.begin(.pdfPage)
            let page = await pages.render(file, index: index, enlarged: expanded)
            span?.end([.cancelled: Task.isCancelled || page == nil ? 1 : 0])
            guard !Task.isCancelled else { return }
            failed = page == nil
            result = page
            if let page {
                count = page.count
                if index != page.index { state.page = page.index }
            }
        }
    }
}

private struct PDFNavigation: View {
    @Binding var page: Int
    let count: Int
    @State private var entry = ""
    @FocusState private var editing: Bool

    var body: some View {
        HStack(spacing: 6) {
            Button { page -= 1 } label: { Image(systemName: "chevron.left") }
                .iconControl("Previous page").disabled(page <= 0)
            TextField("Page", text: $entry).focused($editing)
                .multilineTextAlignment(.center).frame(width: 52)
                .accessibilityLabel("Page number").help("Enter a page number and press Return")
                .onSubmit {
                    if let number = Int(entry), (1...count).contains(number) { page = number - 1 }
                    editing = false
                }
                .onChange(of: editing) { if !editing { entry = String(page + 1) } }
                .onChange(of: page, initial: true) { entry = String(page + 1) }
            Text("of \(count)").monospacedDigit()
            Button { page += 1 } label: { Image(systemName: "chevron.right") }
                .iconControl("Next page").disabled(page + 1 >= count)
        }
        .fixedSize().font(FlightDeck.TypeScale.secondary)
    }
}
