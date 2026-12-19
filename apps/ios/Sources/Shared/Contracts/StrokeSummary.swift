import Foundation

/// Read-only summary of a selected stroke for the inspector
/// (`design/48 §2.4`).
///
/// Restyling a committed stroke is M5; this neutral DTO only describes the
/// selected stroke so `InspectorPresenter` can render brush, size, color and
/// samples as read-only rows.
struct StrokeSummary: Equatable, Hashable, Sendable {
    var brushId: String
    var size: Double
    var color: UInt32
    var samples: Int

    init(
        brushId: String = "",
        size: Double = 0,
        color: UInt32 = 0,
        samples: Int = 0
    ) {
        self.brushId = brushId
        self.size = size
        self.color = color
        self.samples = samples
    }
}
