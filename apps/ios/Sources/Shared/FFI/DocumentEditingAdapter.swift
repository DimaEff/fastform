import Foundation

/// The production `DocumentEditing` implementation over the Task 2 edit ABI
/// (`design/48 §1.4`, `§1.11`, `plan/59` Task 13).
///
/// Callers express semantic `EditIntent`s with neutral Contracts DTOs; this
/// adapter maps each one to `ff_edit_*` and commits it once through
/// `ff_edit_commit`. The Rust side builds and caches the change set; Swift
/// never constructs, encodes or applies one.
final class DocumentEditingAdapter: DocumentEditing {
    private let bridge: FastForm
    private var readOnly: Bool

    init(bridge: FastForm, readOnly: Bool = false) {
        self.bridge = bridge
        self.readOnly = readOnly
    }

    /// True when recovery opened the document read-only (`design/48 §1.7`).
    var isReadOnly: Bool { readOnly }

    /// Switches the boundary to/from recovery read-only mode; every later
    /// `apply` throws `DocumentEditingError.readOnly` without touching FFI.
    func setReadOnly(_ value: Bool) {
        readOnly = value
    }

    func apply(_ intent: EditIntent) throws -> EditReceipt {
        guard !readOnly else {
            throw DocumentEditingError.readOnly
        }
        guard let doc = bridge.doc else {
            throw FastFormError(operation: "document", status: FfCode.poisoned)
        }

        switch intent {
        case .delete(let ids):
            let edit = try delete(doc: doc, ids: ids)
            try commit(edit, operation: "ff_edit_commit")
            return EditReceipt(generation: bridge.generation, ids: ids)

        case .transform(let transform):
            let edit = try transformEdit(doc: doc, intent: transform)
            try commit(edit, operation: "ff_edit_commit")
            return EditReceipt(generation: bridge.generation, ids: transform.ids)

        case .reorder(let ids, let arrange):
            let edit = try reorder(doc: doc, ids: ids, arrange: arrange)
            try commit(edit, operation: "ff_edit_commit")
            return EditReceipt(generation: bridge.generation, ids: ids)

        case .group(let ids):
            let (edit, group) = try groupEdit(doc: doc, ids: ids)
            try commit(edit, operation: "ff_edit_commit")
            return EditReceipt(generation: bridge.generation, ids: [group])

        case .ungroup(let id):
            let edit = try ungroup(doc: doc, id: id)
            try commit(edit, operation: "ff_edit_commit")
            return EditReceipt(generation: bridge.generation, ids: [id])

        case .restyle, .insertImage, .insertEmbedded:
            // Stub for the Task 5 red commit; the FFI mapping lands in the
            // feature commit.
            throw FastFormError(operation: "ff_edit_restyle", status: FfCode.unsupported)
        }
    }

    // MARK: - Constructors

    private func delete(doc: OpaquePointer, ids: [ObjIdRef]) throws -> OpaquePointer {
        let raw = ids.map(FfiMapping.ffObjId)
        var edit: OpaquePointer?
        let status = raw.withUnsafeBufferPointer { buffer in
            ff_edit_delete(doc, buffer.baseAddress, buffer.count, &edit)
        }
        return try requireEdit(status, edit, operation: "ff_edit_delete")
    }

    private func transformEdit(
        doc: OpaquePointer,
        intent: TransformIntent
    ) throws -> OpaquePointer {
        let raw = intent.ids.map(FfiMapping.ffObjId)
        var transform = FfiMapping.ffTransform(intent)
        var edit: OpaquePointer?
        let status = raw.withUnsafeBufferPointer { buffer in
            ff_edit_transform(
                doc,
                buffer.baseAddress,
                buffer.count,
                &transform,
                &edit
            )
        }
        return try requireEdit(status, edit, operation: "ff_edit_transform")
    }

    private func reorder(
        doc: OpaquePointer,
        ids: [ObjIdRef],
        arrange: ArrangeIntent
    ) throws -> OpaquePointer {
        let raw = ids.map(FfiMapping.ffObjId)
        var edit: OpaquePointer?
        let status = raw.withUnsafeBufferPointer { buffer in
            ff_edit_reorder(
                doc,
                buffer.baseAddress,
                buffer.count,
                FfiMapping.ffArrange(arrange),
                &edit
            )
        }
        return try requireEdit(status, edit, operation: "ff_edit_reorder")
    }

    private func groupEdit(
        doc: OpaquePointer,
        ids: [ObjIdRef]
    ) throws -> (OpaquePointer, ObjIdRef) {
        let raw = ids.map(FfiMapping.ffObjId)
        var edit: OpaquePointer?
        var group = FfObjId()
        let status = raw.withUnsafeBufferPointer { buffer in
            ff_edit_group(
                doc,
                buffer.baseAddress,
                buffer.count,
                &group,
                &edit
            )
        }
        let handle = try requireEdit(status, edit, operation: "ff_edit_group")
        return (handle, FfiMapping.objIdRef(group))
    }

    private func ungroup(doc: OpaquePointer, id: ObjIdRef) throws -> OpaquePointer {
        var edit: OpaquePointer?
        let status = ff_edit_ungroup(doc, FfiMapping.ffObjId(id), &edit)
        return try requireEdit(status, edit, operation: "ff_edit_ungroup")
    }

    // MARK: - Commit

    private func requireEdit(
        _ status: Int32,
        _ edit: OpaquePointer?,
        operation: String
    ) throws -> OpaquePointer {
        guard status == FfCode.ok, let edit else {
            throw FastFormError(operation: operation, status: status)
        }
        return edit
    }

    private func commit(_ edit: OpaquePointer, operation: String) throws {
        let status = ff_edit_commit(edit)
        guard status == FfCode.ok else {
            // A failed commit leaves the handle alive only for cancel and
            // diagnostics; consume it so the document can release it.
            ff_edit_cancel(edit)
            throw FastFormError(operation: operation, status: status)
        }
    }
}

/// Read-only decorator over any `DocumentEditing` (`design/48 §1.7`,
/// `§2.7`, D5(a)). Recovery wraps the boundary so apply/edit/tool mutations
/// fail with `DocumentEditingError.readOnly` before the wrapped adapter is
/// reached.
final class ReadOnlyDocumentEditing: DocumentEditing {
    private let wrapped: DocumentEditing

    init(wrapping wrapped: DocumentEditing) {
        self.wrapped = wrapped
    }

    var isReadOnly: Bool { true }

    func apply(_ intent: EditIntent) throws -> EditReceipt {
        throw DocumentEditingError.readOnly
    }
}
