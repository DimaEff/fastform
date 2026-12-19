/// One neutral pen sample in document space.
struct SlotSample: Equatable, Sendable {
    var x: Float
    var y: Float
    var pressure: Float
    var tiltX: Float
    var tiltY: Float
    var tMicros: UInt64
}
