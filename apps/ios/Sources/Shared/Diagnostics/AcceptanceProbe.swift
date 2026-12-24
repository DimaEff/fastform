import Dispatch
import Foundation

/// Closed W1-A scope choice: only the two documented scopes are representable.
enum AcceptanceW1AScope: String, CaseIterable, Equatable, Sendable {
    case cold = "w1a.cold"
    case warm = "w1a.warm"
}

/// Documented `scope` values for `reports/ios/metrics.csv` (`design/50 §12.1`).
/// W1-A and W8 scopes are documented in `reports/ios/README.md`; the
/// producer scopes are fixed by the design table.
enum AcceptanceScope {
    static let w1aCold = AcceptanceW1AScope.cold.rawValue
    static let w1aWarm = AcceptanceW1AScope.warm.rawValue
    static let w8ColdStart = "w8.cold_start"
    static let w8Activation = "w8.activation"
    static let w8FirstStroke = "w8.first_stroke"
    static let strokes10000 = "strokes=10000"
    static let strokes1000 = "strokes=1000"
    static let previewReplay = "samples=2000"
    static let editRestyle = "samples=5000"
    static let importFinish = "import"
}

/// One diagnostic signpost record emitted by `AcceptanceProbe`. `durationNs`
/// is `nil` for a point event such as `app.first_frame`.
///
/// `kind` separates diagnostic-only names from metrics whose signpost name
/// coincides with the CSV metric (`edit.restyle`, `stroke.preview_replay`,
/// `import.resource.finish`).
struct AcceptanceSignpostRecord: Equatable, Sendable {
    enum Kind: Equatable, Sendable {
        case diagnostic(DiagnosticMetric)
        case metric(SignpostMetric)
    }

    let kind: Kind
    let startNs: UInt64
    let durationNs: UInt64?

    init(
        diagnostic: DiagnosticMetric,
        startNs: UInt64,
        durationNs: UInt64?
    ) {
        kind = .diagnostic(diagnostic)
        self.startNs = startNs
        self.durationNs = durationNs
    }

    init(metric: SignpostMetric, startNs: UInt64, durationNs: UInt64?) {
        kind = .metric(metric)
        self.startNs = startNs
        self.durationNs = durationNs
    }

    /// The diagnostic signpost name, never the CSV metric name.
    var name: String {
        switch kind {
        case .diagnostic(let diagnostic):
            diagnostic.rawValue
        case .metric(let metric):
            metric.signpostName.description
        }
    }

    /// The diagnostic-only metric for startup/W1-A records, or `nil` for a
    /// metric whose diagnostic name is already its signpost name.
    var diagnostic: DiagnosticMetric? {
        if case .diagnostic(let diagnostic) = kind {
            return diagnostic
        }
        return nil
    }
}

/// One host/device memory phase sample used by the import memory probe.
struct AcceptanceMemorySample: Equatable, Sendable {
    let phase: String
    let peakBytes: UInt64
}

/// Injectable-file acceptance probe. Time comes from `clock` and diagnostic
/// signposts go to `emit`, so host proxy tests never read a real clock or
/// touch `OSSignposter`.
struct AcceptanceProbe {
    /// The import footprint cap (`design/50 §8.4`, M5-D8): 96 MiB.
    static let maxImportIncrementalBytes: UInt64 = 96 * 1024 * 1024
    /// The four accounting phases (`reports/rc/memory_host.csv`).
    static let memoryPhases: Set<String> = [
        "off_main",
        "owner",
        "finish",
        "baseline",
    ]

    private let recorder: PerformanceMetricsRecorder
    private let clock: () -> UInt64
    private let emit: (AcceptanceSignpostRecord) -> Void
    private var launchStartNs: UInt64?
    private var activationStartNs: UInt64?

    init(
        target: String? = nil,
        directory: URL? = nil,
        fileManager: FileManager = .default,
        clock: @escaping () -> UInt64 = { DispatchTime.now().uptimeNanoseconds },
        emit: @escaping (AcceptanceSignpostRecord) -> Void = { record in
            switch record.kind {
            case .diagnostic(let diagnostic):
                Signposts.event(diagnostic)
            case .metric(let metric):
                Signposts.event(metric)
            }
        }
    ) {
        self.recorder = PerformanceMetricsRecorder(
            fileManager: fileManager,
            directory: directory,
            target: target
        )
        self.clock = clock
        self.emit = emit
    }

