import Foundation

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
    case restyle(ids: [ObjIdRef], style: StrokeStylePatch)
    case insertImage(ImageInsertSpec)
    case insertEmbedded(EmbeddedInsertSpec)
}

/// Resource-add boundary used by live import (`design/50 §10.1`). The FFI
/// adapter runs the `ff_resource_add_*` state machine on the owner thread.
protocol DocumentResourceAdding {
    /// Runs on the owner thread: `ff_resource_add_begin/write/finish` touches
    /// the borrowed `FfDoc` synchronously (`design/50 §8.4`).
    @MainActor func addResource(mediaType: String, data: Data, expectedSize: Int) async throws -> ResourceIdRef
}

/// The result of one committed `EditIntent`: new document generation and the
/// affected object ids (for example the group created by `.group`).
struct EditReceipt: Equatable, Sendable {
    var generation: UInt64
    var ids: [ObjIdRef]
}
