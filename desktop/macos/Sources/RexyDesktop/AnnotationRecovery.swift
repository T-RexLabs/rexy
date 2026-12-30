import RexyClient
import SwiftUI

/// One tentative pick. The page owns its lifetime, never the saved draft.
struct Reselection {
    enum Source { case composer, context }
    let note: UUID
    let source: Source
    let tab: UUID
    let layout: LayoutMode
    let wasPicking: Bool
}

extension DesktopModel {
    func isSavedSelection(_ pin: Annotation) -> Bool {
        guard pin.selection != nil else { return false }
        guard let surface = pin.surfaceID else { return pin.selection?.unit == .css }
        guard let tab = tabs.items.first(where: { $0.id == pin.tabID }) else { return true }
        switch tab.content {
        case .browser(let browser): return browser.surfaceID != surface || !browser.picking
        case .app: return tabs.appWindow.surfaceID != surface
        default: return true
        }
    }

    /// The site narrows the choice of tabs. It never proves that an element is the same.
    func reselect(_ pin: Annotation, from source: Reselection.Source = .composer) {
        guard isSavedSelection(pin), annotations.contains(where: { $0.id == pin.id }),
              !busy, !editingWebNote else { return }
        let matches = tabs.items.filter { tab in
            guard case .browser(let browser) = tab.content,
                  let url = browser.pageLoaded ? browser.webView.url : URL(string: browser.address)
            else { return false }
            return BrowserModel.allowed(url) && pin.matchesSite(url)
        }
        let destination = matches.first { $0.id == tabs.active.id }
            ?? matches.first { $0.id == pin.tabID }
            ?? (matches.count == 1 ? matches.first : nil)
        guard let destination, case .browser(let browser) = destination.content else {
            error = matches.isEmpty
                ? "Open the original site in a browser tab, then choose Reselect. Your note is still saved."
                : "Select the browser tab you want to use, then choose Reselect."
            return
        }
        guard browser.noteEditor == nil, browser.reselection == nil else {
            error = "Finish editing the note on that page first."
            return
        }
        let session = Reselection(note: pin.id, source: source, tab: tabs.active.id,
                                  layout: layout, wasPicking: browser.picking)
        review.showingDraft = false
        revealWorkspace()
        tabs.select(destination)
        browser.resumeAnnotations { browser.beginReselection(session) }
    }

    func cancelReselection(in browser: BrowserModel) {
        guard let session = browser.reselection else { return }
        if browser.loading && !browser.pageLoaded { browser.stopLoading() }
        browser.endReselection()
        returnFromReselection(session, in: browser, cancelled: true)
    }

    private func returnFromReselection(_ session: Reselection, in browser: BrowserModel, cancelled: Bool) {
        guard case .browser(let active) = tabs.active.content, active === browser,
              annotations.contains(where: { $0.id == session.note }) else { return }
        // A confirmed change from the composer stays on the page for inspection.
        if session.source == .composer && !cancelled { return }
        if let original = tabs.items.first(where: { $0.id == session.tab }), original.id != tabs.active.id {
            if session.source != .composer { review.returningToTab = original.id }
            tabs.select(original)
        }
        layout = session.layout
        if session.source == .composer {
            if layout != .workspace { composerRequest = UUID() }
        } else {
            review.showingDraft = session.source == .context
            review.attachmentFocus = session.note
        }
    }

    func recoveryIssue(for target: SurfaceSelection, replacing pin: Annotation, in browser: BrowserModel) -> String? {
        if let id = target.webTargetID {
            if annotations.contains(where: {
                $0.id != pin.id && $0.surfaceID == browser.surfaceID && $0.selection?.webTargetID == id
            }) || browser.history.placements[id] != nil {
                return "Already in use. Choose another element."
            }
        }
        if pin.selection?.replacementText != nil && target.editableText == nil {
            return "Choose an element with editable text."
        }
        return nil
    }

    func confirmReselection(_ target: SurfaceSelection, in browser: BrowserModel) async -> Bool {
        guard let session = browser.reselection, !busy, await browser.stillMatches(target),
              browser.reselecting == session.note, !busy, browser.picking, browser.pageLoaded,
              case .browser(let active) = tabs.active.content, active === browser,
              let pin = annotations.first(where: { $0.id == session.note }), isSavedSelection(pin),
              recoveryIssue(for: target, replacing: pin, in: browser) == nil,
              let page = browser.webView.url, BrowserModel.allowed(page),
              let updated = pin.reselected(on: page, tabID: tabs.active.id, surfaceID: browser.surfaceID,
                                           pageID: browser.pageID, target: target),
              let value = updated.selection else { return false }
        browser.endReselection(confirmed: true)
        browser.history.record(value)
        stageWebChange(updated, in: browser)
        returnFromReselection(session, in: browser, cancelled: false)
        return true
    }
}

