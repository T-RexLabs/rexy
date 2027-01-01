import XCTest
@testable import RexyDesktop

final class PageOutlineTests: XCTestCase {
    private func page(_ name: String, parent: UUID? = nil) -> RexyDesktop.LibraryItem {
        var item = RexyDesktop.LibraryItem.note(name, text: "Body")
        item.page = PageProperties(parent: parent)
        item.saved = Date()
        return item
    }

    func testPageSectionsMatchReadingOffsetsAndIgnoreFencedExamples() {
        let body = "Café 森\r\n# Guide ###\r\n~~~\r\n# Example\r\n~~~\r\n## Walk\n- [x] Done\n###### Walk\n####### Invalid"
        let sections = PageSection.outline(body)
        XCTAssertEqual(sections.map(\.title), ["Guide", "Walk", "Walk"])
        XCTAssertEqual(sections.map(\.level), [1, 2, 6])
        XCTAssertEqual(sections.map(\.number), [1, 2, 3])
        XCTAssertEqual(sections.map(\.id), ["# Guide", "## Walk\n", "###### Walk"].map { (body as NSString).range(of: $0).location })
        XCTAssertTrue(PageSection.outline("```\n## Ignore").isEmpty)
    }

    @MainActor
    func testHistoryRemembersEachVisitAndDropsStaleForwardPages() {
        let location = LibraryLocation()
        let root = page("A"), next = page("B"), other = page("C")
        let base = UUID()
        location.open(.bases, base: base)
        location.follow(root)
        location.documentBase = base
        location.place.jump(to: 48)
        location.follow(next)
        XCTAssertTrue(location.hasPreviousPage)
        location.place.jump(to: 60)
        location.follow(root)
        XCTAssertEqual(location.place.offset, 0)
        location.back()
        XCTAssertEqual(location.document, next.id)
        XCTAssertEqual(location.place.offset, 60)
        location.back()
        XCTAssertEqual(location.place.offset, 48)
        location.forward()
        XCTAssertEqual(location.document, next.id)
        XCTAssertEqual(location.place.offset, 60)
        location.follow(other)
        XCTAssertFalse(location.canGoForward)
        location.back()
        location.leaveRemovedPages([other.id], from: base)
        XCTAssertFalse(location.canGoForward)
        location.leaveRemovedPages([next.id], from: base)
        XCTAssertEqual(location.document, root.id)
        XCTAssertFalse(location.canGoForward)
        location.back()
        XCTAssertNil(location.document)
    }

    func testOutlineOrderAndRevealAreIndependentOfResultsAndChatSelection() throws {
        let atlas = page("Atlas")
        let west = page("West", parent: atlas.page?.id)
        let east = page("East", parent: atlas.page?.id)
        let reef = page("Reef", parent: east.page?.id)
        let beacon = page("Beacon", parent: reef.page?.id)
        let pages = [beacon, east, west, atlas, reef]
        var base = KnowledgeCollection(name: "Field guide")
        for item in pages { base.set(item, included: true) }

        let scope = LibraryScope(base, items: pages)
        let outline = scope.outline
        XCTAssertEqual(outline.visible(expanding: []).map(\.label), ["Atlas"])
        let path = outline.ancestors(of: try XCTUnwrap(beacon.page?.id))
        XCTAssertEqual(path, [atlas, east, reef].compactMap { $0.page?.id })
        let rows = outline.visible(expanding: Set(path))
        XCTAssertEqual(rows.map(\.label), ["Atlas", "East", "Reef", "Beacon", "West"])
        XCTAssertEqual(rows.map(\.depth), [0, 1, 2, 3, 1])
        XCTAssertEqual(outline.visible(expanding: [try XCTUnwrap(atlas.page?.id)]).map(\.label), ["Atlas", "East", "West"])
        XCTAssertEqual(scope.tree.sources(try XCTUnwrap(east.page?.id), descendants: true),
                       [east.digest, reef.digest, beacon.digest])
    }

