import Dispatch
import Foundation
import os

/// One measured acceptance point (`design/48 §1.8`, `§7.3`, `plan/59`
/// Task 22, `design/50 §12.1`). `rawValue` is the exact CSV metric name in
/// `reports/ios/metrics.csv`; `signpostName` is the separate diagnostic name
/// shown in Instruments/Metal System Trace.
enum SignpostMetric: String, CaseIterable, Equatable, Hashable, Sendable {
    case canvasFrame = "canvas.frame"
    case sceneBuild = "scene.build"
    case canvasRebuild = "scene.rebuild"
    case incrementalEdit = "edit.incremental"
    case selectionPreview = "selection.preview"
    case hitTest = "hit_test"
    case toolUpdate = "tool.update"
    case documentSave = "doc.save"
    case documentOpen = "doc.open"
    case export = "export"
    case w1aLatency = "w1a.latency"
    case w8ColdStart = "w8.cold_start"
    case w8Activation = "w8.activation"
    case w8FirstStroke = "w8.first_stroke"
    case editRestyle = "edit.restyle"
    case strokePreviewReplay = "stroke.preview_replay"
    case importResourceFinish = "import.resource.finish"

    /// Backward-compatible spelling for the preview scratch path and the
    /// existing prediction test; it is the same metric as
    /// `.strokePreviewReplay`.
    static let previewReplay: SignpostMetric = .strokePreviewReplay

    /// Signpost name used by `OSSignposter` (a compile-time constant).
    var signpostName: StaticString {
        switch self {
        case .canvasFrame: "canvas.frame"
        case .sceneBuild: "scene.build"
        case .canvasRebuild: "scene.rebuild"
        case .incrementalEdit: "edit.incremental"
        case .selectionPreview: "selection.preview"
        case .hitTest: "hit_test"
        case .toolUpdate: "tool.update"
        case .documentSave: "doc.save"
        case .documentOpen: "doc.open"
        case .export: "export"
        case .w1aLatency: "acceptance.w1a"
        case .w8ColdStart: "app.launch"
        case .w8Activation: "app.activation"
        case .w8FirstStroke: "stroke.first_ink"
        case .editRestyle: "edit.restyle"
        case .strokePreviewReplay: "stroke.preview_replay"
        case .importResourceFinish: "import.resource.finish"
        }
    }
}

/// Diagnostic-only signposts. They appear in Instruments and in the
/// `AcceptanceProbe` event stream, but never as rows of `metrics.csv`.
/// `app.first_frame` is a point event inside the `app.launch` interval.
enum DiagnosticMetric: String, CaseIterable, Equatable, Hashable, Sendable {
    case acceptanceW1A = "acceptance.w1a"
    case appLaunch = "app.launch"
    case appFirstFrame = "app.first_frame"
    case appActivation = "app.activation"
    case strokeFirstInk = "stroke.first_ink"

    /// Compile-time signpost name for `OSSignposter`.
    var signpostName: StaticString {
        switch self {
        case .acceptanceW1A: "acceptance.w1a"
        case .appLaunch: "app.launch"
        case .appFirstFrame: "app.first_frame"
        case .appActivation: "app.activation"
        case .strokeFirstInk: "stroke.first_ink"
        }
    }
}

/// Signpost wrappers around the shared `dev.fastform.spike` points-of-interest
/// log. The same intervals are visible in Instruments/Metal System Trace and
/// measured with a monotonic clock by the test harness.
enum Signposts {
    static let subsystem = "dev.fastform.spike"

    private static let signposter = OSSignposter(
        subsystem: subsystem,
        category: .pointsOfInterest
    )

    static func begin(_ metric: SignpostMetric) -> OSSignpostIntervalState {
        signposter.beginInterval(metric.signpostName)
    }

    static func end(_ metric: SignpostMetric, _ state: OSSignpostIntervalState) {
        signposter.endInterval(metric.signpostName, state)
    }

    static func event(_ metric: SignpostMetric) {
        signposter.emitEvent(metric.signpostName)
    }

    static func begin(_ metric: DiagnosticMetric) -> OSSignpostIntervalState {
        signposter.beginInterval(metric.signpostName)
    }

    static func end(_ metric: DiagnosticMetric, _ state: OSSignpostIntervalState) {
        signposter.endInterval(metric.signpostName, state)
    }

    static func event(_ metric: DiagnosticMetric) {
        signposter.emitEvent(metric.signpostName)
    }

