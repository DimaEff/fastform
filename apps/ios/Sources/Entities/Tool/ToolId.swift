import Foundation

/// Palette metadata for the closed `ToolId` contract (`design/48 §2.3`,
/// `§2.5`).
///
/// `ToolId` itself is owned by `Shared/Contracts/DTOs.swift`; this file only
/// extends it so there is no second tool identity.
extension ToolId {
    /// The four tools of the floating capsule, left to right.
    static let paletteOrder: [ToolId] = [.brush, .eraser, .select, .insert]

    /// Localized label key carried by the palette control and active label.
    var labelKey: I18nKey {
        switch self {
        case .brush: "tool.brush"
        case .eraser: "tool.eraser"
        case .select: "tool.select"
        case .insert: "tool.insert"
        }
    }

    /// Closed symbol id (no free-form icon strings in descriptors).
    var iconId: IconId {
        switch self {
        case .brush: "icon.brush"
        case .eraser: "icon.eraser"
        case .select: "icon.select"
        case .insert: "icon.insert"
        }
    }

    /// The single built-in host command selecting this tool.
    var command: CommandId {
        switch self {
        case .brush: .toolBrush
        case .eraser: .toolEraser
        case .select: .toolSelect
        case .insert: .toolInsert
        }
    }

    /// Resolves one of the closed tool-selection commands back to its tool.
    init?(command: CommandId) {
        switch command {
        case .toolBrush: self = .brush
        case .toolEraser: self = .eraser
        case .toolSelect: self = .select
        case .toolInsert: self = .insert
        default: return nil
        }
    }
}
