/// Focus-order resolution failures: duplicate node identities or two nodes
/// claiming the same explicit `focusOrder`.
enum FocusOrderError: Error, Equatable, CustomStringConvertible {
    case duplicateNodeID(StableID)
    case duplicateFocusOrder(Int)

    var description: String {
        switch self {
        case .duplicateNodeID(let id):
            "duplicate UiNode id `\(id)`"
        case .duplicateFocusOrder(let order):
            "duplicate focusOrder `\(order)`"
        }
    }
}

/// The effective VoiceOver focus order of a `UiNode` tree: nodes with an
/// explicit `focusOrder` come first in ascending order, then the remaining
/// nodes in tree order (`nil` = tree order).
struct FocusOrder: Equatable, Sendable {
    var nodeIDs: [StableID]

    init(nodeIDs: [StableID]) {
        self.nodeIDs = nodeIDs
    }

    /// Resolves the focus order, rejecting duplicate node ids and duplicate
    /// explicit focus orders.
    static func resolve(_ root: UiNode) throws -> FocusOrder {
        var entries: [(id: StableID, order: Int?)] = []
        var seenIDs: Set<StableID> = []
        try collect(root, entries: &entries, seenIDs: &seenIDs)

        var explicit: [(id: StableID, order: Int)] = []
        var implied: [StableID] = []
        var seenOrders: Set<Int> = []
        for entry in entries {
            if let order = entry.order {
                guard seenOrders.insert(order).inserted else {
                    throw FocusOrderError.duplicateFocusOrder(order)
                }
                explicit.append((id: entry.id, order: order))
            } else {
                implied.append(entry.id)
            }
        }
        explicit.sort { $0.order < $1.order }
        return FocusOrder(nodeIDs: explicit.map(\.id) + implied)
    }

    private static func collect(
        _ node: UiNode,
        entries: inout [(id: StableID, order: Int?)],
        seenIDs: inout Set<StableID>
    ) throws {
        guard seenIDs.insert(node.id).inserted else {
            throw FocusOrderError.duplicateNodeID(node.id)
        }
        entries.append((node.id, node.focusOrder))
        switch node.content {
        case .empty, .leaf, .pluginPanel:
            break
        case .stack(_, _, let children):
            for child in children {
                try collect(child, entries: &entries, seenIDs: &seenIDs)
            }
        case .keyed(let child):
            try collect(child, entries: &entries, seenIDs: &seenIDs)
        case .list(let items, _):
            for item in items {
                try collect(item, entries: &entries, seenIDs: &seenIDs)
            }
        case .when(_, let then, let otherwise):
            try collect(then, entries: &entries, seenIDs: &seenIDs)
            if let otherwise {
                try collect(otherwise, entries: &entries, seenIDs: &seenIDs)
            }
        case .slot(_, let child):
            try collect(child, entries: &entries, seenIDs: &seenIDs)
        }
    }
}
