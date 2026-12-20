/// Interactive stroke-style draft stored in `UiState.restyleDraft`
/// (`design/50 §10.1`). Extra values are typed DTOs, never CBOR.
struct StrokeStyleDraft: Equatable, Sendable {
    var size: Float
    var opacity: Float
    var color: UInt32
    var extra: [String: ControlValue]
    var enabled: Bool
    var disabledReasonKey: I18nKey?

    init(
        size: Float = 0,
        opacity: Float = 1,
        color: UInt32 = 0,
        extra: [String: ControlValue] = [:],
        enabled: Bool = true,
        disabledReasonKey: I18nKey? = nil
    ) {
        self.size = size
        self.opacity = opacity
        self.color = color
        self.extra = extra
        self.enabled = enabled
        self.disabledReasonKey = disabledReasonKey
    }
}