    /// Maps a diagnostic signpost to its CSV metric. `app.first_frame` is
    /// diagnostic-only and has no CSV row.
    static func csvMetric(for diagnostic: DiagnosticMetric) -> SignpostMetric? {
        switch diagnostic {
        case .acceptanceW1A:
            .w1aLatency
        case .appLaunch:
            .w8ColdStart
        case .appActivation:
            .w8Activation
        case .strokeFirstInk:
            .w8FirstStroke
        case .appFirstFrame:
            nil
        }
    }

    /// Flushes buffered rows to `metrics.csv`.
    func flush() throws {
        try recorder.flush()
    }

    /// Starts the warm/cold launch interval (process start → first frame).
    mutating func beginLaunch() {
        launchStartNs = clock()
    }

    /// Marks the first presented frame. Emits the `app.first_frame` point and
    /// closes the `app.launch` interval, recording `w8.cold_start`.
    mutating func markFirstFrame() {
        let now = clock()
        emit(
            AcceptanceSignpostRecord(
                diagnostic: .appFirstFrame,
                startNs: now,
                durationNs: nil
            )
        )
        guard let launchStartNs else { return }
        let duration = Self.elapsed(from: launchStartNs, to: now)
        emit(
            AcceptanceSignpostRecord(
                diagnostic: .appLaunch,
                startNs: launchStartNs,
                durationNs: duration
            )
        )
        recorder.record(
            .w8ColdStart,
            durationNs: duration,
            scope: AcceptanceScope.w8ColdStart
        )
    }

    /// Starts the activation interval (app active → first usable UI).
    mutating func beginActivation() {
        activationStartNs = clock()
    }

    /// Closes the activation interval and records `w8.activation`.
    mutating func markActivated() {
        let now = clock()
        guard let activationStartNs else { return }
        let duration = Self.elapsed(from: activationStartNs, to: now)
        emit(
            AcceptanceSignpostRecord(
                diagnostic: .appActivation,
                startNs: activationStartNs,
                durationNs: duration
            )
        )
        recorder.record(
            .w8Activation,
            durationNs: duration,
            scope: AcceptanceScope.w8Activation
        )
    }

    /// Closes the first-ink interval measured from activation and records
    /// `w8.first_stroke`.
    mutating func markFirstInk() {
        let now = clock()
        guard let activationStartNs else { return }
        let duration = Self.elapsed(from: activationStartNs, to: now)
        emit(
            AcceptanceSignpostRecord(
                diagnostic: .strokeFirstInk,
                startNs: activationStartNs,
                durationNs: duration
            )
        )
        recorder.record(
            .w8FirstStroke,
            durationNs: duration,
            scope: AcceptanceScope.w8FirstStroke
        )
    }

    /// Records delivered-touch → `CAMetalLayer.presentedTime` latency (`W1-A`).
    mutating func recordW1ALatency(
        deliveredTouchNs: UInt64,
        presentedNs: UInt64,
        scope: AcceptanceW1AScope = .cold
    ) {
        let duration = Self.elapsed(from: deliveredTouchNs, to: presentedNs)
        emit(
            AcceptanceSignpostRecord(
                diagnostic: .acceptanceW1A,
                startNs: deliveredTouchNs,
                durationNs: duration
            )
        )
        recorder.record(
            .w1aLatency,
            durationNs: duration,
            scope: scope.rawValue
        )
    }

    /// Records one restyle replay (`samples=5000`, p95 ≤16.7 ms).
    mutating func recordRestyle(
        startNs: UInt64,
        endNs: UInt64,
        scope: String = AcceptanceScope.editRestyle
    ) {
        let duration = Self.elapsed(from: startNs, to: endNs)
        emit(
            AcceptanceSignpostRecord(
                metric: .editRestyle,
                startNs: startNs,
                durationNs: duration
            )
        )
        recorder.record(.editRestyle, durationNs: duration, scope: scope)
    }

