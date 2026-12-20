import Foundation

/// Production `DocumentResourceAdding` over `ff_resource_add_*`
/// (`design/50 §8.2`, `§8.4`).
///
/// Stub for the Task 5 red commit; the state-machine implementation lands in
/// the feature commit.
final class ResourceAddAdapter: DocumentResourceAdding {
    private let bridge: FastForm

    init(bridge: FastForm) {
        self.bridge = bridge
    }

    func addResource(
        mediaType: String,
        data: Data,
        expectedSize: Int
    ) async throws -> ResourceIdRef {
        _ = bridge
        throw FastFormError(operation: "ff_resource_add_begin", status: FfCode.unsupported)
    }
}
