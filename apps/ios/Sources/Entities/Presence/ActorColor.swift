import Foundation

/// Deterministic presence palette index (`design/48 §5`, `§2.15`).
///
/// `actorColor = presence.actor[hash(ActorId) % 8]`. The hash is a fixed
/// SplitMix64 finalizer, so the mapping is stable across launches and
/// platforms; the RGB values live in `UiTokens.Presence.actors`, generated
/// from `contracts/ui/tokens.json` (`presence.actor.0..7`).
enum ActorColor: Int, CaseIterable, Equatable, Hashable, Sendable {
    case actor0 = 0
    case actor1 = 1
    case actor2 = 2
    case actor3 = 3
    case actor4 = 4
    case actor5 = 5
    case actor6 = 6
    case actor7 = 7

    /// Number of tokens in the `presence.actor` palette.
    static let paletteSize = 8

    /// Stable 64-bit hash for `hash(ActorId) % 8`.
    static func hash(_ actor: UInt64) -> UInt64 {
        var value = actor &+ 0x9E37_79B9_7F4A_7C15
        value = (value ^ (value >> 30)) &* 0xBF58_476D_1CE4_E5B9
        value = (value ^ (value >> 27)) &* 0x94D0_49BB_1331_11EB
        return value ^ (value >> 31)
    }

    /// The deterministic actor color token: `presence.actor[hash(ActorId) % 8]`.
    static func forActor(_ actor: UInt64) -> ActorColor {
        let index = Int(hash(actor) % UInt64(paletteSize))
        return ActorColor(rawValue: index) ?? .actor0
    }

    /// Index into `UiTokens.Presence.actors`.
    var paletteIndex: Int { rawValue }

    /// Token key in `contracts/ui/tokens.json` (`presence.actor.N`).
    var tokenKey: String { "presence.actor.\(rawValue)" }
}
