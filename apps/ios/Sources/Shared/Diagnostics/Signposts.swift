import Dispatch
import Foundation
import os

/// One measured acceptance point (`design/48 §1.8`, `§7.3`, `plan/59`
/// Task 22). Signpost names are stable so a Metal System Trace labels the
/// same interval the harness times.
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
    case previewReplay = "stroke.preview_replay"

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
        case .previewReplay: "stroke.preview_replay"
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
    private let run = String(UUID().uuidString.prefix(8))
    private var nextSample: [String: Int] = [:]
    private var rows: [String] = []

    init(fileManager: FileManager = .default) {
        self.fileManager = fileManager
        if let directory = fileManager.urls(
            for: .documentDirectory,
            in: .userDomainMask
        ).first {
            url = directory.appendingPathComponent("metrics.csv")
        } else {
            url = nil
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
            "\(run),\(PerformanceTarget.current),\(metric.rawValue),\(scope),\(sample),\(durationNs)"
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
