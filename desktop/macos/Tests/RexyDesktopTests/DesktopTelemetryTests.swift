#if DEBUG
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
