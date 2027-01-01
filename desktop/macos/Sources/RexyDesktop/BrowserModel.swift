import RexyClient
import SwiftUI
import WebKit

enum PreviewWidth: String, CaseIterable {
    case desktop = "Desktop", tablet = "Tablet", phone = "Phone"

    var limit: CGFloat {
        switch self {
        case .desktop: .infinity
        case .tablet: 620
        case .phone: 375
        }
    }

    var symbol: String {
        switch self {
        case .desktop: "desktopcomputer"
        case .tablet: "ipad"
        case .phone: "iphone"
        }
    }
}

@MainActor
@Observable
final class BrowserModel: NSObject, WKNavigationDelegate, AnnotationSurface {
    let webView: WKWebView
    let scroll = BrowserScroll()
    var address = UserDefaults.standard.string(forKey: "desktop.home") ?? ""
    var title = "Browser"
    var favicon: NSImage?
    var progress: Double = 0
    let recentSites: RecentSites
    private var navigationGeneration: UUID?
    private var getPage = false
    private struct Refresh {
        var navigation: WKNavigation?
        var attempt = 0
        let url: URL
        let scroll: CGPoint
        let before: PreviewFrame?
        let generation: UUID
        var live = false
    }
    private var refresh: Refresh?
    private var retry: Refresh?
    private var responseError: Int?
    private var clientReload: URL?
    private var watchingProject = false
    @ObservationIgnored private var buildTask: Task<Void, Never>?
    private(set) var buildNotice: String? {
        didSet { refreshNotice = buildNotice }
    }
    private var retryReference: PreviewFrame?
    var heldPreview: NSImage? { refresh?.before?.image }

    private(set) var updatingPreview = false
    private(set) var needsRefresh = false
    var canRetryPreview: Bool { retry != nil && retry?.url.absoluteString == address }
    let historyImages = PreviewHistory()
    private var refreshID = UUID()
    private var refreshAgain = false
    private var progressObservation: NSKeyValueObservation?

    var displayAddress: String {
        guard let url = webView.url, url.absoluteString == address, Self.allowed(url) else { return address }
        let host = url.host ?? ""
        if url.path == "/" || url.path.isEmpty, url.query == nil && url.fragment == nil {
            return host + (url.port.map { ":\($0)" } ?? "")
        }
        return address
    }
    var issue: String?
    var refreshNotice: String?
    var confirmRefresh = false
    var comparison: NSImage? {
        historyImages.manual?.image ?? (historyImages.latest == nil ? nil : historyImages.original?.image)
    }
    private var captureID = UUID()

    func captureComparison() {
        guard pageLoaded, !loading, !closed else { return }
        let token = UUID()
        captureID = token
        Task { [weak self, webView] in
            let frame = await PreviewFrame.capture(webView, automatic: false)
            guard let self, captureID == token else { return }
            guard let frame else {
                refreshNotice = "Couldn’t capture this viewport. Try again after the page loads."
                return
            }
            historyImages.setManual(frame)
        }
    }

    func clearComparison() {
        captureID = UUID()
        retryReference = nil
        historyImages.clear()
    }

    // Navigation invalidates selection and request IDs. Only the exact local
    // address may keep its refresh association when the user reopens it.
    private(set) var localPreview: URL?

    func restorePreview(_ address: String) {
        guard let url = URL(string: address), Self.allowed(url), Self.isLoopback(url),
              url.query == nil, url.fragment == nil else { return }
        localPreview = url
    }

    func unlinkPreview() {
        resetRefresh()
        clearComparison()
        localPreview = nil
        watchingProject = false
        refreshNotice = nil
        previewRequests.removeAll()
    }
    var pageLoaded = false
    var loading = false
    var canGoBack = false
    var canGoForward = false
    var canReloadPreview: Bool {
        pageLoaded && !loading && webView.url?.absoluteString == address
    }
    var openLink: ((URL) -> Void)?
    // The canvas remeasures live nodes once WebKit adopts the new width.
    var width = PreviewWidth.desktop {
        didSet { cancelLookup() }
    }
    var zoom = 100 {
        didSet {
            invalidateSurface()
            webView.pageZoom = CGFloat(zoom) / 100
        }
    }
    var picking = false {
        didSet {
            invalidateSurface()
            tool = .select
        }
    }
    private(set) var interacting = false
    var annotating: Bool { picking && !interacting }
    var makeRoom = true

