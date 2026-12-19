/// A neutral capability grant token bound to a slot generation.
struct CapabilityToken: Equatable, Hashable, Sendable {
    var slot: UInt32
    var generation: UInt32
}
