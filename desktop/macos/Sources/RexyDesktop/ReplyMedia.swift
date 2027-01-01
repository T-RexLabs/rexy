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

    static func decorate(_ part: inout AttributedString, root: URL?, projectLinks: Bool, pageLinks: Bool = false) {
        let original = part
        for run in original.runs {
            if let link = run.link {
                if pageLinks, let match = link.relativeString.wholeMatch(of: #/(?:\.\/)?([a-fA-F0-9-]{36})\.md(?:#.*)?/#),
                   let id = UUID(uuidString: String(match.1)) {
                    part[run.range].link = URL(string: "rexy-page:/" + id.uuidString)
                    part[run.range].underlineStyle = .single
                    continue
                }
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

        // The provider may cite the pre-redirect address. Preserve the actual
        // destination and query. Only borrow an unambiguous display title.
        private func variant(_ address: URL) -> URL? {
            guard let key = Workspace.pageKey(address), var parts = URLComponents(url: key, resolvingAgainstBaseURL: false) else { return nil }
            if let host = parts.host, host.hasPrefix("www.") { parts.host = String(host.dropFirst(4)) }
            if parts.percentEncodedPath.count > 1, parts.percentEncodedPath.hasSuffix("/") {
                parts.percentEncodedPath.removeLast()
            }
            return parts.url
        }

        func displayTitle(_ saved: [URL: String]) -> String {
            if let key = Workspace.pageKey(url), let name = saved[key] { return name }
            if let key = variant(url) {
                let matches = Set(saved.compactMap { variant($0.key) == key ? $0.value : nil })
                if matches.count == 1, let title = matches.first { return title }
            }
            let label = title.replacingOccurrences(of: #"(?i)^source:\s*"#, with: "", options: .regularExpression)
            let domain = (url.host ?? "").lowercased().replacingOccurrences(of: "www.", with: "")
            let generic = label != title || label.lowercased() == domain || domain.hasPrefix(label.lowercased() + ".") ||
                label == url.absoluteString || label.allSatisfy(\.isNumber)
            if !generic && !label.isEmpty { return label }
            // Never fabricate a page title. Show the path when no title was recorded.
            return url.path.isEmpty || url.path == "/" ? domain : (url.host ?? domain) + url.path
        }
    }
}

struct ReplySources: View {
    @EnvironmentObject private var model: DesktopModel
    let sources: [ReplyLinks.Source]
    let operations: [Event]
    @State private var expanded = false
    @State private var titles = [URL: String]()

    var body: some View {
        if !sources.isEmpty {
            DisclosureGroup("Sources · \(sources.count)", isExpanded: $expanded) {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(sources) { source in
                        Button {
                            model.follow(source.url)
                        } label: {
                            HStack(alignment: .firstTextBaseline, spacing: 10) {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(verbatim: source.displayTitle(titles))
                                        .font(FlightDeck.TypeScale.interface.weight(.medium))
                                        .foregroundStyle(FlightDeck.text)
                                        .multilineTextAlignment(.leading).lineLimit(3)
                                    Text(verbatim: source.url.host ?? "").font(FlightDeck.TypeScale.caption)
                                        .foregroundStyle(FlightDeck.muted)
                                }
                                Spacer(minLength: 4)
                                Image(systemName: "arrow.up.right")
                            }
                            .padding(.vertical, 8).padding(.horizontal, 12)
                            .contentShape(Rectangle())
                        }
                        .help(source.url.absoluteString)
                        if source.id != sources.last?.id { Hairline() }
                    }
                }
                .buttonStyle(.plain)
                .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                .padding(.top, 5)
            }
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.inlineCode)
            .task(id: expanded ? model.activeChat : nil) {
                guard expanded, let chat = model.activeChat, let server = model.workspace else { return }
                let saved = await server.pageTitles(session: chat.id, operations: operations)
                if !Task.isCancelled, chat == model.activeChat { titles = saved }
            }
        }
    }
}

struct ReplyImage: View {
    @EnvironmentObject private var model: DesktopModel
    let url: URL
    let alt: String
    @State private var enlarged = false
    @State private var loading = false
    @State private var failed = false
    @State private var image: NSImage?

    // Rendering a reply, including a restored transcript, must not contact a tracking URL.
    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            if let image {
                Button { enlarged = true } label: {
                    Image(nsImage: image).resizable().scaledToFit()
                        .frame(maxWidth: image.size.width, maxHeight: min(320, image.size.height))
                        .clipShape(RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                }
                .buttonStyle(.plain).accessibilityLabel("Enlarge image").help("Enlarge image")
                .sheet(isPresented: $enlarged) {
                    VStack(alignment: .leading, spacing: 12) {
                        Image(nsImage: image).resizable().scaledToFit().accessibilityLabel(alt)
                        HStack {
                            Text(verbatim: alt).lineLimit(2)
                            Spacer()
                            Button("Done") { enlarged = false }.keyboardShortcut(.cancelAction)
                        }
                    }
                    .padding(16).frame(width: 720, height: 520).background(FlightDeck.background)
                }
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
            let span = DesktopTelemetry.begin(.media)
            defer { span?.end([.cancelled: Task.isCancelled || failed ? 1 : 0]) }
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
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        return thumbnail(source, local: false)
    }

    nonisolated static func localThumbnail(_ url: URL) async -> CGImage? {
        guard url.isFileURL, let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
        return thumbnail(source, local: true)
    }

    nonisolated private static func thumbnail(_ source: CGImageSource, local: Bool) -> CGImage? {
        guard let type = CGImageSourceGetType(source) as String?,
              ["public.png", "public.jpeg", "com.compuserve.gif", "org.webmproject.webp"].contains(type) || (local && type == "public.heic"),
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
