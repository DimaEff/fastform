import Foundation

/// The active brush parameters owned by the drawing session (`plan/59`
/// Task 17, `design/48 §4.1`).
///
/// Common `size`/`opacity`/`color` plus the opaque canonical-CBOR `extra`
/// map produced by `ff_brush_params_finish`; the next `ff_stroke_begin`
/// receives exactly these values. The fallback defaults are the T0 pencil
/// values, but the mounted panel seeds the value from `ff_brush_defaults`.
struct BrushParams: Equatable, Hashable, Sendable {
    static let defaultSize: Float = 4.0
    static let defaultOpacity: Float = 1.0
    static let defaultColor: UInt32 = 0xFF1C1815

    var size: Float
    var opacity: Float
    var color: UInt32
    var extra: [UInt8]

    init(
        size: Float = BrushParams.defaultSize,
        opacity: Float = BrushParams.defaultOpacity,
        color: UInt32 = BrushParams.defaultColor,
        extra: [UInt8] = []
    ) {
        self.size = size
        self.opacity = opacity
        self.color = color
        self.extra = extra
    }

    static let `default` = BrushParams()

    init(built: BuiltBrushParams) {
        self.init(
            size: built.size,
            opacity: built.opacity,
            color: built.color,
            extra: built.extra
        )
    }

    var built: BuiltBrushParams {
        BuiltBrushParams(size: size, opacity: opacity, color: color, extra: extra)
    }
}

/// Outcome of asking to start a stroke with the active brush.
///
/// A missing/unknown/revoked brush yields a placeholder instead of a stroke;
/// the rest of the canvas frame stays alive.
enum BrushStrokeStart: Equatable, Sendable {
    case ready(BuiltBrushParams)
    case placeholder(reasonKey: I18nKey)
}

/// Bridge from the tool-options brush presenter (`Features/Tools`) into the
/// canvas presenter (`Features/Drawing`) without a cross-feature import.
protocol BrushControlling: AnyObject {
    /// The active brush parameters used by the next stroke.
    var activeBrushParams: BrushParams { get }
    /// Whether a stroke may begin and with which parameters.
    var strokeStart: BrushStrokeStart { get }
}
