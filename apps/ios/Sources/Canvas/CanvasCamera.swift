import CoreGraphics
import simd

/// The fixed camera of the M2 demo (`design/46 §6.2`).
///
/// The page is 1024×1366 pt, y down, centred in the view and never panned or
/// zoomed. The same transform maps document → view for rendering and view →
/// document for input.
struct CanvasCamera {
    static let pageSize = CGSize(width: 1024, height: 1366)

    var viewSize: CGSize

    /// Uniform fit scale of the page inside the view.
    var scale: CGFloat {
        guard viewSize.width > 0, viewSize.height > 0 else { return 1 }
        return min(viewSize.width / Self.pageSize.width,
                   viewSize.height / Self.pageSize.height)
    }

    /// Top-left corner of the page in view coordinates (points, y down).
    var pageOrigin: CGPoint {
        CGPoint(
            x: (viewSize.width - Self.pageSize.width * scale) / 2,
            y: (viewSize.height - Self.pageSize.height * scale) / 2
        )
    }

    /// The document-space rectangle covered by the view.
    var documentRect: [Float] {
        let origin = pageOrigin
        let width = viewSize.width / scale
        let height = viewSize.height / scale
        return [
            Float(-origin.x / scale),
            Float(-origin.y / scale),
            Float(width),
            Float(height)
        ]
    }

    /// `(sx, sy, tx, ty)` for the vertex shader:
    /// `ndc = (doc * scale - origin) * 2 / view - 1`, y flipped.
    var ndcTransform: SIMD4<Float> {
        guard viewSize.width > 0, viewSize.height > 0 else { return SIMD4<Float>(1, -1, 0, 0) }
        let origin = pageOrigin
        let scale = self.scale
        let sx = 2 * scale / viewSize.width
        let sy = -2 * scale / viewSize.height
        let tx = 2 * origin.x / viewSize.width - 1
        let ty = 1 - 2 * origin.y / viewSize.height
        return SIMD4<Float>(Float(sx), Float(sy), Float(tx), Float(ty))
    }

    /// View point → document point (the inverse of the render transform).
    func documentPoint(from point: CGPoint) -> CGPoint {
        let origin = pageOrigin
        let scale = self.scale
        guard scale > 0 else { return .zero }
        return CGPoint(
            x: (point.x - origin.x) / scale,
            y: (point.y - origin.y) / scale
        )
    }
}
