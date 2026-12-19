import Foundation

/// The transform accumulated for one selection gesture
/// (`design/48 §2.4`, `§4.4`).
///
/// A gesture never mutates the document while it is in progress: it builds
/// this delta and `SelectionPresenter` commits the resulting semantic
/// `TransformIntent` once on gesture end (one `ChangeSet`, one undo step).
struct TransformDelta: Equatable, Sendable {
    /// Rotation snap: 15° increments (`design/48 §2.4`).
    static let rotationSnapDegrees: Float = 15
    static let rotationSnapRadians: Float = 15 * Float.pi / 180

    var kind: TransformKind
    private(set) var translation: PointRef
    private(set) var scaleX: Float
    private(set) var scaleY: Float
    private(set) var uniformScale: Float
    private(set) var rawAngleRadians: Float
    private(set) var angleRadians: Float
    var pivot: PointRef

    init(
        kind: TransformKind,
        translation: PointRef = .zero,
        scaleX: Float = 1,
        scaleY: Float = 1,
        uniformScale: Float = 1,
        angleRadians: Float = 0,
        pivot: PointRef = .zero
    ) {
        self.kind = kind
        self.translation = translation
        self.scaleX = scaleX
        self.scaleY = scaleY
        self.uniformScale = uniformScale
        self.rawAngleRadians = angleRadians
        self.angleRadians = Self.snapRotation(angleRadians)
        self.pivot = pivot
    }

    // MARK: - Constructors

    /// A combined move + uniform scale + rotate gesture, committed as one
    /// `.similarity` transform.
    static func gesture(pivot: PointRef = .zero) -> TransformDelta {
        TransformDelta(
            kind: .similarity,
            scaleX: 1,
            scaleY: 1,
            uniformScale: 1,
            angleRadians: 0,
            pivot: pivot
        )
    }

    static func translation(
        dx: Float,
        dy: Float,
        pivot: PointRef = .zero
    ) -> TransformDelta {
        TransformDelta(
            kind: .translate,
            translation: PointRef(x: dx, y: dy),
            pivot: pivot
        )
    }

    static func scale(
        sx: Float,
        sy: Float,
        pivot: PointRef = .zero
    ) -> TransformDelta {
        TransformDelta(
            kind: .scale,
            scaleX: sx,
            scaleY: sy,
            uniformScale: sx == sy ? sx : 1,
            pivot: pivot
        )
    }

    static func rotation(
        angleRadians: Float,
        pivot: PointRef = .zero
    ) -> TransformDelta {
        TransformDelta(
            kind: .rotate,
            angleRadians: angleRadians,
            pivot: pivot
        )
    }

    static func similarity(
        dx: Float,
        dy: Float,
        scale: Float,
        angleRadians: Float,
        pivot: PointRef
    ) -> TransformDelta {
        TransformDelta(
            kind: .similarity,
            translation: PointRef(x: dx, y: dy),
            scaleX: scale,
            scaleY: scale,
            uniformScale: scale,
            angleRadians: angleRadians,
            pivot: pivot
        )
    }

    // MARK: - Accumulation

    mutating func translate(by delta: PointRef) {
        translation.x += delta.x
        translation.y += delta.y
    }

    mutating func scale(by factor: Float) {
        guard factor.isFinite, factor > 0 else { return }
        if kind == .scale {
            scaleX *= factor
            scaleY *= factor
            uniformScale = scaleX == scaleY ? scaleX : 1
            return
        }
        uniformScale *= factor
        scaleX = uniformScale
        scaleY = uniformScale
        if kind == .translate || kind == .rotate {
            kind = .similarity
        }
    }

    mutating func rotate(by radians: Float) {
        guard radians.isFinite else { return }
        rawAngleRadians += radians
        angleRadians = Self.snapRotation(rawAngleRadians)
        if (kind == .translate || kind == .rotate) && scaleX == scaleY {
            kind = .similarity
            uniformScale = scaleX
        }
    }

    var isIdentity: Bool {
        translation == .zero
            && scaleX == 1
            && scaleY == 1
            && uniformScale == 1
            && angleRadians == 0
    }

    // MARK: - Semantic conversion

    /// Snaps `radians` to the nearest 15° increment.
    static func snapRotation(_ radians: Float) -> Float {
        guard radians.isFinite else { return 0 }
        let snapped = (radians / rotationSnapRadians).rounded() * rotationSnapRadians
        return snapped == -0 ? 0 : snapped
    }

    /// Projects a world-space drag onto the selection's scale axes and
    /// returns multiplicative scale factors. Single selections use OBB axes;
    /// multi selections use world axes (`design/48 §2.4`).
    static func scaleFactors(
        drag: PointRef,
        selectionSize: (width: Float, height: Float),
        axes: SelectionAxes
    ) -> (sx: Float, sy: Float) {
        let alongX = drag.x * axes.x.x + drag.y * axes.x.y
        let alongY = drag.x * axes.y.x + drag.y * axes.y.y
        let width = max(selectionSize.width, 1)
        let height = max(selectionSize.height, 1)
        return (
            sx: max(0.01, 1 + alongX / width),
            sy: max(0.01, 1 + alongY / height)
        )
    }

    /// The single semantic `TransformIntent` for `ids`; unused fields are 0.
    func intent(ids: [ObjIdRef]) -> TransformIntent {
        switch kind {
        case .translate:
            return TransformIntent(
                kind: .translate,
                ids: ids,
                dx: translation.x,
                dy: translation.y,
                sx: 0,
                sy: 0,
                scale: 0,
                angle: 0,
                pivot: pivot
            )
        case .scale:
            return TransformIntent(
                kind: .scale,
                ids: ids,
                dx: 0,
                dy: 0,
                sx: scaleX,
                sy: scaleY,
                scale: 0,
                angle: 0,
                pivot: pivot
            )
        case .rotate:
            return TransformIntent(
                kind: .rotate,
                ids: ids,
                dx: 0,
                dy: 0,
                sx: 0,
                sy: 0,
                scale: 0,
                angle: angleRadians,
                pivot: pivot
            )
        case .similarity:
            return TransformIntent(
                kind: .similarity,
                ids: ids,
                dx: translation.x,
                dy: translation.y,
                sx: scaleX,
                sy: scaleY,
                scale: uniformScale,
                angle: angleRadians,
                pivot: pivot
            )
        }
    }
}
