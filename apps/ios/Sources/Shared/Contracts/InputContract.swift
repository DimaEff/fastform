import Foundation

/// The closed input contract vocabulary (`design/48 §3.10`).
enum InputContract: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case renderInput
    case commandInput
    case toolInput
    case queryInput
    case panelInput
}

/// Marker protocol for a slot input payload; each payload names its exact
/// contract and reports a bounded byte count for host telemetry.
protocol SlotInput: Sendable {
    var inputContract: InputContract { get }
    var byteCount: Int { get }
}

extension SlotInput {
    var byteCount: Int { 0 }
}

/// Rough encoded sizes used for telemetry and input/output caps without
/// encoding JSON on the hot path.
enum SlotPayloadSizing {
    static func text(_ value: String) -> Int { 8 + value.utf8.count }

    static func selection(_ selection: SelectionSummary) -> Int {
        16
            + selection.ids.count * 16
            + (selection.bounds == nil ? 0 : 16)
            + selection.handles.count * 24
            + selection.transform.count * 4
    }

    static func diagnostic(_ diagnostic: SlotDiagnostic?) -> Int {
        diagnostic?.estimatedBytes ?? 0
    }

    static func uiNode(_ node: UiNode) -> Int {
        64 + text(node.id) + uiContent(node.content)
    }

    private static func uiContent(_ content: SlotContent) -> Int {
        switch content {
        case .empty:
            return 8
        case .leaf(let leaf):
            return 64 + leaf.kind.rawValue.utf8.count
        case .stack(_, _, let children):
            return 16 + children.reduce(0) { total, node in total + uiNode(node) }
        case .keyed(let child):
            return 16 + uiNode(child)
        case .list(let items, _):
            return 16 + items.reduce(0) { total, node in total + uiNode(node) }
        case .when(_, let then, let otherwise):
            return 16 + uiNode(then) + (otherwise.map(uiNode) ?? 0)
        case .slot(let name, let child):
            return 16 + text(name.rawValue) + uiNode(child)
        case .pluginPanel(_, let pluginInstance, let panel):
            let childBytes = panel.root.children?.reduce(0) { total, _ in total + 64 } ?? 64
            return 32 + text(pluginInstance) + childBytes
        }
    }
}

// MARK: - Render

/// Input for a render slot: a pure state snapshot, never a domain model.
struct RenderInput: SlotInput, Equatable, Sendable {
    var document: DocumentRef
    var camera: CameraState
    var viewport: RectRef
    var selection: SelectionSummary
    var panels: [PluginInstanceId]

    var inputContract: InputContract { .renderInput }

    var byteCount: Int {
        SlotPayloadSizing.text(document)
            + 24
            + 16
            + SlotPayloadSizing.selection(selection)
            + panels.reduce(0) { $0 + SlotPayloadSizing.text($1) }
    }
}

// MARK: - Command

/// Where a command originated; closed vocabulary, no free-form source.
enum CommandSource: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case toolbar
    case overflow
    case keyboard
    case menu
    case pointer
    case programmatic
}

/// Context attached to a command invocation.
struct CommandContext: Equatable, Hashable, Sendable {
    var source: CommandSource
    var sourceNode: StableID?

    init(source: CommandSource = .toolbar, sourceNode: StableID? = nil) {
        self.source = source
        self.sourceNode = sourceNode
    }
}

/// Input for a command slot; `command` is always resolved through
/// `CommandRouter` before a slot can be invoked.
struct CommandInput: SlotInput, Equatable, Sendable {
    var command: CommandId
    var payload: PayloadRef?
    var selection: SelectionSummary
    var context: CommandContext

    var inputContract: InputContract { .commandInput }

    var byteCount: Int {
        SlotPayloadSizing.text(command.rawValue)
            + (payload.map { SlotPayloadSizing.text($0.id) } ?? 0)
            + SlotPayloadSizing.selection(selection)
            + (context.sourceNode.map(SlotPayloadSizing.text) ?? 0)
            + 24
    }
}

// MARK: - Tool

/// Tool session phases; a tool slot is a canvas session, not a panel.
enum ToolPhase: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case begin
    case update
    case end
    case cancel
    case hover
}

/// Input for a tool slot: the current tool session snapshot.
struct ToolInput: SlotInput, Equatable, Sendable {
    var tool: ToolId
    var phase: ToolPhase
    var samples: [SlotSample]
    var selection: SelectionSummary
    var hits: [ObjIdRef]
    var bounds: RectRef?

    var inputContract: InputContract { .toolInput }

    var byteCount: Int {
        32
            + samples.count * 24
            + SlotPayloadSizing.selection(selection)
            + hits.count * 16
            + (bounds == nil ? 0 : 16)
    }
}

// MARK: - Query

/// Closed query identities answered by presenters/state, not plugins.
enum QueryId: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case selectionCount = "selection.count"
    case historyCanUndo = "history.can_undo"
    case historyCanRedo = "history.can_redo"
    case documentEmpty = "document.empty"
    case documentSaved = "document.saved"
    case recoveryActive = "recovery.active"
    case zoomPercent = "zoom.percent"
    case toolActive = "tool.active"
}

/// One typed query argument; no dictionary payloads.
enum QueryArg: Equatable, Sendable {
    case selection(SelectionSummary)
    case camera(CameraState)
    case tool(ToolId)
    case ids([ObjIdRef])
    case flag(Bool)
}

/// Input for a query slot.
struct QueryInput: SlotInput, Equatable, Sendable {
    var query: QueryId
    var args: [QueryArg]

    var inputContract: InputContract { .queryInput }

    var byteCount: Int {
        SlotPayloadSizing.text(query.rawValue)
            + args.reduce(0) { total, arg in
                switch arg {
                case .selection(let selection): total + SlotPayloadSizing.selection(selection)
                case .camera, .tool, .flag: total + 24
                case .ids(let ids): total + ids.count * 16
                }
            }
    }
}

// MARK: - Panel

/// One declarative panel event: press or change with a typed scalar.
struct PanelEvent: Equatable, Hashable, Sendable {
    enum Kind: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
        case press
        case change
    }

    var nodeId: StableID
    var kind: Kind
    var value: SegmentedValue?

    init(nodeId: StableID, kind: Kind, value: SegmentedValue? = nil) {
        self.nodeId = nodeId
        self.kind = kind
        self.value = value
    }
}

/// Input for a panel slot: the host-issued instance, the current panel and an
/// optional declarative event.
struct PanelInput: SlotInput, Equatable, Sendable {
    var panelInstance: PluginInstanceId
    var panel: PanelNode
    var event: PanelEvent?

    var inputContract: InputContract { .panelInput }

    var byteCount: Int {
        SlotPayloadSizing.text(panelInstance) + 64 + (event == nil ? 0 : 32)
    }
}
