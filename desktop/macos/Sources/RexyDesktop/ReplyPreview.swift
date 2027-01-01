import AVKit
import RexyClient
import SwiftUI

/// A provider can suggest a preview, but opening the file requires a click.
/// Never resolve a path relative to a different project after a switch.
struct ReplyResource {
    let title: String
    let url: URL

    enum Kind { case movie, audio, photo, pdf, document, website }

    var kind: Kind {
        guard url.scheme == "rexy-file" else { return .website }
        switch url.pathExtension.lowercased() {
        case "mov", "mp4", "m4v": return .movie
        case "m4a", "aac", "mp3", "wav", "flac", "aiff": return .audio
        case "png", "jpg", "jpeg", "heic", "gif", "webp": return .photo
        case "pdf": return .pdf
        case "docx", "xlsx", "pptx", "pages", "key", "numbers": return .document
        default: return .website
        }
    }

    var symbol: String {
        switch kind {
        case .movie: "film"
        case .audio: "waveform"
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

/// Switching slides never fetches a remote image or opens a local file.
struct ReplyGallery: View {
    let items: [ReplyResource]
    let project: URL?
    var shared: ReplyInspection?
    @State private var fallback = ReplyInspection()

    private var state: ReplyInspection { shared ?? fallback }
    private var index: Int { min(state.slide, items.count - 1) }

    var body: some View {
        VStack(spacing: 6) {
            HStack(spacing: 8) {
                Label("Images", systemImage: "photo.on.rectangle")
                Spacer()
                Button { state.slide = index - 1 } label: { Image(systemName: "chevron.left") }
                    .iconControl("Previous image", size: .compact).disabled(index == 0)
                Text("\(index + 1) / \(items.count)").monospacedDigit()
                Button { state.slide = index + 1 } label: { Image(systemName: "chevron.right") }
                    .iconControl("Next image", size: .compact).disabled(index + 1 == items.count)
            }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            let item = items[index]
            if item.url.scheme == "rexy-file" {
                ReplyPreview(item: item, project: project).id(index)
            } else {
                ReplyImage(url: item.url, alt: item.title).id(index)
            }
        }
    }
}

struct ReplyPreview: View {
    @EnvironmentObject private var model: DesktopModel
    let item: ReplyResource
    let project: URL?
    var shared: ReplyInspection?
    @State private var fallback = ReplyInspection()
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
                    if local { Text(failed ? "Retry" : file == nil ? "Preview" : "Close").fixedSize() }
                    else { Image(systemName: "arrow.up.right") }
                }
                .padding(10).contentShape(Rectangle())
            }
            .buttonStyle(ControlStyle())
            .help(local ? "Preview project file" : "Open in Browser")
            if failed { Text("File unavailable in this project.").foregroundStyle(FlightDeck.muted).padding(8) }
            if let file, let project, model.hasProject, model.root == project {
                Group {
                    switch item.kind {
                    case .pdf: PDFPagePreview(file: file, state: shared ?? fallback)
                    case .movie, .audio, .photo: ProjectMedia(file: file, kind: item.kind)
                    case .document: DocumentPreview(file: file, project: project, item: item)
                    case .website: EmptyView()
                    }
                }
                .id(file)
                .frame(maxWidth: .infinity)
                .frame(height: item.kind == .photo ? nil : item.kind == .audio ? 80 : 320)
                .frame(maxHeight: 320)
                .padding(.bottom, item.kind == .photo ? 10 : 0)
            }
        }
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }
}

private struct AudioControls: NSViewRepresentable {
    let player: AVPlayer

    func makeNSView(context: Context) -> AVPlayerView {
        let view = AVPlayerView()
        view.controlsStyle = .inline
        view.showsFullScreenToggleButton = false
        view.player = player
        return view
    }

    func updateNSView(_ view: AVPlayerView, context: Context) {}

    static func dismantleNSView(_ view: AVPlayerView, coordinator: ()) {
        view.player?.pause()
        view.player = nil
    }
}

private struct ProjectMedia: View {
    let file: URL
    let kind: ReplyResource.Kind
    @State private var image: CGImage?
    @State private var player: AVPlayer?
    @State private var durationLabel = ""
    @State private var failed = false

    var body: some View {
        Group {
            if let player {
                VStack(spacing: 6) {
                    if kind == .audio {
                        AudioControls(player: player).padding(.horizontal, 10)
                    } else {
                        VideoPlayer(player: player)
                    }
                    Text(verbatim: durationLabel)
                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                        .padding(.bottom, 8)
                }
                .onDisappear { player.pause() }
            } else if let image {
                PreviewPhoto(image: NSImage(cgImage: image, size: .zero), title: file.lastPathComponent)
            } else if failed {
                Text(kind == .photo ? "Cannot display this image." : "Cannot play this recording.")
                    .foregroundStyle(FlightDeck.muted)
            } else {
                ProgressView()
            }
        }
        .task(id: file) {
            guard image == nil, player == nil else { return }
            let span = DesktopTelemetry.begin(.mediaLoad)
            defer { span?.end([.cancelled: Task.isCancelled || failed ? 1 : 0]) }
            if kind == .movie || kind == .audio {
                let asset = AVURLAsset(url: file, options: [
                    AVURLAssetReferenceRestrictionsKey: AVAssetReferenceRestrictions.forbidAll.rawValue
                ])
                let playable = try? await asset.load(.isPlayable, .duration)
                guard !Task.isCancelled else { return }
                guard let (canPlay, duration) = playable, canPlay, duration.seconds.isFinite,
                      duration.seconds > 0 else { failed = true; return }
                let time = Duration.seconds(duration.seconds).formatted(.time(pattern: .minuteSecond))
                durationLabel = "\(kind == .movie ? "Video" : "Audio") · \(time)"
                player = AVPlayer(playerItem: AVPlayerItem(asset: asset))
            } else {
                let result = await ReplyImage.localThumbnail(file)
                guard !Task.isCancelled else { return }
                image = result
                failed = result == nil
            }
        }
    }
}
