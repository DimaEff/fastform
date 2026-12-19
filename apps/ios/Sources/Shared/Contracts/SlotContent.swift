/// Stack axis of a `SlotContent.stack`.
enum Axis: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case vertical
    case horizontal
}

/// Closed slot content vocabulary (`design/48 §3.3`). None of the cases carry
/// a second node identity; every node identity comes from `UiNode.id`.
indirect enum SlotContent: Equatable, Hashable, Sendable {
    case empty
    case leaf(Leaf)
    case stack(axis: Axis, gap: SpaceToken, children: [UiNode])
    case keyed(child: UiNode)
    case list(items: [UiNode], itemKey: ItemIDRef)
    case when(predicate: PredicateId, then: UiNode, else: UiNode?)
    case slot(name: SlotId, child: UiNode)
    case pluginPanel(zone: PanelZone, pluginInstance: PluginInstanceId, panel: PanelNode)
}

extension SlotContent: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        let type = try container.decode(String.self, forKey: "type")
        switch type {
        case "empty":
            try decoder.rejectUnknownKeys(allowed: ["type"])
            self = .empty
        case "leaf":
            try decoder.rejectUnknownKeys(allowed: ["type", "leaf"])
            self = .leaf(try container.decode(Leaf.self, forKey: "leaf"))
        case "stack":
            try decoder.rejectUnknownKeys(allowed: ["type", "axis", "gap", "children"])
            self = .stack(
                axis: try container.decode(Axis.self, forKey: "axis"),
                gap: try container.decode(SpaceToken.self, forKey: "gap"),
                children: try container.decode([UiNode].self, forKey: "children")
            )
        case "keyed":
            try decoder.rejectUnknownKeys(allowed: ["type", "child"])
            self = .keyed(child: try container.decode(UiNode.self, forKey: "child"))
        case "list":
            try decoder.rejectUnknownKeys(allowed: ["type", "items", "itemKey"])
            self = .list(
                items: try container.decode([UiNode].self, forKey: "items"),
                itemKey: try container.decode(String.self, forKey: "itemKey")
            )
        case "when":
            try decoder.rejectUnknownKeys(allowed: ["type", "predicate", "then", "else"])
            self = .when(
                predicate: try container.decode(PredicateId.self, forKey: "predicate"),
                then: try container.decode(UiNode.self, forKey: "then"),
                else: try container.decodeIfPresent(UiNode.self, forKey: "else")
            )
        case "slot":
            try decoder.rejectUnknownKeys(allowed: ["type", "name", "child"])
            self = .slot(
                name: try container.decode(SlotId.self, forKey: "name"),
                child: try container.decode(UiNode.self, forKey: "child")
            )
        case "pluginPanel":
            try decoder.rejectUnknownKeys(allowed: ["type", "zone", "pluginInstance", "panel"])
            self = .pluginPanel(
                zone: try container.decode(PanelZone.self, forKey: "zone"),
                pluginInstance: try container.decode(String.self, forKey: "pluginInstance"),
                panel: try container.decode(PanelNode.self, forKey: "panel")
            )
        default:
            throw DecodingError.dataCorruptedError(
                forKey: DynamicCodingKey(stringValue: "type"),
                in: container,
                debugDescription: "unknown SlotContent type `\(type)`"
            )
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        switch self {
        case .empty:
            try container.encode("empty", forKey: "type")
        case .leaf(let leaf):
            try container.encode("leaf", forKey: "type")
            try container.encode(leaf, forKey: "leaf")
        case .stack(let axis, let gap, let children):
            try container.encode("stack", forKey: "type")
            try container.encode(axis, forKey: "axis")
            try container.encode(gap, forKey: "gap")
            try container.encode(children, forKey: "children")
        case .keyed(let child):
            try container.encode("keyed", forKey: "type")
            try container.encode(child, forKey: "child")
        case .list(let items, let itemKey):
            try container.encode("list", forKey: "type")
            try container.encode(items, forKey: "items")
            try container.encode(itemKey, forKey: "itemKey")
        case .when(let predicate, let then, let otherwise):
            try container.encode("when", forKey: "type")
            try container.encode(predicate, forKey: "predicate")
            try container.encode(then, forKey: "then")
            try container.encodeIfPresent(otherwise, forKey: "else")
        case .slot(let name, let child):
            try container.encode("slot", forKey: "type")
            try container.encode(name, forKey: "name")
            try container.encode(child, forKey: "child")
        case .pluginPanel(let zone, let pluginInstance, let panel):
            try container.encode("pluginPanel", forKey: "type")
            try container.encode(zone, forKey: "zone")
            try container.encode(pluginInstance, forKey: "pluginInstance")
            try container.encode(panel, forKey: "panel")
        }
    }
}
