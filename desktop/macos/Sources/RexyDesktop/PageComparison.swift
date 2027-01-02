import SwiftUI

struct PageComparison: View {
    @State var merge: PageMerge
    let tree: PageTree?
    let shared: Bool
    let cancel: () -> Void
    let apply: (PageMerge) throws -> Void
    @State private var choices = [PageMerge.Field: Bool]()
    @State private var error: String?
    @State private var showDraft = false
    @State private var showProperties = false

    private var ready: Bool {
        merge.conflicts.allSatisfy { choices[$0] != nil }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Compare changes", systemImage: "rectangle.split.2x1").font(FlightDeck.TypeScale.title)
                Spacer()
                Button("Back to editing", action: cancel)
                Button("Save result") {
                    do { try apply(merge) }
                    catch { self.error = error.localizedDescription }
                }.buttonStyle(.borderedProminent).disabled(!ready)
            }
            if let error {
                Text(error).foregroundStyle(FlightDeck.warning)
            }
            if merge.conflicts.isEmpty && error == nil {
                Text("Independent changes combined. Check the result before saving.").foregroundStyle(FlightDeck.muted)
            } else if !merge.conflicts.isEmpty {
                Text("Choose a version for each conflict. You can edit the result below.")
                    .foregroundStyle(FlightDeck.warning)
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(merge.conflicts) { field in
                            HStack {
                                Text(field.rawValue).frame(width: 84, alignment: .leading)
                                option(field, latest: true)
                                option(field, latest: false)
                            }
                        }
                    }
                }.frame(height: min(154, CGFloat(merge.conflicts.count) * 38))
            }
            if shared { Text("Saving updates this page in every base that shares it.").foregroundStyle(FlightDeck.muted) }
            DisclosureGroup("Result properties", isExpanded: $showProperties) {
                PagePropertiesEditor(tree: tree, shared: false, page: $merge.result.page, tags: $merge.result.tags)
            }
            HStack(alignment: .top, spacing: 14) {
                VStack(alignment: .leading) {
                    Picker("Compare with", selection: $showDraft) {
                        Text("Latest file").tag(false)
                        Text("My edits").tag(true)
                    }.labelsHidden().pickerStyle(.segmented)
                    let source = showDraft ? merge.local : merge.disk
                    Text(verbatim: source.title).lineLimit(1).font(FlightDeck.TypeScale.heading)
                    ScrollView {
                        Text(verbatim: source.text).textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }.padding(10).background(FlightDeck.background)
                }.frame(maxWidth: .infinity)
                VStack(alignment: .leading) {
                    Text("Result").font(FlightDeck.TypeScale.heading)
                    TextField("Result title", text: $merge.result.title)
                    TextEditor(text: $merge.result.text).accessibilityLabel("Merged text")
                        .scrollContentBackground(.hidden).padding(6).background(FlightDeck.background)
                        .disabled(merge.conflicts.contains(.body) && choices[.body] == nil)
                }.frame(maxWidth: .infinity)
            }
        }.padding(20).background(FlightDeck.field)
    }

    private func option(_ field: PageMerge.Field, latest: Bool) -> some View {
        let source = latest ? merge.disk : merge.local
        let title = latest ? "Latest" : "My edits"
        let value: String
        switch field {
        case .body: value = ""
        case .title: value = source.title
        case .status: value = source.page.status
        case .description: value = source.page.description
        case .tags: value = source.tags
        case .parent: value = source.page.parent.map { tree?.pages[$0]?.name ?? $0.uuidString } ?? "No parent"
        }
        let label = field == .body ? title : title + " · " + (value.isEmpty ? "Empty" : value)
        return Button {
            merge.choose(field, from: source)
            choices[field] = latest
        } label: {
            Label(label, systemImage: choices[field] == latest ? "checkmark.circle.fill" : "circle")
                .lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
        }.buttonStyle(ControlStyle()).help(Text(verbatim: label))
            .accessibilityAddTraits(choices[field] == latest ? .isSelected : [])
    }
}
