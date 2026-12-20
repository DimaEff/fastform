/// Errors surfaced by the host-owned document editing boundary.
enum DocumentEditingError: Error, Equatable, Sendable {
    /// Recovery opened the document read-only (`design/48 §1.7`, `§2.7`,
    /// D5(a)); every mutation is rejected before reaching FFI.
    case readOnly
}

/// The host-owned document editing boundary (`design/48 §3.10`, `§4.7`).
///
/// Task 9 declares the protocol; Task 13 supplies `DocumentEditingAdapter` in
/// `Shared/FFI`, which owns the `FfDoc` and maps each intent to one
/// `ff_edit_delete/transform/reorder/group/ungroup` → `ff_edit_commit` flow.
/// Callers never build a raw change-set payload or touch FFI types.
///
/// Task 19 adds the read-only state: a recovery document reports
/// `isReadOnly == true` and rejects every `apply` with
/// `DocumentEditingError.readOnly`.
protocol DocumentEditing {
    /// True while recovery holds the document read-only.
    var isReadOnly: Bool { get }
    func apply(_ intent: EditIntent) throws -> EditReceipt
}

extension DocumentEditing {
    /// Default for existing test doubles and adapters that are writable.
    var isReadOnly: Bool { false }
}
