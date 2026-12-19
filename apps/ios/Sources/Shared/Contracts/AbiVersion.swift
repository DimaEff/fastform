/// A neutral major/minor/patch ABI version.
struct AbiVersion: Equatable, Hashable, Sendable {
    var major: UInt16
    var minor: UInt16
    var patch: UInt16
}
