import Foundation

private final class DisposerCore: @unchecked Sendable {
    private var actions: [() -> Void]
    private var disposed = false

    init(actions: [() -> Void]) {
        self.actions = actions
    }

    func dispose() {
        guard !disposed else { return }
        disposed = true
        for action in actions.reversed() {
            action()
        }
    }
}

/// Host-held teardown for every contribution of one plugin.
///
/// `missing` models a plugin that returned no disposer: the registry refuses
/// to mount it. An explicit empty disposer is present and valid.
struct Disposer: @unchecked Sendable {
    private let core: DisposerCore?

    init(_ action: @escaping () -> Void) {
        core = DisposerCore(actions: [action])
    }

    init(actions: [() -> Void]) {
        core = DisposerCore(actions: actions)
    }

    private init(core: DisposerCore?) {
        self.core = core
    }

    static let missing = Disposer(core: nil)

    var isPresent: Bool { core != nil }
    var isMissing: Bool { !isPresent }

    static func combine(_ disposers: [Disposer]) -> Disposer {
        let present = disposers.filter(\.isPresent)
        guard !present.isEmpty else { return .missing }
        return Disposer(actions: present.map { disposer in { disposer.dispose() } })
    }

    /// Runs this disposer's actions in reverse order, at most once.
    func dispose() {
        core?.dispose()
    }
}
