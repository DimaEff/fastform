import Foundation

extension FastForm {
    /// Reads the host-side replica identity/counters from `ff_doc_replica`
    /// (`design/48 §1.10`). The host writes them to `replica.json`.
    func replicaValue() throws -> FfReplica {
        guard let doc else {
            throw FastFormError(operation: "ff_doc_replica", status: FfCode.poisoned)
        }
        var value = FfReplica()
        let status = ff_doc_replica(doc, &value)
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_doc_replica", status: status)
        }
        return value
    }

    /// Opens a `.fastform` container through `ff_doc_create_ex` with an
    /// optional replica sidecar (`design/48 §2.13`, `design/49 §7`).
    ///
    /// `documentId` is the host-side library identity keying the copy,
    /// thumbnail and cursor, not a mutation of the container.
    static func open(
        bytes: [UInt8],
        replica: FfReplica?,
        documentId: UUID
    ) throws -> FastForm {
        var pointer: OpaquePointer?
        let status: Int32
        if var sidecar = replica {
            status = bytes.withUnsafeBufferPointer { buffer in
                ff_doc_create_ex(buffer.baseAddress, buffer.count, &sidecar, &pointer)
            }
        } else {
            status = bytes.withUnsafeBufferPointer { buffer in
                ff_doc_create_ex(buffer.baseAddress, buffer.count, nil, &pointer)
            }
        }
        guard status == FfCode.ok, let pointer else {
            throw FastFormError(operation: "ff_doc_create_ex", status: status)
        }
        return FastForm(adopting: pointer, documentID: documentId.uuidString)
    }

    /// Duplicates the document through `ff_doc_clone` under a new
    /// `DocumentId` and a fresh replica (`design/48 §1.10`, `§2.6`).
    ///
    /// The source handle is unchanged. The clone keeps objects/resources and
    /// starts with empty history.
    func clone(newDocumentId: UUID) throws -> FastForm {
        guard let doc else {
            throw FastFormError(operation: "ff_doc_clone", status: FfCode.poisoned)
        }
        var newId = withUnsafeBytes(of: newDocumentId.uuid) { Array($0) }
        precondition(newId.count == 16)
        var pointer: OpaquePointer?
        let status = newId.withUnsafeMutableBufferPointer { buffer in
            ff_doc_clone(doc, buffer.baseAddress, &pointer)
        }
        guard status == FfCode.ok, let pointer else {
            throw FastFormError(operation: "ff_doc_clone", status: status)
        }
        return FastForm(adopting: pointer, documentID: newDocumentId.uuidString)
    }
}
