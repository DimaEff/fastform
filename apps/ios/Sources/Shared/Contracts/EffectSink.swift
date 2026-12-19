import Foundation

/// A T0 typed edit proposal before the host assigns identity/order/time.
///
/// It deliberately carries no `id`, `tx` or `lamport` field: the host turns
/// the proposal into its canonical change set and is the only producer of
/// those fields. The sink call itself never mutates the document.
struct ChangeSetProposal: Equatable, Sendable {
    static let maxIntents = 4096

    var intents: [EditIntent]

    init(intents: [EditIntent]) {
        self.intents = intents
    }

    var isEmpty: Bool { intents.isEmpty }
    var isValid: Bool { !intents.isEmpty && intents.count <= Self.maxIntents }
}

/// Host-resolved canonical edit batch; identity, transaction and lamport
/// fields are assigned by the host, never supplied by the plugin.
struct ResolvedEditBatch: Equatable, Sendable {
    var id: ObjIdRef
    var transaction: UInt64
    var lamport: UInt64
    var intents: [EditIntent]
    var pluginId: PluginId
    var canonical: Bool
}

/// A declarative panel request made through the sink.
struct PanelEffectRequest: Equatable, Sendable {
    var panelInstance: PluginInstanceId
    var event: PanelEvent?
    var panel: PanelNode?

    init(panelInstance: PluginInstanceId, event: PanelEvent? = nil, panel: PanelNode? = nil) {
        self.panelInstance = panelInstance
        self.event = event
        self.panel = panel
    }
}

/// Host-internal T0 escape hatch request; never a manifest/API field.
struct EscapeHatchRequest: Equatable, Sendable {
    var reason: String

    init(reason: String) {
        self.reason = reason
    }
}

/// What the host accepted from one sink call.
enum EffectSinkReceipt: Equatable, Sendable {
    case editQueued(EditIntent)
    case proposalResolved(ResolvedEditBatch)
    case commandQueued(CommandId)
    case panelQueued(PanelEffectRequest)
    case escapeHatchGranted(String)
}

/// Host side behind `EffectSink`; implemented only in `Shared/State`.
protocol EffectSinkBackend: AnyObject {
    func requestEdit(_ intent: EditIntent) -> Result<EffectSinkReceipt, SlotError>
    func requestChangeSet(_ proposal: ChangeSetProposal) -> Result<EffectSinkReceipt, SlotError>
    func requestCommand(_ command: CommandId, payload: PayloadRef?) -> Result<EffectSinkReceipt, SlotError>
    func requestPanel(_ request: PanelEffectRequest) -> Result<EffectSinkReceipt, SlotError>
    func requestDiagnostic(_ diagnostic: SlotDiagnostic) -> Result<SlotDiagnostic, SlotError>
    func requestEscapeHatch(_ request: EscapeHatchRequest) -> Result<EffectSinkReceipt, SlotError>
}

/// The only mutation-request surface a plugin receives (`design/48 §4.8`).
///
/// Every call is authorized against the plugin's tier and capability token by
/// the host backend. The sink returns a receipt; it never mutates the
/// document itself.
struct EffectSink: @unchecked Sendable {
    private let backend: EffectSinkBackend

    init(backend: EffectSinkBackend) {
        self.backend = backend
    }

    func requestEdit(_ intent: EditIntent) -> Result<EffectSinkReceipt, SlotError> {
        backend.requestEdit(intent)
    }

    /// T0-only host-built change-set request.
    func requestChangeSet(_ proposal: ChangeSetProposal) -> Result<EffectSinkReceipt, SlotError> {
        backend.requestChangeSet(proposal)
    }

    func command(_ command: CommandId, payload: PayloadRef? = nil) -> Result<EffectSinkReceipt, SlotError> {
        backend.requestCommand(command, payload: payload)
    }

    func panel(_ request: PanelEffectRequest) -> Result<EffectSinkReceipt, SlotError> {
        backend.requestPanel(request)
    }

    func diagnostic(_ diagnostic: SlotDiagnostic) -> Result<SlotDiagnostic, SlotError> {
        backend.requestDiagnostic(diagnostic)
    }

    /// Host-internal compile-time escape hatch; external tiers get `Denied`.
    func hostInternalEscapeHatch(_ request: EscapeHatchRequest) -> Result<EffectSinkReceipt, SlotError> {
        backend.requestEscapeHatch(request)
    }
}
