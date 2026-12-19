import Foundation

/// Input of one object-content render (`ObjectView`).
struct ObjectRenderInput: SlotInput, Equatable, Sendable {
    var typeId: PluginTypeId
    var width: Float
    var height: Float
    var payloadBytes: Int

    init(typeId: PluginTypeId, width: Float = 0, height: Float = 0, payloadBytes: Int = 0) {
        self.typeId = typeId
        self.width = width
        self.height = height
        self.payloadBytes = payloadBytes
    }

    var inputContract: InputContract { .renderInput }
    var byteCount: Int { 32 + max(0, payloadBytes) }
}

/// A plugin object-content view, restricted to the plugin's own `typeId`.
///
/// The host mounts it only in the host-owned `object-content` subtree, never
/// as a `slot`; output is checked against the restricted vocabulary.
struct ObjectView: @unchecked Sendable {
    var typeId: PluginTypeId
    var render: (ObjectRenderInput) -> Result<ObjectViewOutput, SlotError>

    init(typeId: PluginTypeId, render: @escaping (ObjectRenderInput) -> Result<ObjectViewOutput, SlotError>) {
        self.typeId = typeId
        self.render = render
    }

    func handle(_ input: ObjectRenderInput) -> Result<ObjectViewOutput, SlotError> {
        render(input)
    }
}
