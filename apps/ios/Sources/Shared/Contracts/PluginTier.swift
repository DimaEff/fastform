import Foundation

/// Host-verified plugin tier (`design/48 §4.8`).
///
/// T0 is bundled/signed/native and may request a host change proposal; T1 and
/// T3 are sandboxed (T1 WASM, T3 dev without system chrome) and may only
/// `requestEdit`/commands; T2 is data-only and implements no code/plugin.
enum PluginTier: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case t0Builtin
    case t1Sandboxed
    case t2Data
    case t3Dev

    var isTrustedBuiltin: Bool { self == .t0Builtin }

    /// T2 is data-only and never implements `Plugin`/`SlotHandler`.
    var implementsPlugin: Bool { self != .t2Data }
    var allowsSlotHandlers: Bool { self != .t2Data }
    var issuesCapabilityToken: Bool { self == .t1Sandboxed || self == .t3Dev }

    /// Only T0 may request a host-built change set; T1/T3 request an edit.
    var allowsRequestChangeSet: Bool { self == .t0Builtin }
    var allowsRequestEdit: Bool { self == .t1Sandboxed || self == .t3Dev }

    /// T3 is T1-like but never mounts system chrome.
    var allowsSystemChrome: Bool { self != .t3Dev }
    var allowsNativeCode: Bool { self == .t0Builtin }
    var usesWasmSandbox: Bool { self == .t1Sandboxed || self == .t3Dev }

    /// The compile-time escape hatch is host-internal and T0-only; it is
    /// never a manifest field.
    var allowsEscapeHatch: Bool { self == .t0Builtin }
}
