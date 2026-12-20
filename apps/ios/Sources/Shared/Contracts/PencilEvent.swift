/// Neutral Pencil event DTOs (`design/50 §9.2`). This file is UIKit-free so
/// the raw-value mapper compiles and is testable on the host.

/// Raw values `0…6` are pinned by the SDK `UIPencilPreferredAction` enum;
/// anything else maps to `.unknown`.
enum PencilPreferredAction: Int, Equatable, Sendable {
    case ignore = 0
    case switchEraser = 1
    case switchPrevious = 2
    case showColorPalette = 3
    case showInkAttributes = 4
    case showContextualPalette = 5
    case runSystemShortcut = 6
    case unknown = -1

    /// UIKit-independent raw-value mapper (`design/50 §9.2`).
    init(sdkRawValue: Int) {
        switch sdkRawValue {
        case 0: self = .ignore
        case 1: self = .switchEraser
        case 2: self = .switchPrevious
        case 3: self = .showColorPalette
        case 4: self = .showInkAttributes
        case 5: self = .showContextualPalette
        case 6: self = .runSystemShortcut
        default: self = .unknown
        }
    }
}

/// Pencil squeeze phase mapped by the UIKit adapter.
enum PencilPhase: Equatable, Sendable {
    case began
    case changed
    case ended
    case cancelled
    case unknown
}

/// One Pencil event delivered through the gesture-router seam.
enum PencilEvent: Equatable, Sendable {
    case doubleTap(action: PencilPreferredAction)
    case squeeze(action: PencilPreferredAction, phase: PencilPhase)
    case barrelRoll(deltaRadians: Double)
}

/// Presentation-only Pencil state stored in `UiState.pencil`.
struct PencilPresentationState: Equatable, Sendable {
    var predictionEnabled: Bool = true
    var palettePresented: Bool = false
    var inkAttributesPresented: Bool = false

    init(
        predictionEnabled: Bool = true,
        palettePresented: Bool = false,
        inkAttributesPresented: Bool = false
    ) {
        self.predictionEnabled = predictionEnabled
        self.palettePresented = palettePresented
        self.inkAttributesPresented = inkAttributesPresented
    }
}
