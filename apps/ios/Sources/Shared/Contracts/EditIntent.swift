/// A semantic edit request expressed only with neutral Contracts DTOs.
///
/// The adapter in `Shared/FFI` maps these cases to `ff_edit_*`; no `Ff*` type or
/// raw change set leaks into `Shared/Contracts`.
enum EditIntent: Equatable, Sendable {
    case delete([ObjIdRef])
    case transform(TransformIntent)
    case reorder([ObjIdRef], ArrangeIntent)
    case group([ObjIdRef])
    case ungroup(ObjIdRef)
}

/// The result of one committed `EditIntent`: new document generation and the
/// affected object ids (for example the group created by `.group`).
struct EditReceipt: Equatable, Sendable {
    var generation: UInt64
    var ids: [ObjIdRef]
}
