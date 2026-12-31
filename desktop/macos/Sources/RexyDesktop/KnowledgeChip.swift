import SwiftUI

struct KnowledgeChip: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var reviewing = false

    var body: some View {
        let state = model.knowledge
        let groups = state.index?.groups.map(\.name) ?? []
        let names = (groups + state.notes.map(\.path)).joined(separator: ", ")
        let current = model.generating ? model.activeChat.flatMap { model.libraryGrants[$0] } : nil
        let matches = model.draftMatches
        let count = matches.filter { !state.excluded.contains($0.id) }.count
        let source = model.libraryDiscussion != nil ? "Excerpts only" : names
        let status = state.loading ? "Loading sources…" : state.failure ?? (state.unavailable.isEmpty ? source : "Check project notes")
        return HStack(spacing: 5) {
            Button { reviewing.toggle() } label: {
                HStack(spacing: 5) {
                    Image(systemName: "books.vertical")
                    if model.libraryDiscussion == nil || (state.access == .excerpts && current == nil) {
                        Text(verbatim: status).lineLimit(1).truncationMode(.tail)
                    }
                    if let current {
                        if model.libraryDiscussion == nil && !status.isEmpty { Text("·") }
                        Text(current.write ? "Can edit" : "Can read").fixedSize()
                    } else if state.access != .excerpts {
                        Text(state.access.rawValue).fixedSize()
                    } else if model.matchingDraft {
                        Text("· Matching…").fixedSize()
                    } else if state.index != nil && !model.draft.isEmpty {
                        if count == 0 && model.libraryDiscussion != nil {
                            Text("· None selected").foregroundStyle(FlightDeck.warning)
                        } else {
                            Text(count == 1 ? "· 1 excerpt" : "· \(count) excerpts").fixedSize()
                        }
                    }
                    if state.index?.incomplete == true || !state.unavailable.isEmpty { Image(systemName: "exclamationmark.triangle") }
                    Image(systemName: "chevron.down")
                }
            }.help("Review sources and Library access").popover(isPresented: $reviewing) {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Chat sources").font(FlightDeck.TypeScale.heading)
                    if !groups.isEmpty {
                        Text(verbatim: groups.joined(separator: ", ")).lineLimit(2).foregroundStyle(FlightDeck.muted)
                    }
                    if let current {
                        Text(current.write ? "Rexy can edit pages for this request." : "Rexy can read pages for this request.")
                        Button("Revoke page access") {
                            if let chat = model.activeChat { model.libraryGrants[chat] = nil }
                        }
                    } else if !groups.isEmpty && !model.generating && !model.paused && !model.offline {
                        Picker("Next message", selection: $model.knowledge.access) {
                            ForEach(LibraryAccess.allCases, id: \.self) { mode in Text(mode.rawValue).tag(mode) }
                        }.pickerStyle(.menu)
                        if state.access != .excerpts {
                            Text(state.access == .edit
                                 ? "Rexy can read and change these pages directly for this message."
                                 : "Rexy can search and read these pages for this message.")
                                .fixedSize(horizontal: false, vertical: true)
                            if !state.excluded.isEmpty {
                                Text("\(state.excluded.count) excluded").foregroundStyle(FlightDeck.muted)
                            }
                        }
                    }
                    if !state.notes.isEmpty {
                        noteSettings(state)
                    }
                    if let index = state.index {
                        if let selection = index.selection {
                            Text("Only selected sources (\(selection.count))").foregroundStyle(FlightDeck.muted)
                        }
                        if index.semantic != nil {
                            Text("Keywords + meaning · On this Mac")
                            if index.partialEmbeddings {
                                Text("Some text exceeds the limit for related words. Keyword search still applies.")
                                    .foregroundStyle(FlightDeck.warning)
                            }
                        } else {
                            Text(state.meanings ? "Keywords only · No local embeddings for this text" : "Keywords only")
                        }
                    }
                    if state.index?.incomplete == true {
                        Text("Some items are unavailable or exceed the local search limit.").foregroundStyle(FlightDeck.warning)
                    }
                    if current != nil || (state.access != .excerpts && state.notes.isEmpty) {
                        if state.index?.selection != nil && (current?.write == true || state.access == .edit) {
                            Text("Creating a page requires the full base.").foregroundStyle(FlightDeck.muted)
                        }
                    } else if model.matchingDraft {
                        Text("Checking sources on this Mac…")
                    } else if matches.isEmpty {
                        Text("No excerpts selected. Rexy searches enabled text as you type and includes only matches that fit.")
                            .fixedSize(horizontal: false, vertical: true)
                    } else {
                        Text("Include with this message").font(FlightDeck.TypeScale.label)
                        ScrollView {
                            VStack(alignment: .leading, spacing: 12) {
                                ForEach(matches) { hit in
                                    VStack(alignment: .leading, spacing: 6) {
                                        Toggle(isOn: Binding(get: { !model.knowledge.excluded.contains(hit.id) }, set: { on in
                                            var keys = model.knowledge.excluded
                                            if on { keys.remove(hit.id) } else { keys.insert(hit.id) }
                                            model.excludeSources(keys)
                                        })) { Text(verbatim: hit.collection + " · " + hit.item.name) }
                                        Text(verbatim: hit.item.conversation).foregroundStyle(FlightDeck.muted)
                                        if let related = hit.related {
                                            Text(verbatim: "Related words · \(related.query) → \(related.source)")
                                                .foregroundStyle(FlightDeck.inlineCode)
                                        }
                                        Text(verbatim: hit.excerpt).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                    }
                                    Hairline()
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }.frame(maxHeight: 290)
                    }
                    if model.libraryDiscussion == nil {
                        settings
                    }
                }.buttonStyle(.automatic).foregroundStyle(FlightDeck.text)
                    .padding(16).frame(width: 380).background(FlightDeck.field)
            }
            if model.openingExcerpt != nil {
                Button("Include first excerpt") {
                    model.includeOpeningExcerpt()
                    reviewing = true
                }.help("Preview the opening passage for this draft")
            }
            if model.libraryDiscussion == nil {
                Button(action: turnOff) { Image(systemName: "xmark").frame(width: 22, height: 22) }
                    .help("Turn off retrieval in this chat").accessibilityLabel("Turn off retrieval in this chat")
            }
        }
        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.inlineCode)
        .buttonStyle(ControlStyle()).disabled(model.busy)
    }

    private var settings: some View {
        HStack {
            Button("Knowledge bases…") {
                reviewing = false
                model.runCommand(.collections)
            }
            if model.hasProject {
                Button("Project notes…") {
                    reviewing = false
                    model.runCommand(.projectNotes)
                }
            }
            Spacer()
            Button("Turn off", action: turnOff)
        }
    }

    private func noteSettings(_ state: ChatKnowledge) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Menu("Enabled notes · \(state.notes.count)") {
                ForEach(state.notes) { note in
                    Button("Review \(note.label)") { review(note) }
                    Button("Stop matching \(note.label)") {
                        if let chat = state.chat { model.setNote(note, enabled: false, in: chat) }
                    }
                }
            }
            if !state.unavailable.isEmpty {
                let paths = state.notes.filter { state.unavailable.contains($0.id) }.map(\.path)
                Text(verbatim: "Skipped changed, unavailable or oversized notes · " + paths.joined(separator: ", "))
                    .lineLimit(2).foregroundStyle(FlightDeck.warning)
                if let first = state.notes.first(where: { state.unavailable.contains($0.id) }) {
                    Button("Review \(first.path)") { review(first) }.lineLimit(1)
                }
            }
        }
    }

    private func review(_ note: ConnectedNote) {
        reviewing = false
        model.requestedNote = note
        model.runCommand(.projectNotes)
    }

    private func turnOff() {
        reviewing = false
        if let chat = model.activeChat { model.disableKnowledge(in: chat) }
    }
}

