/// The host-owned document editing boundary (`design/48 §3.10`, `§4.7`).
///
/// Task 9 declares the protocol; Task 13 supplies `DocumentEditingAdapter` in
/// `Shared/FFI`, which owns the `FfDoc` and maps each intent to one
/// `ff_edit_delete/transform/reorder/group/ungroup` → `ff_edit_commit` flow.
/// Callers never build a raw change-set payload or touch FFI types.
protocol DocumentEditing {
    func apply(_ intent: EditIntent) throws -> EditReceipt
}
