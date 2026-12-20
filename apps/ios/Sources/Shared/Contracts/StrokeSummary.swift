import Foundation

/// Read-only summary of a selected stroke for the inspector
/// (`design/48 §2.4`, `design/50 §10.1`).
///
/// M5 extends the summary with the fields the interactive restyle controls
/// need (`opacity`, `brushVersion`, `extraPresent`, `editable`); values are
/// neutral DTOs and never CBOR.
struct StrokeSummary: Equatable, Hashable, Sendable {
    var brushId: String
    var size: Double
    var color: UInt32
    var samples: Int
    var opacity: Double
    var brushVersion: String
    var extraPresent: Bool
    var editable: Bool

    init(
        brushId: String = "",
        size: Double = 0,
        color: UInt32 = 0,
        samples: Int = 0,
        opacity: Double = 1,
        brushVersion: String = "",
        extraPresent: Bool = false,
        editable: Bool = false
    ) {
        self.brushId = brushId
        self.size = size
        self.color = color
        self.samples = samples
        self.opacity = opacity
        self.brushVersion = brushVersion
        self.extraPresent = extraPresent
        self.editable = editable
    }
}