extension BrowserModel {
    // A framework may replace an element between the pick and confirmation.
    // Recheck the isolated handle, never whatever happens to occupy its old coordinates.
    func stillMatches(_ target: SurfaceSelection) async -> Bool {
        guard picking, webView.bounds.size == target.viewport else { return false }
        guard let handle = target.webTargetID else { return target.isRegion }
        let token = lookup
        let script = "const node = globalThis.rexyTargets?.get(handle)\n" + Self.describeElement
        guard let json = try? await webView.callAsyncJavaScript(script, arguments: ["handle": handle],
                                                               contentWorld: .defaultClient) as? String,
              token == lookup, let layout = try? JSONDecoder().decode(ElementLayout.self, from: Data(json.utf8))
        else { return false }
        return layout.selection(in: webView.bounds.size) == target.original
    }

    func beginReselection(_ session: Reselection) {
        // Changing picking invalidates the surface. Install the session afterwards.
        if pageLoaded && !picking { picking = true }
        cancelLookup()
        reselection = session
    }

    func endReselection(confirmed: Bool = false) {
        cancelLookup()
        guard let session = reselection else { return }
        reselection = nil
        if !confirmed && !session.wasPicking && picking { picking = false }
    }
}

/// Keep tentative picks outside placement history. Cancel must leave every preview as it was.
struct ReselectionCanvas: View {
    @EnvironmentObject private var model: DesktopModel
    let browser: BrowserModel
    let pin: Annotation
    @State private var candidate: SurfaceSelection?
    @State private var changed = false
    @State private var confirming = false
    @GestureState private var drag: DragGesture.Value?
    @FocusState private var focused: Bool
    private var region: Bool { pin.selection?.isRegion == true }

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topLeading) {
                Color.clear.contentShape(Rectangle())
                    .gesture(DragGesture(minimumDistance: 0)
                        .updating($drag) { value, state, _ in state = value }
                        .onEnded { value in
                            guard !confirming else { return }
                            browser.cancelLookup()
                            candidate = nil
                            changed = false
                            let area = region ? CGRect(origin: value.startLocation, size: value.translation) : nil
                            browser.inspect(at: value.startLocation, in: proxy.size, region: area) { selection in
                                candidate = selection
                                changed = selection == nil
                            }
                        })
                    .onContinuousHover { phase in
                        if case .active(let point) = phase, !region {
                            browser.highlight(point, in: proxy.size)
                        } else { browser.endHover() }
                    }
                    .focusable().focused($focused).focusEffectDisabled()
                    .onKeyPress(.escape) { model.cancelReselection(in: browser); return .handled }
                    .accessibilityLabel(region ? "Draw a new region" : "Choose a new element")
                if region, let drag {
                    outline(CGRect(origin: drag.startLocation, size: drag.translation).standardized)
                } else if let item = candidate ?? browser.hover {
                    outline(item.bounds)
                }
                let anchor = candidate ?? pin.selection?.resized(to: proxy.size)
                controls
                    .padding(10)
                    .frame(maxWidth: .infinity, maxHeight: .infinity,
                           alignment: anchor?.prefersTopPalette(in: proxy.size) == true ? .top : .bottom)
            }
            .onAppear { focused = true }
            .onChange(of: proxy.size) {
                candidate = nil
                browser.sizeChanged(proxy.size)
            }
        }
    }

    private func outline(_ frame: CGRect) -> some View {
        Rectangle().strokeBorder(FlightDeck.accent, lineWidth: 2)
            .frame(width: frame.width, height: frame.height)
            .position(x: frame.midX, y: frame.midY).allowsHitTesting(false)
    }

    private var controls: some View {
        let issue = candidate.flatMap { model.recoveryIssue(for: $0, replacing: pin, in: browser) }
        return VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: model.attachmentTitle(pin)).font(FlightDeck.TypeScale.label).lineLimit(2)
            if let issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            } else if changed {
                Text(region ? "Draw a larger region." : "Target unavailable. Select it again.")
                    .foregroundStyle(FlightDeck.warning)
            } else if let candidate {
                if candidate.webTitle != pin.targetTitle {
                    Label { Text(verbatim: candidate.webTitle) } icon: { Image(systemName: "arrow.right") }
                        .lineLimit(2)
                }
                if let replacement = pin.selection?.replacementText {
                    Text("The page will see “\(replacement)” in the preview.").lineLimit(2)
                }
            } else {
                Text(region ? "Draw a new region." : "Select a new element.").foregroundStyle(FlightDeck.muted)
            }
            HStack {
                Button("Cancel") { model.cancelReselection(in: browser) }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Use selection") {
                    guard let target = candidate else { return }
                    confirming = true
                    Task {
                        if !(await model.confirmReselection(target, in: browser)) {
                            candidate = nil
                            changed = true
                        }
                        confirming = false
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(candidate == nil || issue != nil || model.busy || confirming)
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .padding(12)
        .frame(maxWidth: 310)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 12))
        .shadow(color: .black.opacity(0.25), radius: 8, y: 3)
    }
}
