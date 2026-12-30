import SwiftUI

struct KnowledgeChip: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var reviewing = false

    var body: some View {
        let state = model.knowledge
        let names = state.index?.groups.map(\.name).joined(separator: ", ") ?? ""
        let matches = model.draftMatches
        let count = matches.filter { !state.excluded.contains($0.id) }.count
        let status = state.loading ? "Loading collections…" : state.failure ?? names
        return HStack(spacing: 5) {
            Button { reviewing.toggle() } label: {
                HStack(spacing: 5) {
                    Image(systemName: "books.vertical")
                    Text(verbatim: status).lineLimit(1).truncationMode(.tail)
                    if model.matchingDraft {
                        Text("· Matching…").fixedSize()
                    } else if state.index != nil && !model.draft.isEmpty {
                        Text(count == 1 ? "· 1 excerpt" : "· \(count) excerpts").fixedSize()
                    }
                    if state.index?.incomplete == true { Image(systemName: "exclamationmark.triangle") }
                    Image(systemName: "chevron.down")
                }
            }.help("Review knowledge excerpts").popover(isPresented: $reviewing) {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Collection context").font(FlightDeck.TypeScale.heading)
                    Text(verbatim: status).foregroundStyle(FlightDeck.muted)
                    if let index = state.index {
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
                    if model.matchingDraft {
                        Text("Checking saved text on this Mac…")
                    } else if matches.isEmpty {
                        Text("No excerpts selected. Rexy searches saved text as you type and includes only matches that fit.")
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
                    HStack {
                        Button("Manage collections…") {
                            reviewing = false
                            model.runCommand(.collections)
                        }
                        Spacer()
                        Button("Turn off", action: turnOff)
                    }
                }.buttonStyle(.automatic).foregroundStyle(FlightDeck.text)
                    .padding(16).frame(width: 380).background(FlightDeck.field)
            }
            Button(action: turnOff) { Image(systemName: "xmark").frame(width: 22, height: 22) }
                .help("Turn off collections in this chat").accessibilityLabel("Turn off collections in this chat")
        }
        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.inlineCode)
        .buttonStyle(ControlStyle()).disabled(model.busy)
    }

    private func turnOff() {
        reviewing = false
        if let chat = model.activeChat { model.setCollections([], in: chat) }
    }
}

struct KnowledgeSources: View {
    let sources: [KnowledgeIndex.Source]

    var body: some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(sources.indices, id: \.self) { i in
                    let source = sources[i]
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: source.name + " · " + source.collection)
                            .foregroundStyle(FlightDeck.inlineCode)
                        Text(verbatim: source.text).textSelection(.enabled)
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
        } label: {
            Label(sources.count == 1 ? "1 Library source" : "\(sources.count) Library sources",
                  systemImage: "books.vertical").foregroundStyle(FlightDeck.inlineCode)
        }.font(FlightDeck.TypeScale.secondary)
    }
}
