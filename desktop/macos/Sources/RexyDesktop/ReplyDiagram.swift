import SwiftUI
#if canImport(MermaidRender)
import MermaidLayout
import MermaidRender

/// Render a closed fence once, away from the transcript's layout pass.
/// The view receives inert images. No HTML or script runs.
actor MermaidPreview {
    static let shared = MermaidPreview()

    final class Drawing: Sendable {
        let pdf: Data
        let thumbnail: CGImage
        let title: String
        let description: String

        init?(pdf: Data, diagram: MermaidDiagram) {
            guard let thumbnail = Self.thumbnail(pdf) else { return nil }
            self.pdf = pdf
            self.thumbnail = thumbnail
            let type = diagram.typeName
            let name = type.prefix(1).uppercased() + type.dropFirst()
            title = ["sequence", "state", "class", "entity relationship"].contains(type) ? name + " diagram" : name
            description = MermaidAltText.narrate(diagram)
        }

        // Rasterize once at twice the inline size. Replaying a PDF on every
        // scroll step is expensive. The expanded view keeps the vector source.
        private static func thumbnail(_ pdf: Data) -> CGImage? {
            guard let provider = CGDataProvider(data: pdf as CFData),
                  let page = CGPDFDocument(provider)?.page(at: 1) else { return nil }
            let size = page.getBoxRect(.mediaBox).size
            guard size.width > 0, size.height > 0 else { return nil }
            let scale = min(2.3, 1920 / size.width, 1040 / size.height)
            guard let context = CGContext(data: nil, width: Int(ceil(scale * size.width)),
                                          height: Int(ceil(scale * size.height)), bitsPerComponent: 8,
                                          bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
            context.scaleBy(x: scale, y: scale)
            context.drawPDFPage(page)
            return context.makeImage()
        }
    }

    private let cache = NSCache<NSString, Drawing>()
    private let theme = DiagramTheme(
        ink: NSColor(FlightDeck.text), secondaryTextColor: NSColor(FlightDeck.muted),
        tertiaryTextColor: NSColor(FlightDeck.muted), canvas: NSColor(FlightDeck.field),
        accent: NSColor(FlightDeck.working), hairline: NSColor(FlightDeck.line), prefersDark: true,
        palette: [FlightDeck.working, FlightDeck.accent, FlightDeck.success,
                  FlightDeck.warning, FlightDeck.emphasis, FlightDeck.error].map { NSColor($0) }
    )

    init() {
        cache.countLimit = 48
        cache.totalCostLimit = 24 * 1024 * 1024
    }

    func drawing(_ source: String) -> Drawing? {
        guard !Task.isCancelled, source.utf8.count <= 16_384 else { return nil }
        if let hit = cache.object(forKey: source as NSString) { return hit }
        // An incomplete graph can change the meaning of the answer.
        guard MermaidParser.diagnose(source).isEmpty,
              let diagram = MermaidParser.parse(source), !Task.isCancelled,
              let pdf = MermaidRenderer.pdfData(source: source, theme: theme),
              let drawing = Drawing(pdf: pdf, diagram: diagram) else { return nil }
        let pixels = drawing.thumbnail.bytesPerRow * drawing.thumbnail.height
        cache.setObject(drawing, forKey: source as NSString, cost: pixels + pdf.count + source.utf8.count)
        return drawing
    }
}
#endif

struct ReplyDiagram: View {
    @Environment(\.previewOrigin) private var origin
    @EnvironmentObject private var model: DesktopModel
    let source: String
    var graph: String?
    var format: String?
    private var language: String {
        if let format { return format == "d2" ? "D2" : "PlantUML" }
        return graph == nil ? "Mermaid" : "DOT"
    }
    var shared: ReplyInspection?
    var diagramIndex: Int?

    private var markup: String {
        let tag = format ?? (graph == nil ? "mermaid" : "dot")
        return "```" + tag + "\n" + source + (source.hasSuffix("\n") ? "" : "\n") + "```"
    }

    private var reuse: some View {
        PreviewActions(name: language + " diagram", selection: .diagram(markup, diagramIndex),
                              compact: true, added: { expanded = false })
    }
    @State private var local = ReplyInspection()
    private var state: ReplyInspection { shared ?? local }
    private var showSource: Bool { state.diagramSource }
    @State private var expanded = false
    #if canImport(MermaidRender)
    @State private var preview: MermaidPreview.Drawing?
    @State private var failed = false
    private var title: String { graph != nil ? language : preview?.title ?? language }
    private var ready: Bool { preview != nil }
    #else
    private var chart: Flowchart? { Flowchart(graph ?? source) }
    private var title: String { "Flowchart" }
    private var ready: Bool { chart != nil }
    private var failed: Bool { !ready }
    #endif

    @ViewBuilder private var export: some View {
        #if canImport(MermaidRender)
        if let preview { VisualExport(type: .pdf) { preview.pdf } }
        #endif
    }

    private var actions: some View {
        HStack(spacing: 6) {
            if ready {
                Button { state.diagramSource.toggle() } label: {
                    Text("Diagram").hidden().overlay {
                        Text(showSource ? "Diagram" : "Source")
                    }
                }
                .fixedSize()
                .buttonStyle(ControlStyle(size: .compact))
                .accessibilityLabel(showSource ? "Diagram" : "Source")
                .help(showSource ? "Show diagram" : "Show source")
            }
            CopyCodeButton(source: source)
            if ready {
                export
                Button { expanded = true } label: { Image(systemName: "arrow.up.left.and.arrow.down.right") }
                    .iconControl("Expand diagram", size: .compact)
            }
            reuse
        }
        .fixedSize()
    }

    var body: some View {
        VStack(spacing: 0) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    Text(showSource || failed ? language : title).fontWeight(.medium).fixedSize()
                    Spacer(minLength: 0)
                    actions
                }
                VStack(alignment: .leading, spacing: 5) {
                    Text(showSource || failed ? language : title).fontWeight(.medium)
                    actions
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            .fixedSize(horizontal: false, vertical: true)
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, 12).padding(.vertical, 7)
            Hairline()
            if failed || showSource {
                if failed {
                    Text("Diagram unavailable. Showing the original code.")
                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                        .frame(maxWidth: .infinity, alignment: .leading).padding([.horizontal, .top], 10)
                }
                FencedCode(language: language.lowercased(), source: source, showsHeader: false)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                #if canImport(MermaidRender)
                if let preview {
                    let bitmap = preview.thumbnail
                    Button { expanded = true } label: {
                        Image(bitmap, scale: 2, label: Text(verbatim: preview.description))
                            .resizable().scaledToFit()
                            .frame(maxWidth: CGFloat(bitmap.width) / 2, maxHeight: CGFloat(bitmap.height) / 2)
                            .padding(10).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).help("Expand diagram").accessibilityHint("Expand diagram")
                } else {
                    ProgressView("Drawing diagram…").frame(height: 110)
                }
                #else
                if let chart { LegacyFlowchart(chart: chart) }
                #endif
            }
        }
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(FlightDeck.rule))
        .contextMenu {
            if let origin {
                Button("Save diagram to Library…") {
                    model.librarySave = PreviewCopy(origin: origin, name: language + " diagram", kind: .diagram,
                                                    text: markup, diagramIndex: diagramIndex).item
                }
            }
        }
        #if canImport(MermaidRender)
        .task(id: source) {
            guard preview == nil, !failed else { return }
            let span = DesktopTelemetry.begin(.diagram)
            defer { span?.end([.cancelled: Task.isCancelled ? 1 : 0]) }
            let drawing = await MermaidPreview.shared.drawing(graph ?? source)
            guard !Task.isCancelled else { return }
            failed = drawing == nil
            preview = drawing
        }
        #endif
        .sheet(isPresented: $expanded) {
            PreviewSheet(title: title) {
                CopyCodeButton(source: source)
                export
                reuse
            } content: {
                #if canImport(MermaidRender)
                if let preview, let image = NSImage(data: preview.pdf) {
                    PreviewCanvas(image: image, description: preview.description)
                }
                #else
                ScrollView([.horizontal, .vertical]) {
                    if let chart { LegacyFlowchart(chart: chart) }
                }
                #endif
            }
        }
    }
}
