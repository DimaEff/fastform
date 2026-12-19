import Foundation

/// The registration surface of a Swift/native plugin (`design/48 §4.8`).
///
/// `register` returns typed contributions for the host to validate and
/// mount; it never mutates the host or a sibling (`decorate` does not exist).
/// T2 data-only packages and T0 Rust tools do not implement this protocol.
protocol Plugin: AnyObject {
    func register(_ ctx: PluginContext) -> Result<PluginContributions, PluginError>
    func deactivate() -> Disposer
}

extension Plugin {
    /// Optional deactivation disposer; contributes fall back to
    /// `PluginContributions.disposer` when this returns `.missing`.
    func deactivate() -> Disposer { .missing }
}
