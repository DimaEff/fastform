import Foundation

/// Frozen numeric status codes used by document open/save (`design/45 §11.2`).
enum FfDocumentStatusCode {
    static let limitExceeded: Int32 = 4
    static let malformed: Int32 = 10
    static let formatTooNew: Int32 = 12
}

extension FastForm {
    /// Saves the document through `ff_doc_save`'s size-query/retry contract
    /// (`design/48 §1.3`, `§2.13`). Runs on the owner thread.
    func saveDocument() throws -> [UInt8] {
        guard let doc else {
            throw FastFormError(operation: "ff_doc_save", status: FfCode.poisoned)
        }
        var written = 0
        let query = ff_doc_save(doc, nil, 0, &written)
        if query != FfCode.bufferFull {
            try Self.require(query, "ff_doc_save(size)")
        }
        guard written > 0 else { return [] }
        var buffer = [UInt8](repeating: 0, count: written)
        var output = 0
        let status = buffer.withUnsafeMutableBufferPointer { bytes in
            ff_doc_save(doc, bytes.baseAddress, bytes.count, &output)
        }
        try Self.require(status, "ff_doc_save")
        return Array(buffer.prefix(output))
    }

    /// The neutral `HistoryState` snapshot from `ff_doc_history`
    /// (`design/48 §2.12`, `§1.3`).
    func historyState() throws -> HistoryState {
        let snapshot = try historyView()
        return HistoryState(
            canUndo: snapshot.canUndo,
            canRedo: snapshot.canRedo,
            undoDepth: snapshot.undoDepth,
            redoDepth: snapshot.redoDepth,
            generation: snapshot.generation
        )
    }
}