struct KnowledgeSources: View {
    let sources: [KnowledgeIndex.Source]
    let citations: [NoteCitation]
    var pages = [LibraryCitation]()

    var body: some View {
        let linked = citations.filter { citation in
            sources.indices.contains(citation.row) &&
                sources[citation.row].collection == citation.note.name && sources[citation.row].name == citation.note.path
        }
        let saved = sources.indices.filter { row in !linked.contains { $0.row == row } }
        ForEach(linked, id: \.note.id) { citation in
            CitationButton(citation: citation, excerpt: sources[citation.row].text)
        }
        if !saved.isEmpty { librarySources(saved) }
    }

    private func librarySources(_ rows: [Int]) -> some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(rows, id: \.self) { i in
                    let source = sources[i]
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: source.name + " · " + source.collection)
                            .foregroundStyle(FlightDeck.inlineCode)
                        Text(verbatim: source.text).textSelection(.enabled)
                        if let page = pages.first(where: { $0.row == i && $0.matches(source) }) {
                            OpenSentPage(citation: page, excerpt: source.text)
                        }
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
        } label: {
            Label(rows.count == 1 ? "1 Library excerpt sent" : "\(rows.count) Library excerpts sent",
                  systemImage: "books.vertical").foregroundStyle(FlightDeck.inlineCode)
        }.font(FlightDeck.TypeScale.secondary)
    }
}

private struct CitationButton: View {
    @EnvironmentObject private var model: DesktopModel
    let citation: NoteCitation
    let excerpt: String
    @State private var showing = false
    @State private var location: String?
    @State private var warning: String?

    var body: some View {
        Button { showing = true } label: {
            Label(citation.note.label, systemImage: "doc.text")
                .lineLimit(1).truncationMode(.middle).foregroundStyle(FlightDeck.inlineCode)
        }
        .buttonStyle(ControlStyle(size: .compact))
        .help("View cited passage and check the current revision")
        .popover(isPresented: $showing) {
            VStack(alignment: .leading, spacing: 10) {
                Text(verbatim: citation.note.label).font(FlightDeck.TypeScale.heading)
                if let warning {
                    Text(warning).foregroundStyle(FlightDeck.warning)
                } else if let location {
                    if !location.isEmpty { Text(verbatim: location).foregroundStyle(FlightDeck.inlineCode) }
                    Text("Matches the current note").foregroundStyle(FlightDeck.muted)
                } else {
                    Text("Checking the current note…")
                }
                Hairline()
                Text("Sent passage").font(FlightDeck.TypeScale.label)
                Text(verbatim: excerpt).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            .foregroundStyle(FlightDeck.text)
            .padding(16).frame(width: 380).background(FlightDeck.field)
            .task {
                location = nil
                warning = nil
                guard let workspace = model.workspace, let chat = model.activeChat else {
                    warning = "Reconnect to check the current note."
                    return
                }
                do {
                    let result = try await citation.location(workspace.projectNotes(in: chat.id), excerpt: excerpt)
                    if !Task.isCancelled { location = result }
                } catch {
                    if !Task.isCancelled { warning = error.localizedDescription }
                }
            }
        }
    }
}
