/// The document save lifecycle (`design/48 §2.13`). Not an undo or export
/// state: the save HUD shows a static state, never an animated promise.
enum SaveState: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case clean
    case dirty
    case saving
    case failed
}
