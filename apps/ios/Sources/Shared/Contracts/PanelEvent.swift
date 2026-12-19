import Foundation

/// One declarative panel event: press or change with a typed scalar
/// (`design/48 §3.7`, `§3.9`, `§3.10`).
///
/// Events are data envelopes, not callbacks: the host pairs `node_id` with
/// the panel instance and applies the change through the typed builder.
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
