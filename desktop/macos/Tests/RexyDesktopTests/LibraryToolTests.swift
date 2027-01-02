import XCTest
@testable import RexyDesktop

final class LibraryToolTests: XCTestCase {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    var store: LibraryStore { LibraryStore(sessions: root, connection: "isolated-library") }
    var group = KnowledgeCollection(name: "Field guide")

    override func tearDownWithError() throws {
        if FileManager.default.fileExists(atPath: root.path) { try FileManager.default.removeItem(at: root) }
    }

    private func add(_ name: String, _ body: String, parent: UUID? = nil, tags: [String] = []) throws -> RexyDesktop.LibraryItem {
        var item = RexyDesktop.LibraryItem.note(name, text: body)
        item.page = PageProperties(parent: parent, tags: tags, status: "Published")
        let result = try store.save(item, image: nil)
        group.set(result, included: true)
        try store.writeCollections([group])
        return result
    }

    private func grant(write: Bool = false, excluded: Set<String> = []) -> LibraryGrant {
        LibraryGrant(store: store, message: "one", write: write, groups: [group],
                     selection: nil, excluded: excluded, semantic: false)
    }

    private func call(_ grant: inout LibraryGrant, _ op: String, _ args: PageResult = [:], write: Bool = false) throws -> PageResult {
        var input = args
        input["operation"] = op
        input["version"] = 1
        if op != "discover" { input["base"] = group.id.uuidString }
        let raw = String(decoding: try JSONSerialization.data(withJSONObject: input), as: UTF8.self)
        let result = grant.execute(raw, writing: write, enabled: [group.id], selected: nil)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(result.utf8)) as? PageResult)
    }

    private func error(_ value: PageResult) -> String? { (value["error"] as? PageResult)?["code"] as? String }

    @MainActor func testDiscussionSourcesFollowMembershipWithoutWideningBranch() throws {
        let parent = try add("East station", "root")
        let child = try add("Reef", "Pine", parent: parent.page?.id)
        let sibling = try add("Reef", "Birch")
        let chat = SidebarChat(url: root, id: "discussion", connection: "offline")
        let original = SidebarChat(url: root, id: "original", connection: "offline")
        let branch = LibraryDiscussion(original: original, chat: chat, group: group.id,
                                       sources: [parent.digest, child.digest], page: parent.name)
        let whole = LibraryDiscussion(original: original, chat: chat, group: group.id, sources: nil, page: nil)
        let later = try add("Later", "New child", parent: parent.page?.id)
        let items = [parent, child, sibling, later]
        let current = LibraryScope(group, items: items)
        XCTAssertEqual(branch.items(in: current).map(\.id), [parent.id, child.id])
        XCTAssertEqual(whole.items(in: current).count, 4)
        group.set(child, included: false)
        XCTAssertEqual(branch.items(in: LibraryScope(group, items: items)).map(\.id), [parent.id])
        var other = group
        other.id = UUID()
        XCTAssertTrue(branch.items(in: LibraryScope(other, items: items)).isEmpty)
    }

    @MainActor func testCatalogScopeAndBackHistory() throws {
        let east = try add("East station", "root")
        let child = try add("Reef", "Pine", parent: east.page?.id, tags: ["field", "routes"])
        let other = try add("Juniper", "Birch")
        var second = KnowledgeCollection(name: "South")
        second.set(child, included: true)
        let catalog = LibraryCatalog(saved: [child, east, other], groups: [group, second])
        let location = LibraryLocation()
        location.selectBase(group.id)
        location.filters.query = #"tag:field tag:routes status:published under:"East station""#
        let filtered = catalog.results(location)
        XCTAssertFalse(filtered.invalid)
        XCTAssertEqual(filtered.rows.map(\.id), [child.id])
        location.selection = [child.digest, other.digest]
        XCTAssertEqual(location.selection.intersection(filtered.visible), [child.digest])
        location.position.anchor = child.id
        let previous = location.filters
        location.visit(.bases)
        location.filters.query = "Field"
        location.visit(.bases, base: group.id)
        location.filters.query = previous.query
        XCTAssertEqual(catalog.results(location).rows.map(\.id), [child.id])
        location.follow(child)
        location.follow(east)
        location.back()
        XCTAssertEqual(location.document, child.id)
        location.back()
        XCTAssertNil(location.document)
        location.visit(.bases, base: group.id, adding: true)
        XCTAssertTrue(catalog.results(location).rows.isEmpty)
        location.back()
        XCTAssertFalse(location.adding)
        XCTAssertEqual(location.filters.query, previous.query)
        location.back()
        XCTAssertEqual(location.filters.query, "Field")
        location.back()
        XCTAssertEqual(location.filters, previous)
        XCTAssertEqual(location.position.anchor, child.id)
        location.filters.query = "missing"
        XCTAssertTrue(catalog.results(location).visible.isEmpty)
        location.selectBase(second.id)
        XCTAssertTrue(location.selection.isEmpty)
        location.filters.query = previous.query
        XCTAssertTrue(catalog.results(location).invalid)
        XCTAssertNil(catalog.scope(second.id)?.tree.pages[try XCTUnwrap(east.page?.id)])
        location.filters.query = ""
        XCTAssertEqual(catalog.results(location).rows.map(\.id), [child.id])
        location.selectBase(nil)
        XCTAssertEqual(catalog.results(location).rows.count, 3)
        let expanded = LibraryCatalog(saved: catalog.saved, linked: [child, RexyDesktop.LibraryItem.note("Linked")])
        XCTAssertEqual(expanded.results(location).rows.count, 4)
    }

    @MainActor func testSharedFiltersAndVisibility() throws {
        let root = try add("East station", "root")
        let parent = try XCTUnwrap(root.page?.id)
        let hidden = try add("Restricted", "private", parent: parent, tags: ["classified"])
        let secret = try XCTUnwrap(hidden.page)
        let text = "Café\n\n## Sample\npineapple\n\n## Other\n[Restricted](\(secret.filename))"
        let leaf = try add("Reef", text, parent: parent, tags: ["routes", "FIELD"])
        _ = try add("Decoy", "field routes", parent: parent)
        _ = try add("West", "pineapple", tags: ["routes", "field"])
        let page = try XCTUnwrap(leaf.page)
        var access = grant(excluded: [hidden.digest])
        let library = LibraryLocation()
        library.open(.bases, base: group.id)
        library.filters.query = leaf.locator
        XCTAssertEqual(LibraryCatalog(saved: try store.entries().items, groups: [group]).results(library).rows.map(\.id), [leaf.id])
        library.filters.query = "under:\"East station\" tag:field tag:routes status:published"
        let rows = LibraryCatalog(saved: try store.entries().items, groups: [group]).results(library).rows
        XCTAssertEqual(rows.map(\.id), [leaf.id])
        let filter: PageResult = ["under": parent.uuidString, "status": "published",
                                 "tags": ["all": ["field", "ROUTES"], "any": ["routes"], "none": ["inactive"]]]
        let response = try call(&access, "query", ["filter": filter, "properties": ["tags"]])
        let items = try XCTUnwrap(response["items"] as? [PageResult])
        XCTAssertEqual(items.compactMap { $0["id"] as? String }, [page.id.uuidString])
        XCTAssertNil(items.first?["text"])
        XCTAssertNil(items.first?["parent"])
        XCTAssertEqual(error(try call(&access, "list", ["filter": ["typo": 1]])), "invalid_query")
        XCTAssertEqual(error(try call(&access, "read", ["page": secret.id.uuidString, "revision": secret.revision])), "unavailable")
        XCTAssertEqual(error(try call(&access, "edit", ["page": page.id.uuidString, "body": "bad"], write: true)), "unavailable")
        for (op, args): (String, PageResult) in [("tags", [:]), ("links", ["page": page.id.uuidString, "direction": "out"]),
            ("outline", ["page": parent.uuidString]), ("read", ["page": page.id.uuidString, "revision": page.revision]),
            ("find", ["text": "pineapple"]), ("retrieve", ["text": "pineapple"])] {
            let result = try call(&access, op, args)
            XCTAssertNil(error(result), op)
            let json = String(describing: result)
            XCTAssertFalse(json.contains("Restricted") || json.contains(secret.filename) || json.contains("classified"), op)
        }
        let section = try call(&access, "read", ["page": page.id.uuidString, "revision": page.revision, "section": "Sample"])
        XCTAssertEqual(section["text"] as? String, "## Sample\npineapple\n\n")
        XCTAssertEqual(section["offset"] as? Int, "Café\n\n".utf8.count)
    }

    func testNamesPinsAndRevisionCheckedMove() throws {
        let root = try add("Platform", "root")
        _ = try add("Platform", "other")
        let page = try add("Detail", "déjà vu")
        let tree = PageTree(try store.entries().items)
        XCTAssertThrowsError(try PageQuery.parse("under:Platform", tree: tree, tags: [], status: nil, under: nil))
        var access = grant(write: true)
        let late = try add("New member", "hidden")
        let lateID = try XCTUnwrap(late.page?.id.uuidString)
        let current = try XCTUnwrap(page.page)
        var args: PageResult = ["page": current.id.uuidString, "expected_revision": current.revision, "parent": lateID]
        XCTAssertEqual(error(try call(&access, "move", args, write: true)), "unavailable")
        let id = try XCTUnwrap(root.page?.id)
        args["parent"] = id.uuidString
        let moved = try call(&access, "move", args, write: true)
        XCTAssertEqual(store.entry(page.digest)?.page?.parent, id)
        args["expected_revision"] = try XCTUnwrap(moved["revision"])
        args["parent"] = NSNull()
        let detached = try call(&access, "move", args, write: true)
        XCTAssertNil(store.entry(page.digest)?.page?.parent)
        let read: PageResult = ["page": current.id.uuidString, "revision": try XCTUnwrap(detached["revision"]),
                                "offset": 2, "length": 1]
        XCTAssertEqual(error(try call(&access, "read", read)), "invalid_query")
        let denied = access.execute(#"{"operation":"discover","version":1}"#, writing: false, enabled: [], selected: nil)
        XCTAssertEqual(denied, #"{"items":[]}"#)
    }

    func testCursorAndMutation() throws {
        let a = try add("A", "first")
        let one = try XCTUnwrap(a.page)
        let b = try add("B", "second", parent: one.id)
        var access = grant(write: true)
        let cursor = try XCTUnwrap(call(&access, "list", ["limit": 1, "sort": "title"])["next_cursor"] as? String)
        let next: PageResult = ["limit": 1, "sort": "title", "cursor": cursor]
        XCTAssertEqual((try call(&access, "list", next)["items"] as? [PageResult])?.first?["title"] as? String, "B")
        let id = one.id.uuidString
        let cycle: PageResult = ["page": id, "expected_revision": one.revision, "parent": try XCTUnwrap(b.page?.id.uuidString)]
        XCTAssertEqual(error(try call(&access, "move", cycle, write: true)), "invalid_structure")
        let edit: PageResult = ["page": id, "expected_revision": one.revision, "body": "changed"]
        let edited = try call(&access, "edit", edit, write: true)
        XCTAssertNotNil(edited["revision"])
        XCTAssertEqual(error(try call(&access, "list", next)), "stale_cursor")
        XCTAssertEqual(error(try call(&access, "edit", edit, write: true)), "conflict")
        XCTAssertEqual(store.entry(a.digest)?.text, "changed")
        let saved = try call(&access, "save", ["title": "C", "body": "third", "parent": id], write: true)
        XCTAssertNotNil(saved["id"])
        var other = KnowledgeCollection(name: "Other")
        other.set(a, included: true)
        try store.writeCollections([group, other])
        let patch: PageResult = ["page": id, "expected_revision": try XCTUnwrap(edited["revision"]), "tags": ["shared"]]
        XCTAssertEqual(error(try call(&access, "metadata", patch, write: true)), "unavailable")
        group.set(a, included: false)
        try store.writeCollections([group])
        XCTAssertEqual(error(try call(&access, "read", ["page": id, "revision": one.revision])), "unavailable")
    }
}