    func interact() {
        guard annotating, noteEditor == nil, reselection == nil else { return }
        inspecting = false
        cancelLookup()
        previewDrag(nil)
        interacting = true
    }

    /// Keep the page in control until WebKit verifies the retained nodes.
    func resumeAnnotations(reveal: Int? = nil, then completion: @escaping () -> Void = {}) {
        guard interacting || reveal != nil else { completion(); return }
        cancelLookup()
        guard !layouts.isEmpty else {
            invalidateSurface()
            completion()
            return
        }
        remeasureTargets(in: webView.bounds.size, reveal: reveal) { [weak self] in
            self?.interacting = false
            completion()
        }
    }

    var tool = PickTool.select {
        didSet { cancelLookup() }
    }
    private(set) var surfaceID = UUID()
    // Leaving annotation mode invalidates the overlay but still refers to the same page.
    private(set) var pageID = UUID()
    private(set) var previewRequests = Set<String>()
    private(set) var hover: SurfaceSelection?
    private(set) var hoverAppearance: WebAppearance?
    var noteEditor: WebNoteDraft?
    @ObservationIgnored private var dismissedNote: WebNoteDraft?

    func dismissNote() {
        if let noteEditor, noteEditor.value != noteEditor.initial { dismissedNote = noteEditor }
        noteEditor = nil
    }

    func openNote(_ pin: Annotation, editingText: Bool) {
        let next = WebNoteDraft(pin, editingText: editingText)
        if let old = dismissedNote, old.editingText == editingText, old.initial == next.initial,
           old.pin.surfaceID == pin.surfaceID, let target = pin.selection, old.proposal(for: target) != nil {
            next.value = old.value
            dismissedNote = nil
        }
        noteEditor = next
    }

    var reselection: Reselection?
    var reselecting: UUID? { reselection?.note }
    @ObservationIgnored var targetsChanged: ((Set<Int>, CGSize?) -> Void)?
    // Only change-only attachments may disappear on undo and return on redo.
    @ObservationIgnored var stagedTargets = Set<Int>()
    var inspecting = false
    // The isolated inspector owns the corresponding page-local handles.
    var layouts: [ElementLayout] = []
    var layout: ElementLayout? {
        guard let id = history.current?.webTargetID else { return nil }
        return layouts.last { $0.id == id && $0.matches(history.current) }
    }
    @ObservationIgnored var dragRestore: Bool?
    var previewing = false
    // Normalized WebKit bounds include wrapping and intrinsic width after editing text.
    var previewFrames: [Int: CGRect] = [:]
    var renderedFrames: [Int: CGRect] {
        let size = webView.bounds.size
        return previewFrames.mapValues { $0.applying(CGAffineTransform(scaleX: size.width, y: size.height)) }
    }
    var guides = false
    @ObservationIgnored var placementChanged: ((SurfaceSelection) -> Void)?
    var history = SelectionHistory() {
        didSet {
            guard history.current != oldValue.current || history.placements != oldValue.placements else { return }
            dragRestore = nil
            if !layouts.isEmpty {
                // One drag can both select and move. Undo restores the previous
                // focus, which may differ from the element whose position changed.
                for (id, value) in history.placements where oldValue.placements[id] != value {
                    placementChanged?(value)
                }
                for (id, old) in oldValue.placements where history.placements[id] == nil {
                    if layouts.contains(where: { $0.id == id }) { placementChanged?(old.original) }
                }
            }
            if !history.placements.isEmpty || !oldValue.placements.isEmpty || previewing {
                preview(history.current)
            }
        }
    }
    @ObservationIgnored private(set) var lookup = UUID()
    @ObservationIgnored var previewRequest = UUID()
    @ObservationIgnored private var hoverID = UUID()
    @ObservationIgnored private var hoverBusy = false
    @ObservationIgnored private var queuedHover: CGPoint?
    private var closed = false
    private var titleObservation: NSKeyValueObservation?
    private var urlObservation: NSKeyValueObservation?

