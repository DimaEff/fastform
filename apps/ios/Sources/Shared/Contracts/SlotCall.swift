import Foundation

/// The closed slot kind vocabulary (`design/48 §3.10`).
enum SlotKind: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case render
    case command
    case tool
    case query
    case panel

    /// The exact input contract this kind expects.
    var inputContract: InputContract {
        switch self {
        case .render: return .renderInput
        case .command: return .commandInput
        case .tool: return .toolInput
        case .query: return .queryInput
        case .panel: return .panelInput
        }
    }

    /// The exact output contract this kind expects.
    var outputContract: OutputContract {
        switch self {
        case .render: return .renderTree
        case .command: return .commandResult
        case .tool: return .toolResult
        case .query: return .queryValue
        case .panel: return .panelTree
        }
    }

    /// Validates the `(SlotId, SlotKind)` pair from the §3.10 table.
    ///
    /// `render` is host-only and never mounts under `plugin-panel.*`; `command`
    /// is nil or a toolbar slot; `tool` is the canvas session; `query` is nil;
    /// `panel` requires a mountable `plugin-panel.<zone>` sub-slot.
    func accepts(slot: SlotId?) -> Bool {
        switch self {
        case .render:
            guard let slot else { return false }
            return slot.group != .pluginPanel
        case .command:
            guard let slot else { return true }
            return slot.group == .toolbar
        case .tool:
            return slot == .canvas
        case .query:
            return slot == nil
        case .panel:
            return slot?.isPluginPanelSubSlot == true
        }
    }
}

/// One typed slot invocation through the host-owned `SlotRuntime`.
///
/// The caller is always the host: it derives `allowedEffects` from
/// `requiredCap(slot, kind, effect)` plus tier and origin. External handlers
/// receive only `input` and return `SlotOutput`; they cannot see the document,
/// UI, logger, telemetry or FFI.
struct SlotCall<I: SlotInput, O: SlotOutputValue>: Sendable {
    var slot: SlotId?
    var node: StableID
    var kind: SlotKind
    var input: I
    var output: OutputContract
    var allowedEffects: Set<EffectKind>
    var deadline: Duration
    var diagnostic: SlotDiagnostic?
    var origin: SlotOrigin

    init(
        slot: SlotId?,
        node: StableID,
        kind: SlotKind,
        input: I,
        output: OutputContract,
        allowedEffects: Set<EffectKind>,
        deadline: Duration,
        diagnostic: SlotDiagnostic? = nil,
        origin: SlotOrigin = .host
    ) {
        self.slot = slot
        self.node = node
        self.kind = kind
        self.input = input
        self.output = output
        self.allowedEffects = allowedEffects
        self.deadline = deadline
        self.diagnostic = diagnostic
        self.origin = origin
    }
}

/// Bounds shared by the JSON slot contract, the Swift runtime and fixtures.
enum SlotContractLimits {
    static let maxInputBytes = 1_048_576
    static let maxOutputBytes = 1_048_576
    static let maxDiagnosticFields = 32
    static let maxDiagnosticBytes = 65_536
    static let maxEditIds = 4096
    static let maxNodeLength = 128

    static func isValidStableID(_ value: String) -> Bool {
        guard (1...maxNodeLength).contains(value.count), let first = value.first else { return false }
        guard first.isASCII && (first.isLetter || first.isNumber) else { return false }
        return value.dropFirst().allSatisfy { character in
            guard character.isASCII else { return false }
            return character.isLetter || character.isNumber
                || character == "." || character == "_"
                || character == ":" || character == "-"
        }
    }

    static func isPositive(_ duration: Duration) -> Bool {
        let components = duration.components
        return components.seconds > 0
            || (components.seconds == 0 && components.attoseconds > 0)
    }

    /// Converts a positive `Duration` to nanoseconds, saturating at `UInt64.max`.
    static func nanoseconds(_ duration: Duration) -> UInt64 {
        let components = duration.components
        guard components.seconds >= 0, components.attoseconds >= 0 else { return 0 }
        let seconds = UInt64(components.seconds)
        let attos = UInt64(components.attoseconds)
        let whole = seconds.multipliedReportingOverflow(by: 1_000_000_000)
        if whole.overflow { return UInt64.max }
        let fraction = attos / 1_000_000_000
        let sum = whole.partialValue.addingReportingOverflow(fraction)
        return sum.overflow ? UInt64.max : sum.partialValue
    }
}
