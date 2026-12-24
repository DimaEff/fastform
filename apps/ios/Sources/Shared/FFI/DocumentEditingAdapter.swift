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
    private let acceptance: AcceptanceHarness
    private var readOnly: Bool

    init(
        bridge: FastForm,
        readOnly: Bool = false,
        acceptance: AcceptanceHarness = .inactive
    ) {
        self.bridge = bridge
        self.acceptance = acceptance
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

        case .restyle(let ids, let style):
            let edit = try restyle(doc: doc, ids: ids, style: style)
            try commit(edit, operation: "ff_edit_commit")
            return EditReceipt(generation: bridge.generation, ids: ids)

        case .insertImage(let spec):
            let (edit, inserted) = try insertImage(doc: doc, spec: spec)
            try commit(edit, operation: "ff_edit_commit")
            return EditReceipt(generation: bridge.generation, ids: [inserted])

        case .insertEmbedded(let spec):
            let (edit, inserted) = try insertEmbedded(doc: doc, spec: spec)
            try commit(edit, operation: "ff_edit_commit")
            return EditReceipt(generation: bridge.generation, ids: [inserted])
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

    private func measuredRestyle(_ call: () -> Int32) -> Int32 {
        guard let startNs = acceptance.beginMeasurement() else {
            return call()
        }
        let status = call()
        if let endNs = acceptance.timestamp() {
            acceptance.recordRestyle(startNs: startNs, endNs: endNs)
        }
        return status
    }

    private func restyle(
        doc: OpaquePointer,
        ids: [ObjIdRef],
        style: StrokeStylePatch
    ) throws -> OpaquePointer {
        let rawIds = ids.map(FfiMapping.ffObjId)
        var rawStyle = FfStrokeStyle()
        rawStyle.struct_version = 1
        rawStyle.size = style.size
        rawStyle.opacity = style.opacity
        rawStyle.color = style.color
        rawStyle.reserved = 0
        var edit: OpaquePointer?
        switch style.extra {
        case .preserve:
            rawStyle.extra = nil
            rawStyle.extra_len = 0
            let status = measuredRestyle {
                rawIds.withUnsafeBufferPointer { buffer in
                    ff_edit_restyle(
                        doc,
                        buffer.baseAddress,
                        buffer.count,
                        &rawStyle,
                        &edit
                    )
                }
            }
            return try requireEdit(status, edit, operation: "ff_edit_restyle")
        case .clear:
            var sentinel: UInt8 = 0
            let status = measuredRestyle {
                withUnsafePointer(to: &sentinel) { pointer in
                    rawStyle.extra = pointer
                    rawStyle.extra_len = 0
                    return rawIds.withUnsafeBufferPointer { buffer in
                        ff_edit_restyle(
                            doc,
                            buffer.baseAddress,
                            buffer.count,
                            &rawStyle,
                            &edit
                        )
                    }
                }
            }
            return try requireEdit(status, edit, operation: "ff_edit_restyle")
        case .bytes(let data):
            let bytes = [UInt8](data)
            guard bytes.count <= 4096 else {
                throw FastFormError(operation: "ff_edit_restyle", status: FfCode.limitExceeded)
            }
            var sentinel: UInt8 = 0
            let status: Int32
            if bytes.isEmpty {
                status = measuredRestyle {
                    withUnsafePointer(to: &sentinel) { pointer in
                        rawStyle.extra = pointer
                        rawStyle.extra_len = 0
                        return rawIds.withUnsafeBufferPointer { buffer in
                            ff_edit_restyle(
                                doc,
                                buffer.baseAddress,
                                buffer.count,
                                &rawStyle,
                                &edit
                            )
                        }
                    }
                }
            } else {
                status = measuredRestyle {
                    bytes.withUnsafeBufferPointer { extra in
                        rawStyle.extra = extra.baseAddress
                        rawStyle.extra_len = extra.count
                        return rawIds.withUnsafeBufferPointer { buffer in
                            ff_edit_restyle(
                                doc,
                                buffer.baseAddress,
                                buffer.count,
                                &rawStyle,
                                &edit
                            )
                        }
                    }
                }
            }
            return try requireEdit(status, edit, operation: "ff_edit_restyle")
        }
    }

    private func insertImage(
        doc: OpaquePointer,
        spec: ImageInsertSpec
    ) throws -> (OpaquePointer, ObjIdRef) {
        let resource = try resourceBytes(spec.resourceId, operation: "ff_edit_insert_image")
        guard spec.sampling >= 0, spec.sampling <= Int(UInt32.max) else {
            throw FastFormError(
                operation: "ff_edit_insert_image",
                status: FfCode.invalidArgument
            )
        }
        let natural: [UInt32] = [spec.naturalWidth, spec.naturalHeight]
        let frame: [Float] = [spec.frame.x, spec.frame.y, spec.frame.w, spec.frame.h]
        var outID = FfObjId()
        var edit: OpaquePointer?
        let status = resource.withUnsafeBufferPointer { resourceBuffer in
            natural.withUnsafeBufferPointer { naturalBuffer in
                frame.withUnsafeBufferPointer { frameBuffer in
                    ff_edit_insert_image(
                        doc,
                        resourceBuffer.baseAddress,
                        naturalBuffer.baseAddress,
                        frameBuffer.baseAddress,
                        UInt32(spec.sampling),
                        &outID,
                        &edit
                    )
                }
            }
        }
        let handle = try requireEdit(status, edit, operation: "ff_edit_insert_image")
        return (handle, FfiMapping.objIdRef(outID))
    }

    private func insertEmbedded(
        doc: OpaquePointer,
        spec: EmbeddedInsertSpec
    ) throws -> (OpaquePointer, ObjIdRef) {
        guard var rawSpec = FfiMapping.ffEmbeddedInsert(spec) else {
            throw FastFormError(
                operation: "ff_edit_insert_embedded",
                status: FfCode.invalidArgument
            )
        }
        var outID = FfObjId()
        var edit: OpaquePointer?
        let status = ff_edit_insert_embedded(doc, &rawSpec, &outID, &edit)
        let handle = try requireEdit(status, edit, operation: "ff_edit_insert_embedded")
        return (handle, FfiMapping.objIdRef(outID))
    }

    private func resourceBytes(
        _ id: ResourceIdRef,
        operation: String
    ) throws -> [UInt8] {
        guard let bytes = FfiMapping.ffResourceId(id) else {
            throw FastFormError(operation: operation, status: FfCode.invalidArgument)
        }
        return bytes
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
