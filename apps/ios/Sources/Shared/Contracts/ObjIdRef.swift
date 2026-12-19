/// A neutral reference to one document object: actor plus per-actor counter.
struct ObjIdRef: Equatable, Hashable, Sendable {
    var actor: UInt64
    var counter: UInt64
}
