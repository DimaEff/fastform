import Foundation

/// The closed effect vocabulary (`design/48 §3.10`); `EffectKind` has no case
/// for host commands (`undo`, `save`, `open`, `export`) because host commands
/// bypass `SlotRuntime` and are not effects.
enum EffectKind: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case applyEdit
    case beginTool
    case commitTool
    case cancelTool
    case select
    case setCamera
    case openDialog
    case focus
    case haptic
    case announce
    case persistPreference
    case requestRender
}
