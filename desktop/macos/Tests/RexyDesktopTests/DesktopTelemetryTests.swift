#if DEBUG
import RexyClient
import XCTest
@testable import RexyDesktop

final class DesktopTelemetryTests: XCTestCase {
    @MainActor
    func testBothSettingsAreRequiredAndEnvironmentWinsIndependently() throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer {
            DesktopTelemetry.stop()
            defaults.removePersistentDomain(forName: suite)
        }
        let destination = TraceConfiguration.destinationVariable
        let enabled = TraceConfiguration.enabledVariable
        let url = "http://127.0.0.1:4318"
        func check(_ environment: [String: String], _ expected: Bool, line: UInt = #line) {
            let config = TraceConfiguration(defaults: defaults, environment: environment)
            DesktopTelemetry.configure(config)
            XCTAssertEqual(DesktopTelemetry.begin(.startup) != nil, expected, line: line)
        }

        let empty = TraceConfiguration(defaults: defaults, environment: [:])
        XCTAssertNil(empty.endpoint)
        XCTAssertFalse(empty.enabled)
        check([:], false)
        check([destination: url], false)
        check([enabled: "true"], false)
        check([destination: url, enabled: "true"], true)
        defaults.set(url, forKey: TraceConfiguration.destinationKey)
        defaults.set(false, forKey: TraceConfiguration.enabledKey)
        check([:], false)
        check([enabled: "true"], true)
        defaults.set(true, forKey: TraceConfiguration.enabledKey)
        check([:], true)
        for override in ["", "false", "0", "yes", "not-a-boolean"] {
            check([enabled: override], false)
        }
        for override in ["", " ", "bad", "file:///tmp/log"] {
            check([destination: override], false)
        }
        let changed = TraceConfiguration(defaults: defaults, environment: [destination: "https://example.test/collector"])
        XCTAssertEqual(changed.endpoint?.absoluteString, "https://example.test/collector")
    }

    @MainActor
    func testReaderTraceBoundedQueueAndRevocation() throws {
        // Stay on the main actor until stop so the delayed export never starts.
        let config = TraceConfiguration(environment: [TraceConfiguration.destinationVariable: "http://localhost:4318",
                                                       TraceConfiguration.enabledVariable: "true"])
        DesktopTelemetry.configure(config)
        defer { DesktopTelemetry.stop() }
        let first = try XCTUnwrap(DesktopTelemetry.current)
        let load = try XCTUnwrap(ReadingMeasurement(target: 20))
        load.laidOut(0..<8, total: 25, cached: true)
        XCTAssertTrue(first.pending.isEmpty)
        load.laidOut(16..<25, total: 25)
        XCTAssertEqual(first.pending.count, 1)
        load.laidOut(8..<16, total: 25)
        XCTAssertEqual(first.pending.map(\.operation), [.firstLayout, .geometry])
        XCTAssertEqual(first.pending.last?.counts[.reused], 8)
        load.laidOut(0..<8, total: 25)
        load.interrupt()
        let records = first.pending
        XCTAssertEqual(records.map(\.operation), [.firstLayout, .geometry, .reading])
        let root = try XCTUnwrap(records.last)
        XCTAssertTrue(records.dropLast().allSatisfy { $0.trace == root.trace && $0.parent == root.id })
        XCTAssertEqual(root.counts[.cancelled], 0)
        let unfinished = DesktopTelemetry.begin(.history)
        for _ in 0..<200 { DesktopTelemetry.begin(.render)?.end() }
        XCTAssertEqual(first.pending.count, 128)
        DesktopTelemetry.configure(config)
        XCTAssertTrue(first.pending.isEmpty)
        unfinished?.end()
        XCTAssertTrue(try XCTUnwrap(DesktopTelemetry.current).pending.isEmpty)
        let interrupted = try XCTUnwrap(ReadingMeasurement())
        interrupted.interrupt()
        XCTAssertEqual(DesktopTelemetry.current?.pending.last?.counts[.cancelled], 1)
        DesktopTelemetry.stop()
        XCTAssertNil(DesktopTelemetry.begin(.reading))
    }

    func testPrivateServerMeasuresRealCallsOnce() async throws {
        guard let binary = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching debug helper.")
        }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Sample")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try "button { display: block; }\n".write(to: project.appendingPathComponent("spacing.css"),
                                                  atomically: true, encoding: .utf8)
        let server = try await Workspace.connect(binary: URL(fileURLWithPath: binary), root: project,
                                                 state: root.appendingPathComponent("state"), offline: true)
        do {
            let session = UUID().uuidString
            _ = try await server.open(session)
            let prompt = try Prompt(#":review-css {"path":"spacing.css","selector":"button","x":0,"y":-28}"# + "\n\nMove up")
            _ = await server.timings(session, through: 0, finish: false)
            try await server.send(prompt, to: session, propose: true)
            let deadline = ContinuousClock.now + .seconds(10)
            var page = try await server.events(session, after: 0)
            while !page.events.contains(where: { $0.kind == "assistant" }) && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(50))
                page = try await server.events(session, after: 0)
            }
            let answer = try XCTUnwrap(page.events.last { $0.kind == "assistant" })
            let calls = await server.timings(session, through: answer.sequence, finish: true)
            if ProcessInfo.processInfo.environment["REXY_TEST_PACKAGED_SERVER"] == "1" {
                // Compact Rust builds disable the private debug timing recorder.
                XCTAssertTrue(calls.isEmpty)
                await server.close()
                return
            }
            let executions = calls.filter { ["model", "read", "tool"].contains($0.operation) }
            XCTAssertEqual(executions.map(\.operation), ["model", "read", "model", "tool", "model"])
            for phase in ["inbox", "catalog", "context", "policy", "persist", "route"] {
                XCTAssertTrue(calls.contains { $0.operation == phase }, phase)
            }
            let read = try XCTUnwrap(executions.dropFirst().first?.counts)
            XCTAssertEqual(read["tool_kind"], 1)
            XCTAssertNotNil(read["dispatch_us"])
            XCTAssertGreaterThan(read["argument_bytes"] ?? 0, 0)
            XCTAssertGreaterThan(read["result_bytes"] ?? 0, 0)
            XCTAssertEqual(read["result_bytes"], read["saved_bytes"])
            XCTAssertEqual(executions.first?.counts?["tools_requested"], 1)
            XCTAssertEqual(executions.first?.counts?["provider_kind"], 1)
            XCTAssertGreaterThan(executions.dropFirst(2).first?.counts?["context_tool_bytes"] ?? 0, 0)
            XCTAssertTrue(calls.allSatisfy { $0.duration > 0 && $0.end > $0.duration && !$0.failed })
            let replay = await server.timings(session, through: answer.sequence, finish: true)
            XCTAssertTrue(replay.isEmpty)
        } catch {
            await server.close()
            throw error
        }
        await server.close()
    }

    @MainActor
    func testMessageStepsUseOneTraceAndExcludeServerIdentifiers() throws {
        DesktopTelemetry.configure(TraceConfiguration(environment: [
            TraceConfiguration.destinationVariable: "http://localhost:4318",
            TraceConfiguration.enabledVariable: "true"
        ]))
        defer { DesktopTelemetry.stop() }
        let root = try XCTUnwrap(DesktopTelemetry.begin(.message))
        let end = UInt64(Date().timeIntervalSince1970 * 1_000_000_000)
        root.interval(.model, end: end, duration: 500)
        root.interval(.tool, end: end + 100, duration: 100, failed: true)
        root.delivered(at: end + 1000, recordedAt: Int64(end / 1_000_000))
        root.finishMessage(received: end + 1000, failed: false, cancelled: false)
        let spans = try XCTUnwrap(DesktopTelemetry.current?.pending)
        let message = try XCTUnwrap(spans.last)
        XCTAssertEqual(spans.map(\.operation), [.model, .tool, .delivery, .message])
        XCTAssertTrue(spans.dropLast().allSatisfy { $0.trace == message.trace && $0.parent == message.id })
        XCTAssertEqual(spans[1].counts[.failed], 1)
        XCTAssertEqual(spans[2].duration, 900)
    }

    @MainActor
    func testAutomaticWaitStaysInTraceUntilAnActualStop() throws {
        DesktopTelemetry.configure(TraceConfiguration(environment: [
            TraceConfiguration.destinationVariable: "http://localhost:4318",
            TraceConfiguration.enabledVariable: "true"
        ]))
        defer { DesktopTelemetry.stop() }
        let root = try XCTUnwrap(DesktopTelemetry.begin(.message))
        var wait = ActivationWait()
        func event(_ kind: String, _ reason: String, _ at: Int) throws -> Event {
            let raw = try JSONSerialization.data(withJSONObject: [
                "kind": kind, "reason": reason, "atMs": at, "sequence": at
            ])
            return try JSONDecoder().decode(Event.self, from: raw)
        }
        XCTAssertTrue(wait.continues(try event("suspended", "subagent_wait", 100), span: root))
        XCTAssertFalse(wait.continues(try event("started", "", 130), span: root))
        XCTAssertTrue(wait.continues(try event("suspended", "provider_retry_scheduled", 150), span: root))
        XCTAssertFalse(wait.continues(try event("started", "", 220), span: root))
        XCTAssertFalse(wait.continues(try event("suspended", "user_paused", 250), span: root))
        XCTAssertEqual(DesktopTelemetry.current?.pending.map(\.operation), [.childWait, .retryDelay])
        XCTAssertEqual(DesktopTelemetry.current?.pending.map(\.duration), [30_000_000, 70_000_000])
    }

    @MainActor
    func testCountsStayNumericAndNestedCallsRemainDistinct() throws {
        DesktopTelemetry.configure(TraceConfiguration(environment: [
            TraceConfiguration.destinationVariable: "http://localhost:4318",
            TraceConfiguration.enabledVariable: "true"
        ]))
        defer { DesktopTelemetry.stop() }
        let root = try XCTUnwrap(DesktopTelemetry.begin(.message))
        let decoder = JSONDecoder()
        for (operation, counts) in [("model", ["input_tokens": 30, "retry_index": 1, "private_path": 7,
                                               "cache_read_reports": 1, "cached_tokens": 0, "input_items": 5,
                                               "previous_items": 4, "matching_items": 3, "same_configuration": 1]),
                                    ("read", ["nested": 1, "result_bytes": 100]),
                                    ("program", ["result_bytes": 5]), ("secret", ["result_bytes": 8])] {
            let raw = try JSONSerialization.data(withJSONObject: [
                "operation": operation, "input": 7, "duration": 12, "end": 42, "failed": operation == "read",
                "counts": counts
            ])
            MessageTraces.record(try decoder.decode(Workspace.Timing.self, from: raw), span: root)
        }
        root.finishMessage(received: 42, failed: false, cancelled: false)
        let records = try XCTUnwrap(DesktopTelemetry.current?.pending)
        let totals = try XCTUnwrap(records.last?.counts)
        XCTAssertEqual(records.count, 4)
        XCTAssertEqual(totals[.inputTokens], 30)
        XCTAssertEqual(totals[.cachedTokens], 0)
        XCTAssertEqual(totals[.cacheReadReports], 1)
        XCTAssertEqual(records.first?.counts[.inputItems], 5)
        XCTAssertEqual(records.first?.counts[.previousItems], 4)
        XCTAssertEqual(records.first?.counts[.matchingItems], 3)
        XCTAssertEqual(records.first?.counts[.sameConfiguration], 1)
        XCTAssertNil(totals[.matchingItems])
        XCTAssertEqual(totals[.retries], 1)
        XCTAssertEqual(totals[.toolCalls], 2)
        XCTAssertEqual(totals[.nestedCalls], 1)
        XCTAssertEqual(totals[.resultBytes], 105)
        XCTAssertEqual(totals[.toolFailures], 1)
        let json = try JSONSerialization.data(withJSONObject: records.map(\.json))
        XCTAssertFalse(String(decoding: json, as: UTF8.self).contains("private_path"))
    }

    @MainActor
    func testSearchTracesOnlyCountTheRestoredSelection() async throws {
        DesktopTelemetry.configure(TraceConfiguration(environment: [
            TraceConfiguration.destinationVariable: "http://localhost:4318",
            TraceConfiguration.enabledVariable: "true"
        ]))
        defer { DesktopTelemetry.stop() }
        let location = SearchLocation()
        location.artefacts = true
        location.selectedItem = "selected"
        location.beginOpening()
        location.restoredArtefact("fallback")
        location.selectedItem = "different"
        location.restoredArtefact("different")
        location.finishVisit()
        location.selectedItem = "selected"
        location.beginOpening()
        location.restoredArtefact("selected")
        location.finishVisit()
        await withCheckedContinuation { continuation in
            DispatchQueue.main.async { continuation.resume() }
        }
        let spans = try XCTUnwrap(DesktopTelemetry.current?.pending)
        XCTAssertFalse(spans.contains { $0.operation == .firstPreview })
        let visits = spans.filter { $0.operation == .restoreArtefact }
        XCTAssertEqual(visits.map { $0.counts[.cancelled] }, [1, 0])
    }

    func testProbeAggregatesShortDelaysAndResetsBetweenWindows() throws {
        var probe = SchedulingWindow(start: 0)
        XCTAssertNil(probe.add(delay: 16_000_000, now: 66_000_000))
        XCTAssertNil(probe.add(delay: 23_101_900, now: 139_101_900))
        let first = try XCTUnwrap(probe.add(delay: 1, now: 5_000_001_000))
        XCTAssertEqual(first.duration, 5_000_001_000)
        XCTAssertEqual(first.counts, [.samples: 3, .delayed: 1, .maxDelay: 23_101])
        let second = try XCTUnwrap(probe.add(delay: 0, now: 10_000_001_000))
        XCTAssertEqual(second.counts, [.samples: 1, .delayed: 0, .maxDelay: 0])
    }

    @MainActor
    func testBufferDropsAreReportedOnceWithoutExpandingTheBatch() throws {
        DesktopTelemetry.configure(TraceConfiguration(environment: [
            TraceConfiguration.destinationVariable: "http://localhost:4318",
            TraceConfiguration.enabledVariable: "true"
        ]))
        defer { DesktopTelemetry.stop() }
        let telemetry = try XCTUnwrap(DesktopTelemetry.current)
        for _ in 0..<137 { DesktopTelemetry.begin(.render)?.end() }
        let first = telemetry.takeBatch()
        XCTAssertEqual(first.count, 128)
        XCTAssertEqual(first.compactMap { $0.counts[.dropped] }, [9])
        DesktopTelemetry.begin(.render)?.end()
        XCTAssertNil(telemetry.takeBatch().first?.counts[.dropped])
    }

    @MainActor
    func testInterruptedContextOpenCannotEndDismissalOrLeakIntoNextVisit() throws {
        DesktopTelemetry.configure(TraceConfiguration(environment: [
            TraceConfiguration.destinationVariable: "http://localhost:4318",
            TraceConfiguration.enabledVariable: "true"
        ]))
        defer { DesktopTelemetry.stop() }
        let model = DesktopModel()
        model.pickingLibrary = true
        model.pickingLibrary = false
        model.contextPresented(true)
        model.contextPresented(false)
        model.pickingLibrary = true
        model.contextPresented(true)
        let visits = try XCTUnwrap(DesktopTelemetry.current?.pending)
        XCTAssertEqual(visits.map(\.operation), [.contextOpen, .contextClose, .contextOpen])
        XCTAssertEqual(visits.map { $0.counts[.cancelled] }, [1, 0, 0])
    }

    @MainActor
    func testFailedAttachmentBelongsToSelectionWithoutRecordingItsContents() throws {
        DesktopTelemetry.configure(TraceConfiguration(environment: [
            TraceConfiguration.destinationVariable: "http://localhost:4318",
            TraceConfiguration.enabledVariable: "true"
        ]))
        defer { DesktopTelemetry.stop() }
        let model = DesktopModel()
        let root = try XCTUnwrap(DesktopTelemetry.begin(.selectionPrepare))
        let chat = SidebarChat(url: URL(fileURLWithPath: "/private-canary"), id: "private-canary", connection: "test")
        XCTAssertThrowsError(try model.commitImport([], for: chat, parent: root))
        root.finish(cancelled: false, failed: true)
        root.finish(cancelled: true)
        let batch = try XCTUnwrap(DesktopTelemetry.current?.pending)
        XCTAssertEqual(batch.map(\.operation), [.attachmentCommit, .selectionPrepare])
        XCTAssertEqual(batch.first?.parent, batch.last?.id)
        XCTAssertEqual(batch.first?.trace, batch.last?.trace)
        XCTAssertTrue(batch.allSatisfy { $0.counts[.failed] == 1 && $0.counts[.cancelled] == 0 })
        XCTAssertFalse(String(decoding: try TraceExporter.payload(batch), as: UTF8.self).contains("private-canary"))
    }

    func testDestinations() {
        for invalid in ["http://example.test", "https://", "ftp://localhost", "https://x:65536",
                        "http://127.0.0.1.example.org", "https://u:p@example.test", "https://x/?key=secret",
                        "https://x/#fragment", "http://localhost:0", "https://foo bar"] {
            XCTAssertNil(TraceConfiguration.resolve(invalid), invalid)
        }
        for base in ["http://localhost:4318", "http://[::1]:4318", "https://example.test"] {
            XCTAssertEqual(TraceConfiguration.resolve(base)?.absoluteString, base + "/v1/traces")
            XCTAssertEqual(TraceConfiguration.resolve(base + "/v1/traces")?.absoluteString, base + "/v1/traces")
        }
    }

    func testOTLPJSONUsesTypedCountsAndParentIDs() throws {
        let root = TraceRecord(operation: .reading, duration: 100)
        let child = TraceRecord(operation: .firstLayout, trace: root.trace, parent: root.id,
                                duration: 50, counts: [.blocks: 12])
        let data = try TraceExporter.payload([root, child])
        typealias Object = [String: Any]
        let payload = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? Object)
        let resource = try XCTUnwrap((payload["resourceSpans"] as? [Object])?.first)
        let scope = try XCTUnwrap((resource["scopeSpans"] as? [Object])?.first)
        let spans = try XCTUnwrap(scope["spans"] as? [Object])
        XCTAssertEqual(spans.count, 2)
        XCTAssertEqual(spans[0]["traceId"] as? String, spans[1]["traceId"] as? String)
        XCTAssertEqual((spans[0]["traceId"] as? String)?.count, 32)
        XCTAssertEqual((spans[0]["spanId"] as? String)?.count, 16)
        XCTAssertEqual(spans[0]["spanId"] as? String, spans[1]["parentSpanId"] as? String)
        XCTAssertNil(spans[0]["parentSpanId"])
        XCTAssertEqual(spans[1]["name"] as? String, "reading.first_layout")
        let start = try XCTUnwrap((spans[1]["startTimeUnixNano"] as? String).flatMap(UInt64.init))
        let end = try XCTUnwrap((spans[1]["endTimeUnixNano"] as? String).flatMap(UInt64.init))
        XCTAssertEqual(end - start, 50)
        let count = try XCTUnwrap((spans[1]["attributes"] as? [Object])?.first)
        XCTAssertEqual(count["key"] as? String, "rexy.blocks")
        XCTAssertEqual(count["value"] as? [String: String], ["intValue": "12"])
    }
}
#endif