    init(store: WKWebsiteDataStore, recentSites: RecentSites? = nil) {
        self.recentSites = recentSites ?? .shared
        let config = WKWebViewConfiguration()
        config.websiteDataStore = store
        scroll.install(config.userContentController)
        // Track unsaved input in the isolated world without collecting form values.
        config.userContentController.addUserScript(WKUserScript(source: """
            for (const event of ["input", "change"]) {
                addEventListener(event, () => { globalThis.rexyHasInput = true }, true)
            }
            """, injectionTime: .atDocumentStart, forMainFrameOnly: true, in: .defaultClient))
        webView = WKWebView(frame: .zero, configuration: config)
        super.init()
        webView.navigationDelegate = self
        progressObservation = webView.observe(\.estimatedProgress, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self, !self.closed else { return }
                self.progress = self.webView.estimatedProgress
            }
        }
        urlObservation = webView.observe(\.url, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self, !self.closed, self.pageLoaded, let url = self.webView.url,
                      self.address != url.absoluteString else { return }
                self.forgetPage()
                if url != self.localPreview { self.unlinkPreview() }
                self.address = url.absoluteString
                self.picking = false
                self.canGoBack = self.webView.canGoBack
                self.canGoForward = self.webView.canGoForward
            }
        }
        // WebKit can deliver the first title after didFinish. Client-side routes can change it again.
        titleObservation = webView.observe(\.title, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                self?.updateTitle()
            }
        }
    }

    func close() {
        clearComparison()
        closed = true
        resetRefresh()
        picking = false
        progressObservation?.invalidate()
        urlObservation?.invalidate()
        urlObservation = nil
        titleObservation?.invalidate()
        titleObservation = nil
        openLink = nil
        webView.navigationDelegate = nil
        webView.stopLoading()
        invalidateSurface()
    }

    nonisolated static func allowed(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = url.host, !host.isEmpty else { return false }
        return url.user == nil && url.password == nil
    }

    /// A successful edit can change just a subresource. A normal WebKit reload
    /// can reuse the previous stylesheet even after it fetches fresh HTML.
    func reload() {
        guard !updatingPreview else { return }
        if buildNotice != nil {
            checkBuildAgain()
            return
        }
        if needsRefresh {
            if canUpdatePreview { confirmRefresh = true }
            else if !getPage { refreshNotice = "Open the page again to avoid resubmitting a form." }
            else { refreshNotice = "Check the address and finish annotations before reloading." }
            return
        }
        webView.reloadFromOrigin()
    }

    private static func isLoopback(_ url: URL) -> Bool {
        ["localhost", "127.0.0.1", "::1", "[::1]"].contains(url.host?.lowercased() ?? "")
    }

    private var safeToRefresh: Bool {
        guard let url = webView.url, Self.isLoopback(url) else { return false }
        return getPage && !closed && canReloadPreview && !webView.isLoading && !picking && noteEditor == nil
    }

    // Begin before a write so a development server that replaces CSS in place
    // cannot erase the reference. Only a confirmed application advances history.
    func prepareComparison() {
        watchingProject = true
        guard safeToRefresh, !needsRefresh, !updatingPreview else { return }
        retryReference = nil
        historyImages.prepare(webView)
    }

    private func deferRefresh(_ message: String) {
        resetRefresh()
        needsRefresh = true
        refreshNotice = message
    }

    func refreshAfterEdit(hasNotes: Bool = false) {
        watchingProject = true
        if clientReload != nil {
            if hasNotes {
                deferRefresh("Files changed. Reload was paused to protect your annotations.")
                return
            }
            refreshAgain = refresh == nil
            return
        }
        if updatingPreview && (loading || !hasNotes) {
            // A live client delivers the newest state to the active observation.
            // A second pass would compare that result against itself.
            refreshAgain = refresh?.live == false
            return
        }
        guard let url = webView.url, Self.isLoopback(url), pageLoaded, !closed else { return }
        guard getPage else {
            deferRefresh("Files changed. Open the page again to avoid resubmitting a form.")
            return
        }
        guard !hasNotes, !picking, noteEditor == nil else {
            deferRefresh("Files changed. Reload was paused to protect your annotations.")
            return
        }
        guard safeToRefresh else {
            deferRefresh("Files changed. Check the address before reloading.")
            return
        }
        let token = UUID()
        buildNotice = nil
        refreshID = token
        let generation = historyImages.generation
        updatingPreview = true
        Task { [weak self, webView] in
            let position = await PreviewPosition.read(webView)
            guard let self, refreshID == token, webView.url == url else { return }
            guard let position, !position.protected else {
                deferRefresh("Files changed. This page may have unsaved input.")
                return
            }
            let before: PreviewFrame?
            if let retryReference, retryReference.position.aligns(with: position) {
                before = retryReference
            } else {
                before = await historyImages.beforeReload(webView, position: position)
            }
            let live = await PreviewBuild.hasLiveClient(webView)
            let current = await PreviewPosition.read(webView)
            guard refreshID == token, webView.url == url else { return }
            if clientReload != nil {
                refreshAgain = true
                return
            }
            guard safeToRefresh, let current, !current.protected, current.aligns(with: position) else {
                deferRefresh("Files changed. The page was in use during the update.")
                return
            }
            historyImages.cancelPreparation()
            if live, before != nil {
                let prior = Refresh(navigation: nil, url: url, scroll: current.scroll,
                                    before: before, generation: generation)
                observeBuild(prior, restoreScroll: false, live: true)
            } else {
                startRefresh(url, scroll: current.scroll, before: before, generation: generation)
            }
        }
    }

    private func startRefresh(_ url: URL, scroll: CGPoint, before: PreviewFrame?, generation: UUID, attempt: Int = 0) {
        guard let navigation = webView.reloadFromOrigin() else {
            deferRefresh("Files changed. Reload the page to see the result.")
            return
        }
        updatingPreview = true
        refresh = Refresh(navigation: navigation, attempt: attempt, url: url, scroll: scroll,
                          before: before, generation: generation)
    }

    var canUpdatePreview: Bool { getPage && canReloadPreview && !picking && !updatingPreview }

    func reloadDeferred() {
        guard canUpdatePreview, let url = webView.url else { return }
        let token = refreshID
        Task { [weak self, webView] in
            let position = await PreviewPosition.read(webView)
            guard let self, refreshID == token, canUpdatePreview, webView.url == url else { return }
            startRefresh(url, scroll: position?.scroll ?? .zero, before: nil, generation: historyImages.generation)
        }
    }

    func retryPreview() {
        guard canRetryPreview, let prior = retry, !loading else { return }
        let request = URLRequest(url: prior.url, cachePolicy: .reloadIgnoringLocalCacheData)
        guard let navigation = webView.load(request) else { return }
        updatingPreview = true
        refresh = Refresh(navigation: navigation, url: prior.url, scroll: prior.scroll,
                          before: prior.before, generation: prior.generation)
    }

    private func resetRefresh() {
        buildTask?.cancel()
        buildTask = nil
        clientReload = nil
        retryReference = nil
        buildNotice = nil
        confirmRefresh = false
        refreshID = UUID()
        refresh = nil
        retry = nil
        historyImages.cancelPreparation()
        refreshAgain = false
        updatingPreview = false
        needsRefresh = false
        refreshNotice = nil
    }

    func stopBuildCheck() {
        guard updatingPreview, !loading else { return }
        let reference = refresh?.before
        resetRefresh()
        retryReference = reference
        buildNotice = "Preview check stopped."
    }

    func checkBuildAgain() {
        guard buildNotice != nil, !updatingPreview else { return }
        refreshAfterEdit()
    }

    private func observeBuild(_ prior: Refresh, restoreScroll: Bool, live: Bool = false) {
        buildTask?.cancel()
        refresh = prior
        refresh?.navigation = nil
        refresh?.live = live
        let token = refreshID
        buildTask = Task { [weak self, webView] in
            guard self?.refreshID == token, webView.url == prior.url else { return }
            if restoreScroll {
                let script = "scrollTo({left: x, top: y, behavior: 'instant'})"
                _ = try? await webView.callAsyncJavaScript(script,
                    arguments: ["x": prior.scroll.x, "y": prior.scroll.y], in: nil, contentWorld: .defaultClient)
            }
            // Live clients replace the page themselves. For static output, space out
            // two revalidations so we do not continuously reload an unchanged page.
            let checks = live ? 15 : (prior.attempt == 1 ? 6 : 3)
            let result = await PreviewBuild.observe(webView, before: prior.before, checks: checks) {
                self?.refreshID == token && self?.safeToRefresh == true && webView.url == prior.url
            }
            guard !Task.isCancelled, let self, refreshID == token, webView.url == prior.url else { return }
            await finishBuildCheck(result, prior: prior, live: live, token: token)
        }
    }

    private func finishBuildCheck(_ result: PreviewBuild, prior: Refresh, live: Bool, token: UUID) async {
        if case .unchanged = result, !live, prior.attempt < 2 {
            let position = await PreviewPosition.read(webView)
            guard refreshID == token, webView.url == prior.url else { return }
            guard safeToRefresh, let position, !position.protected,
                  prior.before?.position.aligns(with: position) == true else {
                deferRefresh("Files changed. The page was in use during the update.")
                return
            }
            startRefresh(prior.url, scroll: prior.scroll, before: prior.before,
                         generation: prior.generation, attempt: prior.attempt + 1)
            return
        }

        refresh = nil
        updatingPreview = false
        buildTask = nil
        retryReference = prior.before
        switch result {
        case .settled(let after):
            retryReference = nil
            if historyImages.generation == prior.generation {
                historyImages.record(before: prior.before, after: after)
            }
        case .errorOverlay:
            buildNotice = "The page shows a development error. Fix the build and check again."
        case .unchanged:
            buildNotice = "No visible update yet. The build may still be running or the change may be elsewhere."
        case .unsettled:
            buildNotice = "The page is still changing. Check again when it settles."
        case .interrupted:
            deferRefresh("Files changed. The page was in use during the update.")
        }
        if refreshAgain {
            refreshAgain = false
            refreshAfterEdit()
        }
    }

    func stopLoading() {
        resetRefresh()
        webView.stopLoading()
        loading = false
        issue = nil
    }

    nonisolated static func destination(_ address: String) -> URL? {
        let value = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let host = value.prefix { $0 != ":" && $0 != "/" }
        let local = ["localhost", "127.0.0.1"].contains(String(host)) || value.hasPrefix("[::1]")
        let location = value.contains("://") ? value : (local ? "http://" : "https://") + value
        guard let url = URL(string: location), Self.allowed(url) else { return nil }
        return url
    }

    func navigate() {
        guard let url = Self.destination(address) else {
            issue = "Enter an HTTP or HTTPS address without credentials."
            return
        }
        issue = nil
        webView.load(URLRequest(url: url))
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url, Self.allowed(url) || url.absoluteString == "about:blank" else {
            decisionHandler(.cancel)
            return
        }
        if action.targetFrame == nil {
            decisionHandler(.cancel)
            if action.navigationType == .linkActivated, Self.allowed(url),
               action.request.httpMethod == "GET" {
                openLink?(url)
            }
        } else {
            if action.targetFrame?.isMainFrame == true {
                let get = action.request.httpMethod == "GET"
                if get, getPage, action.navigationType == .reload, url == webView.url,
                   Self.isLoopback(url), refresh?.navigation == nil, watchingProject {
                    decideClientReload(url, decisionHandler)
                    return
                }
                getPage = get
                clientReload = nil
            }
            decisionHandler(.allow)
        }
    }

    // A development server can request a full reload before Rexy receives the
    // edit event. Finish capturing the old document before letting WebKit replace it.
    private func decideClientReload(_ url: URL, _ decide: @escaping (WKNavigationActionPolicy) -> Void) {
        let token = refreshID
        clientReload = url
        Task { [weak self, webView, historyImages] in
            await historyImages.finishPreparation()
            let position = await PreviewPosition.read(webView)
            guard let self, !closed, refreshID == token, webView.url == url else {
                decide(.cancel)
                return
            }
            guard address == url.absoluteString, !picking, !needsRefresh, noteEditor == nil,
                  let position, !position.protected else {
                deferRefresh("Automatic reload paused to protect your work.")
                decide(.cancel)
                return
            }
            decide(.allow)
        }
    }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        if response.isForMainFrame, let http = response.response as? HTTPURLResponse, http.statusCode >= 400 {
            responseError = http.statusCode
        }
        decisionHandler(.allow)
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        scroll.started()
        responseError = nil
        refreshID = UUID()
        if navigation == nil || refresh?.navigation !== navigation {
            if clientReload != nil {
                buildTask?.cancel()
                refresh?.live = true
                refresh?.navigation = navigation
                if updatingPreview { refreshAgain = refresh == nil }
            } else {
                forgetPage()
            }
        }
        refreshNotice = nil
        navigationGeneration = recentSites.generation
        // Opening a restored address must keep the pending note through loading and retry.
        if pageLoaded || reselection == nil { picking = false }
        pageLoaded = false
        favicon = nil
        loading = true
        issue = nil
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if let clientReload, clientReload != webView.url { forgetPage() }
        let reloaded = clientReload != nil
        clientReload = nil
        if let prior = refresh, prior.navigation === navigation {
            if let responseError {
                failed(ClientError("Preview server returned HTTP \(responseError)."))
                return
            }
            refresh = nil
            retry = nil
            needsRefresh = false
            if webView.url == prior.url {
                observeBuild(prior, restoreScroll: true, live: prior.live)
            } else {
                forgetPage()
            }
        }
        if webView.url != localPreview { localPreview = nil }
        address = webView.url?.absoluteString ?? address
        if let url = webView.url, Self.allowed(url) {
            if let navigationGeneration { recentSites.record(url, startedIn: navigationGeneration) }
            loadIcon(url)
        }
        scroll.restore(in: webView)
        updateTitle()
        pageLoaded = true
        loading = false
        canGoBack = webView.canGoBack
        canGoForward = webView.canGoForward
        if reloaded, refresh == nil, refreshAgain {
            refreshAgain = false
            updatingPreview = false
            refreshAfterEdit()
        }
    }

    private func loadIcon(_ url: URL) {
        let script = """
        const link = document.querySelector('link[rel~="icon"]')
        if (!link || new URL(link.href).origin !== location.origin) return null
        const img = new Image()
        img.src = link.href
        await img.decode()
        const canvas = document.createElement('canvas')
        canvas.width = canvas.height = 32
        canvas.getContext('2d').drawImage(img, 0, 0, 32, 32)
        return canvas.toDataURL().split(',')[1]
        """
        webView.callAsyncJavaScript(script, arguments: [:], in: nil, in: .defaultClient) { [weak self] result in
            guard let self, !self.closed, self.webView.url == url,
                  case .success(let raw) = result, let value = raw as? String,
                  let bytes = Data(base64Encoded: value) else { return }
            self.favicon = NSImage(data: bytes)
        }
    }

    private func updateTitle() {
        guard !closed else { return }
        let name = webView.title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        title = name.isEmpty ? (webView.url?.host ?? "Browser") : String(name.prefix(80))
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
                 withError error: Error) {
        failed(error)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        failed(error)
    }

    private func failed(_ error: Error) {
        guard (error as NSError).code != NSURLErrorCancelled else {
            if !webView.isLoading { loading = false }
            return
        }
        clientReload = nil
        retry = refresh
        refresh = nil
        refreshAgain = false
        updatingPreview = false
        needsRefresh = retry != nil
        loading = false
        issue = error.localizedDescription
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        forgetPage()
        picking = false
        loading = false
        pageLoaded = false
        issue = "Web content stopped. Press Return in the address bar to reopen the page."
    }

    private func forgetPage() {
        clearComparison()
        resetRefresh()
        watchingProject = false
        pageID = UUID()
        previewRequests.removeAll()
    }

    func rememberPreview(_ request: String, notes: [Annotation]) {
        guard notes.allSatisfy({ note in
            if let page = note.pageID { return page == pageID }
            return note.surfaceID == surfaceID
        }) else { return }
        if let url = webView.url, Self.isLoopback(url) { localPreview = url }
        previewRequests.insert(request)
    }

    func invalidateSurface() {
        interacting = false
        dismissedNote = nil
        noteEditor = nil
        inspecting = false
        cancelLookup()
        if !layouts.isEmpty {
            webView.callAsyncJavaScript("globalThis.rexyTargets?.clear()", arguments: [:],
                                        in: nil, in: .defaultClient, completionHandler: nil)
            layouts.removeAll()
        }
        dragRestore = nil
        previewFrames = [:]
        guides = UserDefaults.standard.bool(forKey: "desktop.showGuides")
        placementChanged = nil
        targetsChanged = nil
        reselection = nil
        stagedTargets.removeAll()
        history = SelectionHistory()
        surfaceID = UUID()
    }

    func cancelLookup() {
        lookup = UUID()
        hoverID = UUID()
        hoverAppearance = nil
        hoverBusy = false
        queuedHover = nil
        hover = nil
    }

    func endHover() {
        hoverAppearance = nil
        // Leaving the canvas invalidates hover only. A click may still be resolving.
        if hoverBusy { hoverID = UUID() }
        hoverBusy = false
        queuedHover = nil
        hover = nil
    }

    func highlight(_ point: CGPoint, in viewport: CGSize) {
        guard annotating, tool != .region, noteEditor == nil else { return }
        guard !hoverBusy else {
            queuedHover = point
            return
        }
        hoverBusy = true
        let request = hoverID
        inspectPoint(point, in: viewport, region: nil, details: false) { [weak self] value in
            guard let self, self.hoverID == request else { return }
            self.hoverBusy = false
            if self.hover != value { self.hover = value }
            if let next = self.queuedHover {
                self.queuedHover = nil
                self.highlight(next, in: viewport)
            }
        }
    }

    var missedTarget: String { "Select a visible element." }

    func sizeChanged(_ size: CGSize) {
        guard size.width > 0, size.height > 0 else { return }
        cancelLookup()
        guard picking, !layouts.isEmpty else {
            invalidateSurface()
            return
        }
        remeasureTargets(in: size)
    }

    func annotation(tabID: UUID, selection: SurfaceSelection) -> Annotation {
        Annotation(tabID: tabID, surfaceID: surfaceID, selection: selection, origin: webView.url, pageID: pageID)
    }

    /// Only a deliberate selection may read text and allocate a DOM handle.
    func inspect(at point: CGPoint, in size: CGSize, region: CGRect?,
                         completion: @escaping (SurfaceSelection?) -> Void) {
        inspectPoint(point, in: size, region: region, details: region == nil, completion: completion)
    }

    private func inspectPoint(_ point: CGPoint, in size: CGSize, region: CGRect?, details: Bool,
                              completion: @escaping (SurfaceSelection?) -> Void) {
        guard annotating, !closed, size.width > 0, size.height > 0 else {
            completion(nil)
            return
        }
        let token = lookup
        let hoverToken = hoverID
        let script = details ? "const node = document.elementFromPoint(x * innerWidth, y * innerHeight);\n" + Self.describeElement : WebAppearance.script + "\n" + """
        if (area) return ["region", 0, 0, 0, 0, innerWidth, innerHeight]
        const node = document.elementFromPoint(x * innerWidth, y * innerHeight)
        if (!node) return null
        const rect = node.getBoundingClientRect()
        return [node.localName, rect.left, rect.top, rect.width, rect.height, innerWidth, innerHeight, JSON.stringify(appearance(node))]
        """
        let arguments: [String: Any] = ["x": point.x / size.width, "y": point.y / size.height, "area": region != nil]
        webView.callAsyncJavaScript(script, arguments: arguments, in: nil, in: .defaultClient) { [weak self] result in
            guard let self, self.lookup == token, self.annotating, !self.closed else { return }
            if details, case .success(let value) = result {
                completion(self.decodeTarget(value, size: size))
                return
            }
            guard case .success(let value) = result, let fields = value as? [Any],
                  fields.count == (region == nil ? 8 : 7), let tag = fields.first as? String,
                  let values = Array(fields[1...6]) as? [NSNumber] else {
                completion(nil)
                return
            }
            let numbers = values.map { CGFloat($0.doubleValue) }
            if let region {
                let css = CGSize(width: numbers[4], height: numbers[5])
                completion(SurfaceSelection(region: region, viewport: size, sourceSize: css))
            } else {
                guard self.hoverID == hoverToken, let json = fields.last as? String else { return }
                self.hoverAppearance = try? JSONDecoder().decode(WebAppearance.self, from: Data(json.utf8))
                completion(SurfaceSelection(tag: tag, geometry: numbers, viewport: size, offset: .zero))
            }
        }
    }
}
