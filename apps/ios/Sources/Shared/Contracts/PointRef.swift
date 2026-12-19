/// A neutral world-space point.
struct PointRef: Equatable, Hashable, Sendable {
    var x: Float
    var y: Float

    static let zero = PointRef(x: 0, y: 0)
}
