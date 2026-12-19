import Foundation

/// One handler result: the value plus requested effects and an optional
/// diagnostic (`design/48 §3.10`).
///
/// There are deliberately no telemetry fields here: telemetry is
/// host-authoritative and the plugin cannot disable or override it.
struct SlotOutput<O: SlotOutputValue>: Sendable {
    var value: O
    var effects: [Effect]
    var diagnostic: SlotDiagnostic?

    init(value: O, effects: [Effect] = [], diagnostic: SlotDiagnostic? = nil) {
        self.value = value
        self.effects = effects
        self.diagnostic = diagnostic
    }
}
