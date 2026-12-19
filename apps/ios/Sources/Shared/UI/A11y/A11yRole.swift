/// Closed accessibility roles from `ui-node.schema.json#/$defs/A11yNode`.
enum A11yRole: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case button
    case image
    case staticText
    case adjustable
    case header
    case link
    case list
    case grid
    case textField
    case switchButton
    case slider
    case none
}

/// Closed accessibility traits from `ui-node.schema.json#/$defs/A11yNode`.
enum A11yTrait: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case button
    case header
    case image
    case selected
    case adjustable
    case summaryElement
    case updatesFrequently
    case searchField
}