    func testBrokenBranchesRemainReachableWithoutDisclosingAnotherBase() throws {
        let outside = page("Private")
        let child = page("Shared", parent: outside.page?.id)
        var a = page("Cycle A")
        let b = page("Cycle B", parent: a.page?.id)
        a.page?.parent = b.page?.id
        let leaf = page("Child", parent: b.page?.id)
        let other = page("Child", parent: b.page?.id)
        let members = [a, b, child, leaf, other]
        var base = KnowledgeCollection(name: "Shared")
        for item in members { base.set(item, included: true) }
        let scope = LibraryScope(base, items: members + [outside])
        let rows = scope.outline.visible(expanding: scope.outline.branches)
        XCTAssertEqual(rows.count, members.count)
        XCTAssertEqual(Set(rows.map(\.id)), Set(members.compactMap { $0.page?.id }))
        XCTAssertEqual(rows.filter { $0.issue == "Parent cycle" }.count, 2)
        XCTAssertEqual(rows.first { $0.id == child.page?.id }?.issue, "Parent unavailable")
        XCTAssertEqual(Set(rows.map(\.label)).count, members.count)
        XCTAssertEqual(scope.tree.pages[try XCTUnwrap(a.page?.id)]?.page?.parent, b.page?.id)
        XCTAssertTrue(scope.outline.ancestors(of: try XCTUnwrap(child.page?.id)).isEmpty)
    }

    func testDeepBranchAndParentChange() throws {
        var pages = [page("Root")]
        for number in 1...1000 {
            pages.append(page("Page \(number)", parent: pages.last?.page?.id))
        }
        let outline = PageOutline(PageTree(pages))
        let leaf = try XCTUnwrap(pages.last?.page?.id)
        XCTAssertEqual(outline.ancestors(of: leaf).count, 1000)
        XCTAssertEqual(outline.visible(expanding: outline.branches).last?.depth, 1000)
        pages[999].page?.parent = nil
        let moved = PageOutline(PageTree(pages))
        XCTAssertEqual(moved.ancestors(of: leaf), [try XCTUnwrap(pages[999].page?.id)])
    }

    @MainActor
    func testBackSkipsRemovedPagesAndKeepsVisitsInOtherBases() {
        let root = page("Atlas")
        let child = page("Temporary")
        let sibling = page("Beacon")
        let first = UUID(), second = UUID()
        let location = LibraryLocation()
        for source in [first, second] {
            location.follow(root)
            location.documentBase = first
            location.follow(child)
            location.follow(sibling)
            location.follow(child)
            location.documentBase = source
            location.leaveRemovedPages([child.id], from: source == first ? nil : source)
            XCTAssertEqual(location.document, sibling.id)
            location.back()
            if source == second {
                XCTAssertEqual(location.document, child.id)
                XCTAssertEqual(location.documentBase, first)
                location.back()
            }
            XCTAssertEqual(location.document, root.id)
            location.back()
            XCTAssertNil(location.document)
        }
    }

    @MainActor
    func testReturnToResultsClearsOnlyPageHistory() throws {
        let atlas = page("Atlas")
        let leaf = page("Beacon", parent: atlas.page?.id)
        var base = KnowledgeCollection(name: "Guide")
        base.set(atlas, included: true)
        base.set(leaf, included: true)
        let other = KnowledgeCollection(name: "Other")
        let catalog = LibraryCatalog(saved: [leaf, atlas], groups: [base, other])
        let location = LibraryLocation()
        location.visit(.bases)
        location.visit(.bases, base: base.id)
        location.filters.query = "Beacon"
        location.selection = [leaf.digest]
        location.position.anchor = leaf.id
        location.expandedPages[base.id] = [try XCTUnwrap(atlas.page?.id)]
        location.follow(leaf)
        location.documentBase = base.id
        location.follow(atlas)
        location.back()
        XCTAssertEqual(location.document, leaf.id)
        XCTAssertEqual(location.documentBase, base.id)
        location.follow(atlas)
        location.returnToResults()
        XCTAssertFalse(location.hasPreviousPage)
        XCTAssertFalse(location.canGoForward)
        XCTAssertNil(location.document)
        XCTAssertNil(location.documentBase)
        XCTAssertEqual(location.position.anchor, leaf.id)
        XCTAssertEqual(catalog.results(location).selected(location.selection).map(\.id), [leaf.id])
        location.back()
        XCTAssertNil(location.base)
        XCTAssertNil(location.document)
        XCTAssertNil(location.expandedPages[other.id])
        XCTAssertEqual(location.expandedPages[base.id]?.count, 1)
    }
}
