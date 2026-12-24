import Foundation

/// Production `DocumentResourceAdding` over `ff_resource_add_*`
/// (`design/50 §8.2`, `§8.4`).
///
/// Runs on the owner thread: `begin` reserves exactly `expectedSize`,
/// `write` streams chunks of at most 64 KiB, and `finish` hashes once and
/// returns the 32-byte content address. `abort` frees the writer without
/// adding a resource.
final class ResourceAddAdapter: DocumentResourceAdding {
    private static let chunkBytes = 64 * 1024

    private let bridge: FastForm
    private let acceptance: AcceptanceHarness

    init(bridge: FastForm, acceptance: AcceptanceHarness = .inactive) {
        self.bridge = bridge
        self.acceptance = acceptance
    }

    @MainActor
    func addResource(
        mediaType: String,
        data: Data,
        expectedSize: Int
    ) async throws -> ResourceIdRef {
        guard let doc = bridge.doc else {
            throw FastFormError(operation: "ff_resource_add_begin", status: FfCode.poisoned)
        }
        guard expectedSize > 0 else {
            throw FastFormError(
                operation: "ff_resource_add_begin",
                status: FfCode.invalidArgument
            )
        }
        let mediaBytes = Array(mediaType.utf8)
        var writer: OpaquePointer?
        let beginStatus = mediaBytes.withUnsafeBufferPointer { buffer in
            ff_resource_add_begin(
                doc,
                buffer.baseAddress,
                buffer.count,
                UInt64(expectedSize),
                &writer
            )
        }
        guard beginStatus == FfCode.ok, let writer else {
            throw FastFormError(operation: "ff_resource_add_begin", status: beginStatus)
        }

        var consumed = false
        do {
            try data.withUnsafeBytes { raw in
                let base = raw.bindMemory(to: UInt8.self).baseAddress
                var offset = 0
                while offset < data.count {
                    let length = min(Self.chunkBytes, data.count - offset)
                    let pointer = base?.advanced(by: offset)
                    let status = ff_resource_add_write(writer, pointer, length)
                    guard status == FfCode.ok else {
                        throw FastFormError(operation: "ff_resource_add_write", status: status)
                    }
                    offset += length
                }
            }
            var id = [UInt8](repeating: 0, count: 32)
            let startNs = acceptance.beginMeasurement()
            let finishStatus = id.withUnsafeMutableBufferPointer { buffer in
                ff_resource_add_finish(writer, buffer.baseAddress)
            }
            if let startNs, let endNs = acceptance.timestamp() {
                acceptance.recordImportFinish(startNs: startNs, endNs: endNs)
            }
            consumed = true
            guard finishStatus == FfCode.ok else {
                throw FastFormError(operation: "ff_resource_add_finish", status: finishStatus)
            }
            return ResourceIdRef(bytes: id)
        } catch {
            if !consumed {
                ff_resource_add_abort(writer)
            }
            throw error
        }
    }
}
