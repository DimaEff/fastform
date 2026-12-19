import Foundation

/// Type-erased slot handler stored in a contribution reference.
struct AnySlotHandler: @unchecked Sendable {
    let handlerId: String
    private let call: (Any) -> Result<Any, SlotError>

    init<H: SlotHandler>(_ handler: H, handlerId: String = "slot-handler") {
        self.handlerId = handlerId
        call = { any in
            guard let input = any as? H.I else { return .failure(.invalidInput) }
            switch handler.handle(input) {
            case .success(let output): return .success(output)
            case .failure(let error): return .failure(error)
            }
        }
    }

    func invoke<I: SlotInput, O: SlotOutputValue>(_ input: I, as type: O.Type = O.self) -> Result<SlotOutput<O>, SlotError> {
        switch call(input) {
        case .success(let any):
            guard let output = any as? SlotOutput<O> else { return .failure(.invalidOutput) }
            return .success(output)
        case .failure(let error):
            return .failure(error)
        }
    }
}

/// One slot handler contributed in the plugin's own slot namespace.
struct SlotHandlerRef: @unchecked Sendable {
    var slot: SlotId
    var namespace: SlotNamespace
    var handler: AnySlotHandler

    init<H: SlotHandler>(
        slot: SlotId,
        namespace: SlotNamespace,
        handler: H,
        handlerId: String = "slot-handler"
    ) {
        self.slot = slot
        self.namespace = namespace
        self.handler = AnySlotHandler(handler, handlerId: handlerId)
    }

    init(slot: SlotId, namespace: SlotNamespace, handler: AnySlotHandler) {
        self.slot = slot
        self.namespace = namespace
        self.handler = handler
    }

    var handlerId: String { handler.handlerId }
}

/// One plugin command contribution (`CommandSource`, `CommandId`).
struct CommandContribution: Equatable, Hashable, Sendable {
    var command: CommandId
    var source: CommandSource

    init(command: CommandId, source: CommandSource = .programmatic) {
        self.command = command
        self.source = source
    }
}

/// Namespaced plugin data contribution (bounded bytes).
struct DataContribution: Equatable, Hashable, Sendable {
    static let maxBytes = 1_048_576

    var key: String
    var bytes: [UInt8]

    init(key: String, bytes: [UInt8] = []) {
        self.key = key
        self.bytes = bytes
    }

    var isValid: Bool {
        !key.isEmpty && key.count <= 128 && bytes.count <= Self.maxBytes
    }
}

/// Typed contributions returned by `Plugin.register` (`design/48 §4.8`).
struct PluginContributions: Sendable {
    var slotHandlers: [SlotHandlerRef]
    var objectViews: [ObjectView]
    var objectTypes: [ObjTypeDesc]
    var commands: [CommandContribution]
    var data: [DataContribution]
    var disposer: Disposer

    init(
        slotHandlers: [SlotHandlerRef] = [],
        objectViews: [ObjectView] = [],
        objectTypes: [ObjTypeDesc] = [],
        commands: [CommandContribution] = [],
        data: [DataContribution] = [],
        disposer: Disposer = .missing
    ) {
        self.slotHandlers = slotHandlers
        self.objectViews = objectViews
        self.objectTypes = objectTypes
        self.commands = commands
        self.data = data
        self.disposer = disposer
    }
}
