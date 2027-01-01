import AVKit
import PDFKit
import QuickLookUI
import RexyClient
import SwiftUI

/// A provider can suggest a preview, but opening the file requires a click.
/// Never resolve a path relative to a different project after a switch.
struct ReplyResource {
    let title: String
    let url: URL

    enum Kind { case movie, photo, pdf, document, website }

    var kind: Kind {
        guard url.scheme == "rexy-file" else { return .website }
        switch url.pathExtension.lowercased() {
        case "mov", "mp4", "m4v": return .movie
        case "png", "jpg", "jpeg", "heic", "gif", "webp": return .photo
        case "pdf": return .pdf
        case "docx", "xlsx", "pptx", "pages", "key", "numbers": return .document
        default: return .website
        }
    }

    var symbol: String {
        switch kind {
        case .movie: "film"
        case .photo: "photo"
        case .pdf, .document: "doc"
        case .website: "globe"
        }
    }

    static func parse(_ line: String, project: URL?) -> Self? {
        guard line.utf8.count <= 4096,
              let match = line.wholeMatch(of: #/!?\[([^\]\n]*)\]\(([^()\n]+)\)/#),
              let url = ReplyLinks.route(String(match.2), root: project, projectLinks: project != nil),
              url.scheme != "rexy-file" || url.fragment == nil else { return nil }
        let item = Self(title: match.1.isEmpty ? url.lastPathComponent : String(match.1), url: url)
        if url.scheme == "rexy-file" { return item.kind == .website ? nil : item }
        return BrowserModel.allowed(url) ? item : nil
    }

    func resolve(project: URL?, current: URL?) -> URL? {
        guard url.scheme == "rexy-file", let project, project == current,
              let file = WorkspaceReference.file(String(url.path.dropFirst()), root: project),
              WorkspaceReference.isAvailable(file),
              file.pathExtension.lowercased() == url.pathExtension.lowercased() else { return nil }
        return file
    }
}

struct ReplyPreview: View {
    @EnvironmentObject private var model: DesktopModel
    let item: ReplyResource
    let project: URL?
    @State private var file: URL?
    @State private var failed = false

    var body: some View {
        let local = item.url.scheme == "rexy-file"
        VStack(alignment: .leading, spacing: 8) {
            Button {
                if local {
                    if file != nil {
                        file = nil
                    } else {
                        let span = DesktopTelemetry.begin(.media)
                        file = item.resolve(project: project, current: model.hasProject ? model.root : nil)
                        failed = file == nil
                        span?.end([.cancelled: failed ? 1 : 0])
                    }
                } else {
                    model.follow(item.url)
                }
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: item.symbol)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: item.title).lineLimit(2)
                        Text(verbatim: local ? String(item.url.path.dropFirst()) : item.url.absoluteString)
                            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                            .lineLimit(1).truncationMode(.middle)
                    }
                    Spacer()
                    if local { Text(file == nil ? "Preview" : "Close").fixedSize() }
                    else { Image(systemName: "arrow.up.right") }
                }
                .padding(10).contentShape(Rectangle())
            }
            .buttonStyle(ControlStyle())
            .help(local ? "Preview project file" : "Open in Browser")
            if failed { Text("File unavailable in this project.").foregroundStyle(FlightDeck.muted).padding(8) }
            if let file, model.root == project {
                Group {
                    switch item.kind {
                    case .pdf: PDFPagePreview(file: file)
                    case .movie, .photo: ProjectMedia(file: file, movie: item.kind == .movie)
                    case .document: ProjectPreview(file: file)
                    case .website: EmptyView()
                    }
                }
                .frame(maxWidth: .infinity).frame(height: 320)
            }
        }
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }
}

private struct ProjectMedia: View {
    let file: URL
    let movie: Bool
    @State private var image: CGImage?
    @State private var player: AVPlayer?
    @State private var failed = false

    var body: some View {
        Group {
            if let player {
                VideoPlayer(player: player).onDisappear { player.pause() }
            } else if let image {
                Image(image, scale: 2, label: Text(verbatim: file.lastPathComponent))
                    .resizable().scaledToFit()
            } else if failed {
                Text("Preview unavailable.").foregroundStyle(FlightDeck.muted)
            } else {
                ProgressView()
            }
        }
        .task(id: file) {
            guard image == nil, player == nil else { return }
            let span = DesktopTelemetry.begin(.mediaLoad)
            defer { span?.end([.cancelled: Task.isCancelled || failed ? 1 : 0]) }
            if movie {
                let asset = AVURLAsset(url: file, options: [
                    AVURLAssetReferenceRestrictionsKey: AVAssetReferenceRestrictions.forbidAll.rawValue
                ])
                let playable = try? await asset.load(.isPlayable)
                guard !Task.isCancelled else { return }
                if playable == true { player = AVPlayer(playerItem: AVPlayerItem(asset: asset)) }
                else { failed = true }
            } else {
                let result = await ReplyImage.localThumbnail(file)
                guard !Task.isCancelled else { return }
                image = result
                failed = result == nil
            }
        }
    }
}

// Draw one page at a time. Avoid a nested PDF scroll view competing
// with transcript navigation, and never run a document action.
private actor PDFPages {
    private var document: PDFDocument?

    func thumbnail(_ url: URL, index: Int) -> (CGImage, Int)? {
        guard !Task.isCancelled else { return nil }
        if document == nil { document = PDFDocument(url: url) }
        guard let document, !document.isLocked, let page = document.page(at: index),
              let image = page.thumbnail(of: CGSize(width: 1280, height: 560), for: .cropBox)
                  .cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        return (image, document.pageCount)
    }
}

private struct PDFPagePreview: View {
    let file: URL
    @State private var pages = PDFPages()
    @State private var index = 0
    @State private var count = 0
    @State private var image: CGImage?
    @State private var failed = false

    var body: some View {
        VStack {
            if let image {
                Image(image, scale: 2, label: Text("PDF preview, page \(index + 1)")).resizable().scaledToFit()
            } else if failed {
                Text("Cannot preview this PDF.").foregroundStyle(FlightDeck.muted)
            } else {
                ProgressView()
            }
            if count > 1 {
                HStack {
                    Button { index -= 1 } label: { Image(systemName: "chevron.left") }
                        .iconControl("Previous page").disabled(index == 0)
                    Text("\(index + 1) / \(count)").monospacedDigit()
                    Button { index += 1 } label: { Image(systemName: "chevron.right") }
                        .iconControl("Next page").disabled(index + 1 >= count)
                }
            }
        }
        .padding(.bottom, 8)
        .task(id: index) {
            let span = DesktopTelemetry.begin(.pdfPage)
            image = nil
            let result = await pages.thumbnail(file, index: index)
            span?.end([.cancelled: Task.isCancelled || result == nil ? 1 : 0])
            guard !Task.isCancelled else { return }
            failed = result == nil
            image = result?.0
            count = result?.1 ?? count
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
