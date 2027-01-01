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
    let source: String
    var graph: String?
    var format: String?
    private var language: String {
        if let format { return format == "d2" ? "D2" : "PlantUML" }
        return graph == nil ? "Mermaid" : "DOT"
    }
    @State private var showSource = false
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

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Text(showSource || failed ? language : title)
                    .fontWeight(.medium).lineLimit(1)
                Spacer(minLength: 0)
                if ready {
                    Button { showSource.toggle() } label: {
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
                    Image(bitmap, scale: 2, label: Text(verbatim: preview.description))
                        .resizable().scaledToFit()
                        .frame(maxWidth: CGFloat(bitmap.width) / 2, maxHeight: CGFloat(bitmap.height) / 2)
                        .padding(10)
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
            VStack {
                HStack {
                    Text(title).font(FlightDeck.TypeScale.heading)
                    Spacer()
                    CopyCodeButton(source: source)
                    export
                    Button("Done") { expanded = false }.keyboardShortcut(.cancelAction)
                }
                #if canImport(MermaidRender)
                if let preview, let image = NSImage(data: preview.pdf) {
                    DiagramDetail(image: image, description: preview.description)
                }
                #else
                ScrollView([.horizontal, .vertical]) {
                    if let chart { LegacyFlowchart(chart: chart) }
                }
                #endif
            }
            .padding(16).frame(width: 780, height: 560)
        }
    }
}

private struct DiagramDetail: View {
    let image: NSImage
    let description: String
    @State private var zoom: CGFloat = 1

    var body: some View {
        GeometryReader { area in
            let fit = min(area.size.width / image.size.width, area.size.height / image.size.height)
            ScrollView([.horizontal, .vertical]) {
                Image(nsImage: image).resizable()
                    .frame(width: image.size.width * fit * zoom, height: image.size.height * fit * zoom)
                    .frame(minWidth: area.size.width, minHeight: area.size.height)
                    .accessibilityLabel(Text(verbatim: description))
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .background(FlightDeck.field)
        HStack {
            Button { zoom /= 2 } label: { Image(systemName: "minus") }
                .iconControl("Zoom out").disabled(zoom <= 1)
            Button("Fit") { zoom = 1 }
                .buttonStyle(ControlStyle()).disabled(zoom == 1)
                .help("Fit diagram to window")
            Button { zoom *= 2 } label: { Image(systemName: "plus") }
                .iconControl("Zoom in").disabled(zoom >= 4)
        }
    }
}
