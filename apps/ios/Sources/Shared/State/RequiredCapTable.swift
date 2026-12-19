import Foundation

/// Closed capability needs from the `requiredCap` table (`design/48 §3.10`).
enum CapabilityNeed: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case documentWrite = "document.write"
    case documentReadSelection = "document.read = selection"
    case hostUi = "host.ui"
    case storageOwn = "storage.own"
    case uiPanel = "ui.panel"
}

/// The requirement for one `(SlotId, SlotKind, EffectKind)` triple.
enum CapabilityRequirement: Equatable, Sendable {
    /// Denied outright, regardless of token.
    case denied
    /// Allowed when the need is granted (or nil) and not host-only for a plugin.
    case allowed(need: CapabilityNeed?, hostOnly: Bool)

    var isDenied: Bool {
        if case .denied = self { return true }
        return false
    }

    var need: CapabilityNeed? {
        if case .allowed(let need, _) = self { return need }
        return nil
    }

    var isHostOnly: Bool {
        if case .allowed(_, let hostOnly) = self { return hostOnly }
        return false
    }
}

/// Host-owned capability grants bound to `(slot, generation)` tokens.
///
/// Tokens are not serializable authority: the authority table is the source
/// of truth, and revoking a slot bumps its generation so every old token is
/// dead on every subsequent invoke.
final class CapabilityAuthority {
    private var currentGeneration: [UInt32: UInt32] = [:]
    private var grants: [CapabilityToken: Set<CapabilityNeed>] = [:]
    private var nextSlot: UInt32 = 1

    init() {}

    func issue(needs: Set<CapabilityNeed> = [], slot: UInt32? = nil) -> CapabilityToken {
        let slotIndex = slot ?? allocateSlot()
        let generation = currentGeneration[slotIndex, default: 1]
        currentGeneration[slotIndex] = generation
        let token = CapabilityToken(slot: slotIndex, generation: generation)
        grants[token] = needs
        return token
    }

    /// Installs an exact token state, used by fixtures and tests.
    func install(token: CapabilityToken, needs: Set<CapabilityNeed>, valid: Bool = true) {
        let generation = valid ? token.generation : token.generation + 1
        currentGeneration[token.slot] = generation
        grants[token] = needs
    }

    func revoke(_ token: CapabilityToken) {
        currentGeneration[token.slot] = token.generation + 1
        grants = grants.filter { $0.key.slot != token.slot }
    }

    func revoke(slot: UInt32) {
        let current = currentGeneration[slot, default: 1]
        currentGeneration[slot] = current + 1
        grants = grants.filter { $0.key.slot != slot }
    }

    func isValid(_ token: CapabilityToken) -> Bool {
        currentGeneration[token.slot] == token.generation && grants[token] != nil
    }

    func check(_ token: CapabilityToken, _ need: CapabilityNeed) -> Bool {
        isValid(token) && (grants[token]?.contains(need) ?? false)
    }

    private func allocateSlot() -> UInt32 {
        defer { nextSlot &+= 1 }
        return nextSlot
    }
}

extension CapabilityToken {
    /// `CapabilityToken.check(need)` against the host authority table.
    func check(_ need: CapabilityNeed, in authority: CapabilityAuthority) -> Bool {
        authority.check(self, need)
    }
}

/// The closed `requiredCap(slot, kind, effect)` table (`design/48 §3.10`).
struct RequiredCapTable: Equatable, Sendable {
    func requiredCap(
        slot: SlotId?,
        kind: SlotKind,
        effect: EffectKind
    ) -> CapabilityRequirement {
        guard kind.accepts(slot: slot) else {
            return .denied
        }
        switch kind {
        case .render, .query:
            return .denied
        case .panel:
            switch effect {
            case .requestRender:
                return .allowed(need: .uiPanel, hostOnly: false)
            default:
                return .denied
            }
        case .command:
            switch effect {
            case .applyEdit:
                return .allowed(need: .documentWrite, hostOnly: false)
            case .select:
                return .allowed(need: .documentReadSelection, hostOnly: false)
            case .setCamera, .openDialog, .focus, .haptic, .announce:
                return .allowed(need: .hostUi, hostOnly: true)
            case .persistPreference:
                return .allowed(need: .storageOwn, hostOnly: false)
            case .requestRender:
                return .allowed(need: nil, hostOnly: false)
            case .beginTool, .commitTool, .cancelTool:
                return .denied
            }
        case .tool:
            switch effect {
            case .applyEdit, .beginTool, .commitTool, .cancelTool:
                return .allowed(need: .documentWrite, hostOnly: true)
            case .select:
                return .allowed(need: .documentReadSelection, hostOnly: true)
            case .haptic:
                return .allowed(need: .hostUi, hostOnly: true)
            case .requestRender:
                return .allowed(need: nil, hostOnly: true)
            case .setCamera, .openDialog, .focus, .announce, .persistPreference:
                return .denied
            }
        }
    }

    func allowedEffectMaximum(
        slot: SlotId?,
        kind: SlotKind,
        origin: SlotOrigin
    ) -> Set<EffectKind> {
        var maximum = Set<EffectKind>()
        for effect in EffectKind.allCases {
            let requirement = requiredCap(slot: slot, kind: kind, effect: effect)
            switch requirement {
            case .denied:
                continue
            case .allowed(_, let hostOnly):
                if !origin.isHost && hostOnly { continue }
                maximum.insert(effect)
            }
        }
        return maximum
    }

    func validateAllowedEffects(
        _ allowed: Set<EffectKind>,
        slot: SlotId?,
        kind: SlotKind,
        origin: SlotOrigin
    ) -> Bool {
        allowed.isSubset(of: allowedEffectMaximum(slot: slot, kind: kind, origin: origin))
    }

    func authorize(
        _ effect: Effect,
        allowedEffects: Set<EffectKind>,
        slot: SlotId?,
        kind: SlotKind,
        origin: SlotOrigin,
        authority: CapabilityAuthority
    ) -> SlotError? {
        let requirement = requiredCap(slot: slot, kind: kind, effect: effect.kind)
        switch requirement {
        case .denied:
            return .denied
        case .allowed(let need, let hostOnly):
            switch origin {
            case .host:
                break
            case .plugin(let pluginId, _, let token):
                if let token, !authority.isValid(token) {
                    return .denied
                }
                if hostOnly {
                    return .denied
                }
                if let need {
                    guard let token else { return .denied }
                    guard token.check(need, in: authority) else { return .denied }
                }
                if case .persistPreference(let key, _) = effect {
                    guard let namespace = key.pluginNamespace, namespace == pluginId else {
                        return .denied
                    }
                }
            }
            if !allowedEffects.contains(effect.kind) {
                return .invalidEffect
            }
            return nil
        }
    }
}