    /// Runs `body` bracketed by a signpost interval and returns its value plus
    /// the elapsed nanoseconds. This measures; it never invents a result.
    static func measure<T>(
        _ metric: SignpostMetric,
        _ body: () throws -> T
    ) rethrows -> (value: T, durationNs: UInt64) {
        let start = DispatchTime.now().uptimeNanoseconds
        let state = begin(metric)
        defer { end(metric, state) }
        let value = try body()
        let elapsed = DispatchTime.now().uptimeNanoseconds &- start
        return (value, elapsed)
    }
}

/// Why a metric sample was recorded (CSV `target` column).
enum PerformanceTarget {
    static var current: String {
        #if targetEnvironment(simulator)
        return "simulator"
        #elseif os(iOS)
        return "device"
        #else
        return "host"
        #endif
    }

    /// `target=device` is emitted only on an actual iOS device. On a host or
    /// simulator an injected target can narrow the label but never fabricates
    /// a device row, and an unknown label falls back to the actual target so
    /// the writer cannot emit a row the CSV reader rejects.
    static func effective(_ requested: String?) -> String {
        let actual = current
        guard let requested,
              AcceptanceCsvSchema.allowedTargets.contains(requested)
        else {
            return actual
        }
        if requested == "device" && actual != "device" {
            return actual
        }
        return requested
    }
}

/// Appends raw p95 samples to `Documents/metrics.csv` so the human can copy
/// the evidence into `reports/ios/` (`design/48 §7.3–7.4`).
///
/// The file is created on the device only by the acceptance harness; no
/// sample or summary is synthesized. Columns match `reports/ios/README.md`.
final class PerformanceMetricsRecorder {
    static let header = "run,target,metric,scope,sample,duration_ns"

    private let fileManager: FileManager
    private let url: URL?
    private let target: String
    private let run = String(UUID().uuidString.prefix(8))
    private var nextSample: [String: Int] = [:]
    private var rows: [String] = []

    init(
        fileManager: FileManager = .default,
        directory: URL? = nil,
        target: String? = nil
    ) {
        self.fileManager = fileManager
        self.target = PerformanceTarget.effective(target)
        let resolved: URL?
        if let directory {
            resolved = directory.appendingPathComponent("metrics.csv")
        } else if let documents = fileManager.urls(
            for: .documentDirectory,
            in: .userDomainMask
        ).first {
            resolved = documents.appendingPathComponent("metrics.csv")
        } else {
            resolved = nil
        }
        url = resolved
        if let resolved {
            try? fileManager.createDirectory(
                at: resolved.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
        }
    }

    /// Records one measured duration (`durationNs` comes from a signpost-timed
    /// FFI call, never from a constant).
    func record(
        _ metric: SignpostMetric,
        durationNs: UInt64,
        scope: String = ""
    ) {
        let key = "\(metric.rawValue)|\(scope)"
        let sample = nextSample[key, default: 0]
        nextSample[key] = sample + 1
        rows.append(
            "\(run),\(target),\(metric.rawValue),\(scope),\(sample),\(durationNs)"
        )
    }

    /// Appends buffered rows, writing the header only when the file is new.
    func flush() throws {
        guard let url else { return }
        var payload = Data()
        if !fileManager.fileExists(atPath: url.path) {
            payload.append(Data((Self.header + "\n").utf8))
        } else if let existing = try? Data(contentsOf: url),
                  existing.last != 0x0A {
            payload.append(Data("\n".utf8))
        }
        guard !rows.isEmpty else {
            if !payload.isEmpty {
                try payload.write(to: url, options: .atomic)
            }
            return
        }
        payload.append(Data((rows.joined(separator: "\n") + "\n").utf8))
        if fileManager.fileExists(atPath: url.path),
           let handle = try? FileHandle(forWritingTo: url) {
            defer { try? handle.close() }
            try handle.seekToEnd()
            try handle.write(contentsOf: payload)
        } else {
            try payload.write(to: url, options: .atomic)
        }
        rows.removeAll(keepingCapacity: true)
    }

    /// The nearest-rank percentile of raw samples (for example p95 at
    /// `0.95`), matching the Rust acceptance harness (`count * fraction`
    /// rounded up, one-based).
    static func percentile(_ samples: [UInt64], _ fraction: Double) -> UInt64? {
        guard !samples.isEmpty else { return nil }
        let sorted = samples.sorted()
        let rank = Int((Double(sorted.count) * fraction).rounded(.up)) - 1
        let index = min(max(rank, 0), sorted.count - 1)
        return sorted[index]
    }
}
