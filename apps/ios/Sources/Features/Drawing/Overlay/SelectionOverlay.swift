import SwiftUI

/// Pure hit-test policy of the selection overlay (`design/48 §2.4`,
/// `§2.10`, `§4.4`).
///
/// The selection outline and body are never hit-testable; only the 44×44 pt
/// handle targets are, so Pencil/gesture input outside handles reaches the
/// canvas unchanged.
enum SelectionOverlayPolicy {
    static let minimumHandleHitTarget: Float = Handle.minimumHitTarget
    static let outlineAllowsHitTesting = false

    /// The handle under `point` (world coordinates), or `nil` when `point`
    /// lies outside every handle's minimum hit target.
    static func hitHandle(at point: PointRef, in model: SelectionModel) -> Handle? {
        model.hitHandle(at: point)
    }

    /// True only inside a handle's 44×44 pt target; the outline/selection
    /// body never intercepts input.
    static func allowsHitTesting(at point: PointRef, in model: SelectionModel) -> Bool {
        hitHandle(at: point, in: model) != nil
    }
}

/// Draws the selection outline and handles over the canvas
/// (`design/48 §2.4`, `§4.4`).
///
/// The overlay is purely visual: the whole layer is `allowsHitTesting(false)`;
/// `CanvasPresenter` consults `SelectionOverlayPolicy` for handle hits and
/// otherwise forwards input to the canvas surface.
struct SelectionOverlay: View {
    /// The overlay never intercepts input; hit testing is decided per handle
    /// by `SelectionOverlayPolicy`.
    static let allowsHitTesting = false

    let model: SelectionModel
    let camera: Camera
    let viewSize: CanvasSize
    let color: Color

    var body: some View {
        Canvas { context, _ in
            guard !model.isEmpty, viewSize.width > 0, viewSize.height > 0 else {
                return
            }
            let outline = model.outlinePoints.map(screenPoint)
            if outline.count >= 3 {
                var path = Path()
                path.move(to: CGPoint(x: CGFloat(outline[0].x), y: CGFloat(outline[0].y)))
                for point in outline.dropFirst() {
                    path.addLine(to: CGPoint(x: CGFloat(point.x), y: CGFloat(point.y)))
                }
                path.closeSubpath()
                context.stroke(path, with: .color(color), lineWidth: 1.5)
            }
            for handle in model.handles {
                let centre = screenPoint(handle.position)
                let visual: CGFloat = 12
                let rect = CGRect(
                    x: CGFloat(centre.x) - visual / 2,
                    y: CGFloat(centre.y) - visual / 2,
                    width: visual,
                    height: visual
                )
                let path = Path(ellipseIn: rect)
                context.fill(path, with: .color(color))
            }
        }
        .allowsHitTesting(Self.allowsHitTesting)
    }

    private func screenPoint(_ point: PointRef) -> Vec2 {
        camera.screenPoint(
            forDocument: Vec2(x: point.x, y: point.y),
            viewSize: viewSize
        )
    }
}

/// Draws the eraser preview highlight over the hit objects (`design/48
/// §4.3`). Purely visual and never hit-testable; the document is untouched
/// until `ff_tool_end`.
struct EraserPreviewOverlay: View {
    static let allowsHitTesting = false

    let bounds: [RectRef]
    let camera: Camera
    let viewSize: CanvasSize
    let color: Color

    var body: some View {
        Canvas { context, _ in
            guard viewSize.width > 0, viewSize.height > 0 else { return }
            for rect in bounds {
                let topLeft = screenPoint(PointRef(x: rect.x, y: rect.y))
                let bottomRight = screenPoint(PointRef(x: rect.x + rect.w, y: rect.y + rect.h))
                let drawRect = CGRect(
                    x: CGFloat(min(topLeft.x, bottomRight.x)),
                    y: CGFloat(min(topLeft.y, bottomRight.y)),
                    width: CGFloat(abs(bottomRight.x - topLeft.x)),
                    height: CGFloat(abs(bottomRight.y - topLeft.y))
                )
                let path = Path(drawRect)
                context.fill(path, with: .color(color.opacity(0.18)))
                context.stroke(path, with: .color(color), lineWidth: 1.5)
            }
        }
        .allowsHitTesting(Self.allowsHitTesting)
    }

    private func screenPoint(_ point: PointRef) -> Vec2 {
        camera.screenPoint(
            forDocument: Vec2(x: point.x, y: point.y),
            viewSize: viewSize
        )
    }
}