    /// Records one preview replay (`samples=2000`, p95 ≤4 ms). Preview replay
    /// is capped at 2000 samples and must be pushed in bounded chunks.
    mutating func recordPreviewReplay(
        startNs: UInt64,
        endNs: UInt64,
        samples: Int,
        scope: String = AcceptanceScope.previewReplay
    ) {
        precondition(
            (1...2000).contains(samples),
            "stroke.preview_replay is bounded to 2000 samples"
        )
        let duration = Self.elapsed(from: startNs, to: endNs)
        emit(
            AcceptanceSignpostRecord(
                metric: .strokePreviewReplay,
                startNs: startNs,
                durationNs: duration
            )
        )
        recorder.record(
            .strokePreviewReplay,
            durationNs: duration,
            scope: scope
        )
    }

    /// Records `ff_resource_add_finish` (one BLAKE3 + move, p95 ≤16.7 ms).
    mutating func recordImportFinish(
        startNs: UInt64,
        endNs: UInt64,
        scope: String = AcceptanceScope.importFinish
    ) {
        let duration = Self.elapsed(from: startNs, to: endNs)
        emit(
            AcceptanceSignpostRecord(
                metric: .importResourceFinish,
                startNs: startNs,
                durationNs: duration
            )
        )
        recorder.record(
            .importResourceFinish,
            durationNs: duration,
            scope: scope
        )
    }

    /// Checks that a complete set of import memory phases stays within the
    /// 96 MiB incremental cap. Missing or unknown phases fail the check.
    static func importMemoryWithinCap(_ samples: [AcceptanceMemorySample]) -> Bool {
        let phases = Set(samples.map(\.phase))
        guard phases == memoryPhases, samples.count == memoryPhases.count else {
            return false
        }
        return samples.allSatisfy { $0.peakBytes <= maxImportIncrementalBytes }
    }

    private static func elapsed(from start: UInt64, to end: UInt64) -> UInt64 {
        end >= start ? end - start : 0
    }
}

/// One row of `reports/ios/metrics.csv`.
struct AcceptanceCsvRow: Equatable, Sendable {
    let run: String
    let target: String
    let metric: String
    let scope: String
    let sample: Int
    let durationNs: UInt64
}

/// Strict reader errors for `reports/ios/metrics.csv`.
///
/// `.columns` carries the actual field count of the offending row, `.field`
/// carries the zero-based index of an empty required field, and `.integer`
/// carries the zero-based index of a non-integer field.
enum AcceptanceCSVError: Error, Equatable {
    case header
    case columns(Int)
    case field(Int)
    case metric(String)
    case scope(String)
    case target(String)
    case integer(Int)
}

/// Reader/schema table for `reports/ios/metrics.csv` (`design/50 §12.1`).
enum AcceptanceCsvSchema {
    static let header = PerformanceMetricsRecorder.header
    static let metricNames: [String] = [
        "w1a.latency",
        "w8.cold_start",
        "w8.activation",
        "w8.first_stroke",
        "canvas.frame",
        "scene.build",
        "scene.rebuild",
        "edit.incremental",
        "selection.preview",
        "hit_test",
        "tool.update",
        "doc.save",
        "doc.open",
        "edit.restyle",
        "stroke.preview_replay",
        "import.resource.finish",
        "export",
    ]
    /// Exact producer scopes fixed by the design table.
    static let producerScopes: Set<String> = [
        AcceptanceScope.strokes10000,
        AcceptanceScope.strokes1000,
        AcceptanceScope.previewReplay,
        AcceptanceScope.editRestyle,
        AcceptanceScope.importFinish,
    ]
    /// W1-A/W8 scopes documented in `reports/ios/README.md`.
    static let documentedScopes: Set<String> = [
        AcceptanceScope.w1aCold,
        AcceptanceScope.w1aWarm,
        AcceptanceScope.w8ColdStart,
        AcceptanceScope.w8Activation,
        AcceptanceScope.w8FirstStroke,
    ]
    static let allowedScopes: Set<String> = producerScopes.union(documentedScopes)
    /// Diagnostic-only signpost names; they are rejected as CSV metrics.
    static let diagnosticNames: Set<String> = Set(
        DiagnosticMetric.allCases.map(\.rawValue)
    )
    /// Labels accepted in the `target` column. Only `device` is a device gate
    /// target (`isDeviceGateTarget`); the schema itself accepts host/simulator
    /// and proxy/CI labels so non-device rows remain readable and clearly
    /// marked.
    static let allowedTargets: Set<String> = [
        "device",
        "simulator",
        "host",
        "ci",
        "proxy",
    ]

