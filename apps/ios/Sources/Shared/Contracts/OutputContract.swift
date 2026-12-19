import Foundation

/// The closed output contract vocabulary (`design/48 §3.10`).
enum OutputContract: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case renderTree
    case commandResult
    case toolResult
    case queryValue
    case panelTree
}

/// Marker protocol for a slot output value; each payload names its exact
/// contract and reports a bounded byte count for output caps and telemetry.
protocol SlotOutputValue: Sendable {
    var outputContract: OutputContract { get }
    var byteCount: Int { get }
}

extension SlotOutputValue {
    var byteCount: Int { 0 }
}

// MARK: - Render

/// Output for a render slot: a pure `UiNode` descriptor tree.
struct RenderOutput: SlotOutputValue, Equatable, Sendable {
    var tree: UiNode

    var outputContract: OutputContract { .renderTree }
    var byteCount: Int { SlotPayloadSizing.uiNode(tree) }
}

// MARK: - Command

/// Output for a command slot.
struct CommandOutput: SlotOutputValue, Equatable, Sendable {
    var accepted: Bool
    var diagnostic: SlotDiagnostic?

    var outputContract: OutputContract { .commandResult }
    var byteCount: Int { 16 + SlotPayloadSizing.diagnostic(diagnostic) }
}

// MARK: - Tool

/// Bounded preview returned by a tool session; no document mutation.
enum ToolPreview: Equatable, Sendable {
    case path([SlotSample])
    case highlight([ObjIdRef])

    var byteCount: Int {
        switch self {
        case .path(let samples): return samples.count * 24
        case .highlight(let ids): return ids.count * 16
        }
    }
}

/// Output for a tool slot.
struct ToolOutput: SlotOutputValue, Equatable, Sendable {
    var preview: ToolPreview?
    var selection: SelectionSummary?

    var outputContract: OutputContract { .toolResult }
    var byteCount: Int {
        16 + (preview?.byteCount ?? 0)
            + (selection.map(SlotPayloadSizing.selection) ?? 0)
    }
}

// MARK: - Query

/// Closed query result values.
enum QueryValue: Equatable, Sendable {
    case bool(Bool)
    case count(Int)
    case number(Double)
    case text(String)
    case ids([ObjIdRef])
    case none

    var byteCount: Int {
        switch self {
        case .bool, .count, .none: return 16
        case .number: return 24
        case .text(let value): return SlotPayloadSizing.text(value)
        case .ids(let ids): return 16 + ids.count * 16
        }
    }
}

/// Output for a query slot.
struct QueryOutput: SlotOutputValue, Equatable, Sendable {
    var value: QueryValue

    var outputContract: OutputContract { .queryValue }
    var byteCount: Int { 16 + value.byteCount }
}

// MARK: - Panel

/// Output for a panel slot: a declarative panel, an optional event/action and
/// an optional diagnostic.
struct PanelOutput: SlotOutputValue, Equatable, Sendable {
    var panel: PanelNode
    var action: PanelEvent?
    var diagnostic: SlotDiagnostic?

    var outputContract: OutputContract { .panelTree }
    var byteCount: Int {
        64 + (action == nil ? 0 : 32)
            + SlotPayloadSizing.diagnostic(diagnostic)
            + (panel.root.children?.count ?? 0) * 64
    }
}
