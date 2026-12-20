import Foundation

/// Export area choice (`design/50 §7.4`).
enum ExportArea: String, CaseIterable, Equatable, Hashable, Sendable {
    case content
    case custom
}

/// Neutral export dialog state (`design/50 §7.4`, `§10.1`). The presenter
/// reads and updates these values through `ValueResolving` / `ControlEventSink`.
struct ExportDialogState: Equatable, Sendable {
    var format: String
    var scale: Int
    var background: String
    var area: ExportArea
    var hasCustomFrame: Bool
    var enabled: Bool
    var disabledReasonKey: I18nKey?

    init(
        format: String = "png",
        scale: Int = 2,
        background: String = "canvas",
        area: ExportArea = .content,
        hasCustomFrame: Bool = false,
        enabled: Bool = false,
        disabledReasonKey: I18nKey? = nil
    ) {
        self.format = format
        self.scale = scale
        self.background = background
        self.area = area
        self.hasCustomFrame = hasCustomFrame
        self.enabled = enabled
        self.disabledReasonKey = disabledReasonKey
    }
}