    static func parse(_ text: String) throws -> [AcceptanceCsvRow] {
        let lines = csvLines(text)
        guard let headerLine = lines.first, headerLine == header else {
            throw AcceptanceCSVError.header
        }
        var rows: [AcceptanceCsvRow] = []
        for line in lines.dropFirst() where !line.isEmpty {
            let fields = line
                .split(separator: ",", omittingEmptySubsequences: false)
                .map(String.init)
            guard fields.count == 6 else {
                throw AcceptanceCSVError.columns(fields.count)
            }
            for index in 0..<4 where fields[index].isEmpty {
                throw AcceptanceCSVError.field(index)
            }
            guard let sample = Int(fields[4]) else {
                throw AcceptanceCSVError.integer(4)
            }
            guard let durationNs = UInt64(fields[5]) else {
                throw AcceptanceCSVError.integer(5)
            }
            let row = AcceptanceCsvRow(
                run: fields[0],
                target: fields[1],
                metric: fields[2],
                scope: fields[3],
                sample: sample,
                durationNs: durationNs
            )
            try validate(row)
            rows.append(row)
        }
        return rows
    }

    static func validate(_ row: AcceptanceCsvRow) throws {
        guard !row.run.isEmpty else {
            throw AcceptanceCSVError.field(0)
        }
        guard allowedTargets.contains(row.target) else {
            throw AcceptanceCSVError.target(row.target)
        }
        guard metricNames.contains(row.metric) else {
            throw AcceptanceCSVError.metric(row.metric)
        }
        guard allowedScopes.contains(row.scope) else {
            throw AcceptanceCSVError.scope(row.scope)
        }
        guard row.sample >= 0 else {
            throw AcceptanceCSVError.integer(4)
        }
    }

    static func isDeviceGateTarget(_ row: AcceptanceCsvRow) -> Bool {
        row.target == "device"
    }
}

/// One row of `reports/ios/push.csv`.
struct PushCsvRow: Equatable, Sendable {
    let run: String
    let target: String
    let stroke: Int
    let push: Int
    let samples: Int
    let durationNs: UInt64
}

/// Strict reader errors for `reports/ios/push.csv`.
///
/// `.columns` carries the actual field count and `.integer` carries the
/// zero-based index of a non-integer field.
enum PushCSVError: Error, Equatable {
    case header
    case columns(Int)
    case integer(Int)
}

/// Reader for the `PushLog` format.
enum PushCSVSchema {
    static let header = PushLog.header

    static func parse(_ text: String) throws -> [PushCsvRow] {
        let lines = csvLines(text)
        guard let headerLine = lines.first, headerLine == header else {
            throw PushCSVError.header
        }
        var rows: [PushCsvRow] = []
        for line in lines.dropFirst() where !line.isEmpty {
            let fields = line
                .split(separator: ",", omittingEmptySubsequences: false)
                .map(String.init)
            guard fields.count == 6 else {
                throw PushCSVError.columns(fields.count)
            }
            guard let stroke = Int(fields[2]) else {
                throw PushCSVError.integer(2)
            }
            guard let push = Int(fields[3]) else {
                throw PushCSVError.integer(3)
            }
            guard let samples = Int(fields[4]) else {
                throw PushCSVError.integer(4)
            }
            guard let durationNs = UInt64(fields[5]) else {
                throw PushCSVError.integer(5)
            }
            rows.append(
                PushCsvRow(
                    run: fields[0],
                    target: fields[1],
                    stroke: stroke,
                    push: push,
                    samples: samples,
                    durationNs: durationNs
                )
            )
        }
        return rows
    }
}

/// Splits CSV text on LF, trimming CRLF carriage returns and dropping blank
/// lines produced by the trailing newline.
private func csvLines(_ text: String) -> [String] {
    text.split(separator: "\n", omittingEmptySubsequences: false).map { line in
        var value = String(line)
        if value.hasSuffix("\r") {
            value.removeLast()
        }
        return value
    }
}
