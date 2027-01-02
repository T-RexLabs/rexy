import RexyClient
import SwiftUI
import WebKit

private struct WebContent: NSViewRepresentable {
    let webView: WKWebView
    let size: CGSize

    // SwiftUI can briefly shrink the host when it switches tabs. Resizing a page
    // with viewport-relative heights then changes WebKit's scroll position.
    func makeNSView(context: Context) -> NSView {
        let host = NSView()
        host.autoresizesSubviews = false
        host.addSubview(webView)
        return host
    }

    func updateNSView(_ host: NSView, context: Context) {
        if size.width > 0, size.height > 0, webView.frame.size != size {
            webView.frame = CGRect(origin: .zero, size: size)
        }
    }
}

struct BrowserPane: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    @Bindable var browser: BrowserModel
    @FocusState private var addressFocused: Bool
    @State private var compare = false

    private var savedNote: Annotation? {
        model.annotations.first { $0.id == browser.reselecting }
    }

    var body: some View {
        VStack(spacing: 0) {
            addressBar.disabled(browser.noteEditor != nil || savedNote != nil)
                .overlay(alignment: .bottomLeading) {
                    if browser.loading { ProgressView(value: browser.progress).progressViewStyle(.linear) }
                }
            if browser.pageLoaded, let issue = browser.issue {
                HStack {
                    Text(issue).lineLimit(2)
                    Spacer()
                    Button { browser.issue = nil } label: { Image(systemName: "xmark") }
                        .iconControl("Dismiss browser error")
                }
                .buttonStyle(.plain)
                .foregroundStyle(FlightDeck.warning)
                .padding(8)
            }
            Hairline()
            ZStack {
                GeometryReader { proxy in
                    WebContent(webView: browser.webView, size: proxy.size)
                        .id(tabID)
                        .allowsHitTesting(!browser.annotating)
                        .accessibilityHidden(browser.annotating)
                }
                if !browser.pageLoaded {
                    if browser.loading, let held = browser.heldPreview {
                        Image(nsImage: held).resizable().scaledToFit()
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .background(FlightDeck.field)
                            .accessibilityLabel("Previous preview")
                    } else if browser.loading {
                        VStack {
                            ProgressView("Opening page…")
                            if savedNote != nil { cancelRecovery }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(FlightDeck.field)
                    } else {
                        let hasAddress = !browser.address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        let heading = hasAddress ? "Page not loaded" : "Open a website"
                        EmptyPane(title: browser.issue == nil ? heading : "Couldn’t open this page",
                                  icon: browser.issue == nil ? "globe" : "exclamationmark.triangle",
                                  detail: browser.issue ?? (hasAddress ? nil : "Enter a web address above.")) {
                            if let savedNote, hasAddress {
                                Text(verbatim: model.attachmentTitle(savedNote)).lineLimit(2)
                                Button(browser.issue == nil ? "Open & Reselect" : "Retry & Reselect") {
                                    browser.navigate()
                                }
                                cancelRecovery
                            } else if browser.canRetryPreview {
                                Button("Retry preview") { browser.retryPreview() }
                            } else if hasAddress {
                                Button(browser.issue == nil ? "Open Address" : "Try Again") { browser.navigate() }
                            }
                        }
                        .centered
                        .background(FlightDeck.field)
                    }
                } else if browser.annotating, let savedNote {
                    ReselectionCanvas(browser: browser, pin: savedNote).id(savedNote.id)
                } else if browser.annotating {
                    if browser.guides, let info = browser.layout, let target = browser.history.current, !target.isRegion {
                        LayoutGuides(info: info, target: target, previewing: browser.previewing)
                    }
                    SelectionCanvas(tabID: tabID, surface: browser, previewDrag: browser.previewDrag,
                                    previewing: browser.previewing, rendered: browser.renderedFrames)
                        .overlay {
                            WebAnnotationMenu(browser: browser, tabID: tabID, model: model)
                                .allowsHitTesting(browser.noteEditor == nil)
                        }
                }
            }
            .clipped()
            .frame(maxWidth: browser.width.limit)
            .frame(maxWidth: .infinity)
            .background(FlightDeck.background)
            .overlay(alignment: .top) { previewNotice }
            Hairline()
            footer.disabled(browser.noteEditor != nil || savedNote != nil)
        }
        .task(id: tabID) {
            // Wait for the new pane's field editor to join the window.
            await Task.yield()
            guard !Task.isCancelled, tabID == model.tabs.active.id,
                  !browser.pageLoaded, !browser.loading, savedNote == nil else { return }
            addressFocused = true
        }
        .onChange(of: browser.pageLoaded) {
            guard browser.pageLoaded, let session = browser.reselection else { return }
            guard let page = browser.webView.url, BrowserModel.allowed(page),
                  savedNote?.matchesSite(page) == true else {
                model.cancelReselection(in: browser)
                model.error = "The page opened on a different site. Your note is still saved."
                return
            }
            browser.beginReselection(session)
        }
        .onChange(of: model.tabs.focusAddress) { addressFocused = true }
        .onDisappear {
            // The tab owns the paused preview. Replaying it while WebKit is between
            // windows measures a transient viewport and can invalidate a valid pin.
            browser.endReselection()
            browser.previewDrag(nil)
        }
        .sheet(isPresented: $compare) { PreviewComparison(browser: browser) }
        .alert("Reload this page?", isPresented: $browser.confirmRefresh) {
            Button("Cancel", role: .cancel) {}
            Button("Reload", role: .destructive) { browser.reloadDeferred() }
        } message: {
            Text("Unsaved input on this page will be lost. Chat drafts and attached notes will stay in place.")
        }
    }

    @ViewBuilder private var previewNotice: some View {
        if let notice = browser.refreshNotice, browser.issue == nil {
            HStack {
                Label(notice, systemImage: "arrow.clockwise")
                Spacer()
                if browser.buildNotice != nil {
                    Button("Check again") { browser.checkBuildAgain() }.buttonStyle(.bordered)
                } else if browser.needsRefresh, browser.canUpdatePreview {
                    Button("Reload") { browser.reload() }
                        .buttonStyle(.bordered)
                }
                Button { browser.refreshNotice = nil } label: { Image(systemName: "xmark") }
                    .iconControl("Dismiss preview notice")
            }
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.warning)
            .buttonStyle(.plain)
            .padding(8)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .padding(8)
        }
    }

    private var cancelRecovery: some View {
        Button("Cancel") { model.cancelReselection(in: browser) }.keyboardShortcut(.cancelAction)
    }

    private var addressBar: some View {
        HStack(spacing: 3) {
            Button { browser.webView.goBack() } label: { Image(systemName: "chevron.left").frame(width: 27, height: 30) }
                .disabled(!browser.canGoBack).iconControl("Back")
            Button { browser.webView.goForward() } label: { Image(systemName: "chevron.right").frame(width: 27, height: 30) }
                .disabled(!browser.canGoForward).iconControl("Forward")
            Button {
                if browser.loading { browser.stopLoading() }
                else { browser.reload() }
            } label: { Image(systemName: browser.loading ? "xmark" : "arrow.clockwise").frame(width: 27, height: 30) }
                .disabled(!browser.loading && (!browser.pageLoaded || browser.updatingPreview))
                .iconControl(browser.loading ? "Stop loading" : "Reload")
            HStack {
                // Reserve the same width as the actions menu to center the origin.
                Color.clear.frame(width: 16, height: 1)
                TextField("Website address", text: $browser.address)
                    .font(FlightDeck.TypeScale.secondary)
                    // Changing text alignment during focus transfer can replace the field editor.
                    .focused($addressFocused)
                    .foregroundStyle(addressFocused ? FlightDeck.text : Color.clear)
                    .overlay {
                        if !addressFocused && !browser.displayAddress.isEmpty {
                            HStack(spacing: 7) {
                                Image(systemName: browser.webView.hasOnlySecureContent &&
                                      browser.webView.url?.scheme == "https" && browser.address == browser.webView.url?.absoluteString
                                      ? "lock" : "globe")
                                    .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                                Text(verbatim: browser.displayAddress).lineLimit(1).truncationMode(.middle)
                            }
                            .font(FlightDeck.TypeScale.secondary).allowsHitTesting(false).accessibilityHidden(true)
                        }
                    }
                    .textFieldStyle(.plain)
                    .onSubmit { addressFocused = false; browser.navigate() }
                    .onKeyPress(.tab) {
                        guard !browser.address.isEmpty,
                              let match = browser.recentSites.origins.first(where: { $0.localizedCaseInsensitiveContains(browser.address) })
                        else { return .ignored }
                        browser.address = match
                        return .handled
                    }
                    .onExitCommand {
                        if let url = browser.webView.url { browser.address = url.absoluteString }
                        browser.issue = nil
                        addressFocused = false
                    }
                Menu {
                    if let url = browser.webView.url, BrowserModel.allowed(url) {
                        Button("Copy Address") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(url.absoluteString, forType: .string)
                        }
                        Button("Open in Default Browser") { NSWorkspace.shared.open(url) }
                        if model.hasProject, let root = model.root, let origin = RecentSites.origin(url) {
                            Button("Use " + origin + " as Project Preview") {
                                model.projects[root.path]?.previewOrigin = origin
                            }
                        }
                    }
                    Divider()
                    if let root = model.root, model.previewURL != nil {
                        Button("Forget Project Preview") { model.projects[root.path]?.previewOrigin = nil }
                    }
                    ForEach(browser.recentSites.origins, id: \.self) { origin in
                        Button(origin) { browser.address = origin; browser.navigate() }
                    }
                    Button("Clear Recent Sites") { browser.recentSites.clear() }
                } label: { Image(systemName: "ellipsis") }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().tint(FlightDeck.muted)
                .accessibilityLabel("Browser actions and recent sites")
            }
            .padding(.horizontal, 10).frame(height: 30)
            .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: 8))
            .overlay {
                RoundedRectangle(cornerRadius: 8)
                    .stroke(addressFocused ? FlightDeck.working : FlightDeck.rule)
                    .allowsHitTesting(false)
            }
            .padding(.horizontal, 6)
            if browser.picking {
                Button {
                    addressFocused = false
                    model.runCommand(.interact)
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: browser.interacting ? "cursorarrow" : "hand.point.up.left")
                        Text(browser.interacting ? "Resume" : "Interact")
                    }
                    .font(FlightDeck.TypeScale.secondary)
                    .frame(width: 88, height: 30)
                    .contentShape(Rectangle())
                }
                .buttonStyle(ControlStyle())
                .foregroundStyle(browser.interacting ? FlightDeck.accent : FlightDeck.text)
                .disabled(browser.noteEditor != nil || browser.reselection != nil)
                .help(browser.interacting ? "Resume annotating this page" : "Use the page without ending your preview")
                Button { browser.picking = false } label: { Image(systemName: "xmark") }
                    .iconControl("Exit annotation mode")
            } else {
                Button {
                    addressFocused = false
                    browser.picking = true
                } label: {
                    HStack(spacing: 5) {
                        PickTool.select.icon.scaleEffect(0.86)
                        Text("Annotate")
                    }
                    .font(FlightDeck.TypeScale.secondary)
                    .fixedSize()
                    .padding(.horizontal, 10).frame(height: 30)
                    .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                    .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact).strokeBorder(FlightDeck.rule))
                }
                .accessibilityLabel("Annotate")
                .help("Annotate page")
                .disabled(!browser.pageLoaded)
            }
        }
        .buttonStyle(.plain)
        .font(FlightDeck.TypeScale.icon)
        .paneToolbar()
        .background(FlightDeck.panel.opacity(0.44))
    }

    @ViewBuilder private var previewControls: some View {
        if browser.updatingPreview {
            ProgressView().controlSize(.small).accessibilityLabel("Updating preview")
            Text("Checking preview…").lineLimit(1)
            if !browser.loading {
                Button { browser.stopBuildCheck() } label: { Image(systemName: "stop.fill") }
                    .iconControl("Stop checking preview")
            }
        } else if let notice = browser.buildNotice, browser.refreshNotice == nil {
            Button("Check again") { browser.checkBuildAgain() }
                .buttonStyle(.plain)
                .foregroundStyle(FlightDeck.warning)
                .help(notice)
        } else if browser.needsRefresh && browser.pageLoaded {
            Button("Out of date") { browser.reload() }
                .foregroundStyle(FlightDeck.warning)
                .buttonStyle(.plain)
        } else if browser.pageLoaded, browser.buildNotice == nil {
            if browser.comparison != nil {
                Button { compare = true } label: {
                    Label("Compare", systemImage: "rectangle.split.2x1")
                        .fixedSize().frame(height: 28).contentShape(Rectangle())
                }
                .buttonStyle(ControlStyle())
                .foregroundStyle(FlightDeck.accent)
                .help("Compare the rendered page before and after the change")
            }
            Menu {
                Button("Capture viewport for comparison") { browser.captureComparison() }
                if browser.comparison != nil {
                    Button("Clear comparison") { browser.clearComparison() }
                }
            } label: { Image(systemName: "camera") }
            .menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("Viewport capture")
            .help("Keep a reference image in this tab")
        }
    }

    @ViewBuilder private var pageNotes: some View {
        let notes = model.annotations.enumerated().filter {
            $0.element.tabID == tabID && $0.element.surfaceID == browser.surfaceID && $0.element.selection != nil
        }
        if notes.isEmpty {
            Button { model.review.showingDraft.toggle() } label: {
                Label("\(model.annotations.count)", systemImage: "bubble.left")
            }.buttonStyle(.plain).help("Review annotations")
        } else {
            Menu {
                Section("On this page") {
                    ForEach(notes, id: \.element.id) { index, note in
                        Button {
                            DesktopTelemetry.interaction(.browserNote)
                            model.reveal(note)
                        } label: {
                            let text = note.note.isEmpty ? model.attachmentTitle(note) : note.note
                            Text(verbatim: "\(index + 1). " + String(text.prefix(72)).replacingOccurrences(of: "\n", with: " "))
                        }
                    }
                }
                Divider()
                Button("Review all attachments") { model.review.showingDraft = true }
            } label: {
                Label("\(notes.count)", systemImage: "bubble.left")
            }
            .fixedSize()
            .accessibilityLabel("Notes on this page")
            .help("Jump to a page note or review all attachments")
        }
    }

    private var footer: some View {
        HStack {
            Menu {
                Picker("Viewport", selection: $browser.width) {
                    ForEach(PreviewWidth.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
            } label: {
                Label(browser.width.rawValue, systemImage: browser.width.symbol)
            }
            .fixedSize()
            if !browser.annotating { previewControls }
            Spacer()
            if browser.annotating, let selection = browser.history.current {
                if let info = browser.layout, !selection.isRegion {
                    if let label = selection.localLabel {
                        Button { model.execute(.find(label)) } label: { Image(systemName: "doc.text.magnifyingglass") }
                            .iconControl("Find this text in project source")
                    }
                    Button { browser.inspecting.toggle() } label: { Image(systemName: "ruler") }
                        .buttonStyle(ControlStyle()).accessibilityLabel("Inspect").help("Inspect layout and navigate the DOM")
                        .popover(isPresented: $browser.inspecting) {
                            LayoutDetails(browser: browser, info: info, selection: selection)
                        }
                    if selection.editableText != nil {
                        Button { model.editPageText(browser, tabID: tabID, selection: selection) } label: {
                            Image(systemName: "character.cursor.ibeam")
                        }
                        .buttonStyle(.plain).accessibilityLabel("Edit text").help("Edit text")
                    }
                    if selection.hasChanges {
                        Button(browser.previewing ? "Original" : "Preview") {
                            browser.preview(browser.previewing ? nil : selection)
                        }
                        .buttonStyle(.plain)
                        .help(browser.previewing ? "Show the original element and keep the other previews" : "Show the proposed change on the page")
                    }
                }
                let saved = model.attachedNote(on: browser.surfaceID, for: selection)
                Button {
                    model.editNote(saved ?? browser.annotation(tabID: tabID, selection: selection))
                } label: {
                    Label(saved?.note.isEmpty == false ? "Edit note" : "Comment", systemImage: "bubble.left")
                        .foregroundStyle(FlightDeck.accent).lineLimit(1)
                }
                .buttonStyle(.plain)
            }
            Spacer()
            Menu {
                Button("Reset to Actual Size") { browser.zoom = 100 }
                    .keyboardShortcut("0")
                    .disabled(browser.zoom == 100)
                Hairline()
                Picker("Zoom", selection: $browser.zoom) {
                    ForEach(BrowserPosition.zoomLevels, id: \.self) { Text("\($0)%").tag($0) }
                }
            } label: {
                Text("\(browser.zoom)%")
            }
            .fixedSize()
            .help("Page zoom")
            .accessibilityLabel("Page zoom, \(browser.zoom) percent")
            pageNotes
                .disabled(browser.noteEditor != nil || browser.reselection != nil || model.annotations.isEmpty)
        }
        .menuStyle(.borderlessButton).tint(FlightDeck.muted)
        .menuIndicator(.visible)
        .fixedSize(horizontal: false, vertical: true)
        .font(FlightDeck.TypeScale.secondary)
        .foregroundStyle(FlightDeck.muted)
        .padding(.horizontal, FlightDeck.Spacing.panel)
        .frame(height: FlightDeck.Spacing.footer)
    }

}
