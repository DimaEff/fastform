import Foundation

/// Closed document read scopes for a plugin read view.
enum DocumentReadScope: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case none
    case selection
    case page
    case all
}

/// Scoped, read-only view handed to a plugin (`design/48 §4.8`).
///
/// There is deliberately no mutation API and no `&mut Doc`.
struct PluginReadView: Equatable, Sendable {
    let pluginId: PluginId
    let documentScope: DocumentReadScope
    let maxBytes: Int

    init(pluginId: PluginId, documentScope: DocumentReadScope = .selection, maxBytes: Int = 1_048_576) {
        self.pluginId = pluginId
        self.documentScope = documentScope
        self.maxBytes = maxBytes
    }

    var isReadOnly: Bool { true }
    var canMutateDocument: Bool { false }

    func canSee(owner: PluginId) -> Bool {
        owner == pluginId
    }

    func owns(_ typeId: PluginTypeId) -> Bool {
        typeId.belongs(to: pluginId)
    }

    func canRead(_ scope: DocumentReadScope) -> Bool {
        switch (documentScope, scope) {
        case (.none, _): false
        case (.all, _): true
        case (.page, .none), (.page, .all): false
        case (.page, .selection), (.page, .page): true
        case (.selection, .selection): true
        case (.selection, _): false
        }
    }
}

/// Host-owned bounded diagnostic buffer for one plugin.
///
/// Telemetry stays host-owned: reserved telemetry keys are stripped before
/// storage and the total stays under 64 KiB.
final class PluginDiagnosticStore: @unchecked Sendable {
    static let maxBytes = 65_536

    private(set) var diagnostics: [SlotDiagnostic] = []
    private(set) var totalBytes = 0

    func append(_ diagnostic: SlotDiagnostic) -> Bool {
        let bytes = diagnostic.estimatedBytes
        guard totalBytes + bytes <= Self.maxBytes else { return false }
        diagnostics.append(diagnostic)
        totalBytes += bytes
        return true
    }

    func removeAll() {
        diagnostics.removeAll()
        totalBytes = 0
    }
}

/// The bounded/redacted diagnostics surface attached to `PluginContext`.
struct PluginDiagnostics: @unchecked Sendable {
    let store: PluginDiagnosticStore

    init(store: PluginDiagnosticStore = PluginDiagnosticStore()) {
        self.store = store
    }

    var count: Int { store.diagnostics.count }
    var totalBytes: Int { store.totalBytes }
    var maxBytes: Int { PluginDiagnosticStore.maxBytes }
    var recorded: [SlotDiagnostic] { store.diagnostics }

    /// Validates, strips telemetry-spoofing reserved keys and stores within
    /// the 64 KiB bound. No free-form payload/PII survives validation.
    func record(_ diagnostic: SlotDiagnostic) -> Result<SlotDiagnostic, SlotError> {
        guard diagnostic.isValid else { return .failure(.invalidOutput) }
        let sanitized = diagnostic.sanitized()
        guard sanitized.isValid else { return .failure(.invalidOutput) }
        guard store.append(sanitized) else { return .failure(.limit) }
        return .success(sanitized)
    }
}
