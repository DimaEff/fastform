import Foundation

/// Appends one CSV row per `ff_stroke_push` (`design/46 §6.1`, `§4.3`).
///
/// `duration_ns` is the host-measured `ff_stroke_last_push_ns`, not a plugin
/// number. The file lives in the app container so it can be pulled with
/// `xcrun devicectl device copy from`.
final class PushLog {
    static let header = "run,target,stroke,push,samples,duration_ns"

    private let url: URL?
    private let run = String(UUID().uuidString.prefix(8))

    private(set) var strokeIndex = 0
    private var pushIndex = 0

    init?() {
        guard let directory = FileManager.default.urls(
            for: .documentDirectory,
            in: .userDomainMask
        ).first else {
            return nil
        }
        let url = directory.appendingPathComponent("push.csv")
        self.url = url
        if !FileManager.default.fileExists(atPath: url.path) {
            try? (Self.header + "\n").data(using: .utf8)?.write(to: url)
        }
    }

    func beginStroke() {
        strokeIndex += 1
        pushIndex = 0
    }

    func record(samples: Int, durationNs: UInt64) {
        guard let url else { return }
        pushIndex += 1
        let line = "\(run),\(Self.target),\(strokeIndex),\(pushIndex),\(samples),\(durationNs)\n"
        guard let data = line.data(using: .utf8),
              let handle = try? FileHandle(forWritingTo: url) else {
            return
        }
        defer { try? handle.close() }
        _ = try? handle.seekToEnd()
        try? handle.write(contentsOf: data)
    }

    private static var target: String {
        #if targetEnvironment(simulator)
        return "simulator"
        #else
        return "device"
        #endif
    }
}
