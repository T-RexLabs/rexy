import ImageIO
import SwiftUI
import RexyClient

enum ReplyLinks {
    /// Markdown file destinations and inline code use the same project-relative route.
    static func route(_ raw: String, root: URL?, projectLinks: Bool) -> URL? {
        if let url = WorkspaceReference.link(raw), BrowserModel.allowed(url) { return url }
        guard projectLinks, !raw.contains("?") else { return nil }
        var path = raw.removingPercentEncoding ?? raw
        if path.hasPrefix("file:") {
            guard let url = URL(string: raw), url.isFileURL, url.host?.isEmpty != false else { return nil }
            path = url.path + (url.fragment.map { "#" + $0 } ?? "")
        }
        if path.hasPrefix("/") {
            guard let root, path.hasPrefix(root.path + "/") else { return nil }
            path.removeFirst(root.path.count + 1)
        }
        if path.hasPrefix("./") { path.removeFirst(2) }
        path = path.replacingOccurrences(of: #"#L?([1-9]\d*)(?:-L?\d+)?$"#, with: ":$1", options: .regularExpression)
        guard !path.contains("#"), !path.contains("://") else { return nil }
        return WorkspaceReference.link(path)
    }

    private static let bare = try? NSRegularExpression(
        pattern: #"(?<![\w/@:])(?:https?://[^\s<>"`]+|(?:[\w.-]+/)*[\w-]+\.[\w-]+(?::\d+|#L\d+)?)(?![\w/])"#)

    static func decorate(_ part: inout AttributedString, root: URL?, projectLinks: Bool) {
        let original = part
        for run in original.runs {
            if let link = run.link {
                let routed = route(link.relativeString, root: root, projectLinks: projectLinks)
                part[run.range].link = routed
                if routed != nil { part[run.range].underlineStyle = .single }
                continue
            }
            guard run.inlinePresentationIntent?.contains(.code) != true else { continue }
            let value = String(original[run.range].characters)
            let matches = bare?.matches(in: value, range: NSRange(value.startIndex..., in: value)) ?? []
            for match in matches.prefix(64) {
                guard let range = Range(match.range, in: value) else { continue }
                var token = String(value[range])
                while let last = token.last, ".,;:!?)]}".contains(last) { token.removeLast() }
                guard let url = route(token, root: root, projectLinks: projectLinks) else { continue }
                let offset = value.distance(from: value.startIndex, to: range.lowerBound)
                let start = part.characters.index(run.range.lowerBound, offsetBy: offset)
                let end = part.characters.index(start, offsetBy: token.count)
                part[start..<end].link = url
                part[start..<end].underlineStyle = .single
            }
        }
    }

    struct Source: Identifiable {
        var id: URL { url }
        let url: URL
        let title: String
    }

    @MainActor static func sources(_ sections: [String]) -> [Source] {
        var seen = Set<URL>()
        var sources = [Source]()
        for index in sections.indices where index.isMultiple(of: 2) {
            let text = AssistantText.render(sections[index], fonts: .init(size: 14), projectLinks: false)
            for run in text.runs {
                guard let url = run.link, BrowserModel.allowed(url), seen.insert(url).inserted else { continue }
                sources.append(Source(url: url, title: String(text[run.range].characters)))
            }
        }
        return sources
    }
}

struct ReplySources: View {
    @EnvironmentObject private var model: DesktopModel
    let sections: [String]

    var body: some View {
        let sources = ReplyLinks.sources(sections)
        Group {
            if !sources.isEmpty {
                DisclosureGroup("Sources · \(sources.count)") {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(sources) { source in
                            Button {
                                model.follow(source.url)
                            } label: {
                                HStack {
                                    Image(systemName: "arrow.up.right")
                                    Text(verbatim: source.title).lineLimit(1)
                                    Spacer(minLength: 4)
                                    Text(verbatim: source.url.host ?? "").foregroundStyle(FlightDeck.muted).lineLimit(1)
                                }
                                .contentShape(Rectangle())
                            }
                            .help(source.url.absoluteString)
                        }
                    }
                    .buttonStyle(.plain)
                    .padding(.vertical, 6)
                }
                .font(FlightDeck.TypeScale.secondary)
                .foregroundStyle(FlightDeck.inlineCode)
            }
        }
    }
}

struct ReplyImage: View {
    @EnvironmentObject private var model: DesktopModel
    let url: URL
    let alt: String
    @State private var loading = false
    @State private var failed = false
    @State private var image: NSImage?

    // Rendering a reply, including a restored transcript, must not contact a tracking URL.
    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            if let image {
                Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 320)
                    .clipShape(RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                    .accessibilityLabel(alt)
            }
            if !alt.isEmpty { Text(verbatim: alt).lineLimit(3) }
            HStack {
                if image == nil, url.scheme == "https" {
                    Button(loading ? "Loading…" : failed ? "Retry image" : "Load image", systemImage: "photo") {
                        loading = true
                    }.disabled(loading)
                }
                Button(url.host ?? "Open source", systemImage: "arrow.up.right") { model.follow(url) }
                    .help(url.absoluteString)
            }
            .foregroundStyle(FlightDeck.inlineCode)
            .buttonStyle(.plain)
            if failed { Text("Image unavailable").foregroundStyle(FlightDeck.muted) }
        }
        .font(FlightDeck.TypeScale.secondary)
        .padding(10)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .task(id: loading) {
            guard loading else { return }
            defer { loading = false }
            failed = false
            do {
                let data = try await SourceImage.load(url, server: model.serverURL())
                let preview = await Task.detached { Self.thumbnail(data) }.value
                try Task.checkCancellation()
                guard let preview else { throw ClientError("Invalid image") }
                image = NSImage(cgImage: preview, size: .zero)
            } catch { failed = !Task.isCancelled }
        }
    }

    nonisolated static func thumbnail(_ data: Data) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let type = CGImageSourceGetType(source) as String?,
              ["public.png", "public.jpeg", "com.compuserve.gif", "org.webmproject.webp"].contains(type),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let w = properties[kCGImagePropertyPixelWidth] as? Int,
              let h = properties[kCGImagePropertyPixelHeight] as? Int,
              w > 0, h > 0, w <= 40_000_000 / h else { return nil }
        return CGImageSourceCreateThumbnailAtIndex(source, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 1280
        ] as CFDictionary)
    }
}
