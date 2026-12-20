import Foundation

/// One typed scalar value carried by interactive controls and restyle drafts
/// (`design/50 §10.1`). Neutral Contracts DTO; never an FFI type.
enum ControlValue: Equatable, Codable, Sendable {
    case string(String)
    case number(Double)
    case integer(Int)
    case bool(Bool)
}
