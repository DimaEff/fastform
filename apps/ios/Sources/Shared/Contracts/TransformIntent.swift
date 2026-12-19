/// The semantic transform kinds understood by the edit ABI.
enum TransformKind: Equatable, Hashable, Sendable {
    case translate
    case scale
    case rotate
    case similarity
}

/// A neutral semantic transform request; the pivot is a world point, not a
/// rectangle.
struct TransformIntent: Equatable, Sendable {
    var kind: TransformKind
    var ids: [ObjIdRef]
    var dx: Float
    var dy: Float
    var sx: Float
    var sy: Float
    var scale: Float
    var angle: Float
    var pivot: PointRef?
}
