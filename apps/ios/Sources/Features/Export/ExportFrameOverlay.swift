import CoreGraphics
import Foundation
import SwiftUI

#if canImport(Metal)
import Metal
#endif

/// Injectable device limits for export rasterization (`design/50 §7.2`).
///
/// Production reads `MTLDevice.maxTextureSize2D`; tests inject a fake with a
/// smaller limit or a failing bitmap capability.
protocol ExportDeviceLimits {
    /// Maximum square texture side the device supports, in pixels.
    var maxTextureSide: Int { get }
    /// Whether a bitmap of `width × height` can be allocated for this export.
    func canAllocateBitmap(width: Int, height: Int) -> Bool
}

/// Production device limits backed by Metal.
struct SystemExportDeviceLimits: ExportDeviceLimits {
    var maxTextureSide: Int {
        // Deployment SDK 27.3 exposes no `MTLDevice.maxTextureSize2D`; the
        // shared M5 cap is 16384 px and the export rasterizer's bitmap
        // allocation is the second check (`canAllocateBitmap`).
        #if canImport(Metal)
        if MTLCreateSystemDefaultDevice() != nil {
            return ExportPresenter.maxRasterSidePx
        }
        #endif
        return ExportPresenter.maxRasterSidePx
    }

    func canAllocateBitmap(width: Int, height: Int) -> Bool {
        guard width > 0, height > 0 else { return false }
        let side = min(ExportPresenter.maxRasterSidePx, maxTextureSide)
        guard max(width, height) <= side else { return false }
        return Int64(width) * Int64(height) <= Int64(ExportPresenter.maxRasterPixels)
    }
}

/// Pure geometry of the host-only export-frame overlay guide
/// (`design/50 §7.2`, `§7.4`): 8 handles, each with a 44×44 pt hit target.
///
/// This is presentation chrome, never a `UiNode`, descriptor or golden.
enum ExportFrameGuide {
    static let handleSize: CGFloat = 44
    static let handleCount = 8
    static let handleIDs: [String] = [
        "topLeft", "topRight", "bottomLeft", "bottomRight",
        "top", "bottom", "left", "right",
    ]

    /// Centers of the 8 handles: 4 corners plus 4 edge midpoints.
    static func handleCenters(for frame: RectRef) -> [PointRef] {
        let left = frame.x
        let right = frame.x + frame.w
        let top = frame.y
        let bottom = frame.y + frame.h
        let midX = frame.x + frame.w / 2
        let midY = frame.y + frame.h / 2
        return [
            PointRef(x: left, y: top),
            PointRef(x: right, y: top),
            PointRef(x: left, y: bottom),
            PointRef(x: right, y: bottom),
            PointRef(x: midX, y: top),
            PointRef(x: midX, y: bottom),
            PointRef(x: left, y: midY),
            PointRef(x: right, y: midY),
        ]
    }

    /// 44×44 pt hit rects centered on each handle position.
    static func handleRects(for frame: RectRef) -> [RectRef] {
        let half = Float(handleSize) / 2
        return handleCenters(for: frame).map { center in
            RectRef(
                x: center.x - half,
                y: center.y - half,
                w: Float(handleSize),
                h: Float(handleSize)
            )
        }
    }

    /// Which handle (if any) contains the point, for drag initiation.
    static func handle(at point: PointRef, in frame: RectRef) -> String? {
        let half = Float(handleSize) / 2
        for (index, center) in handleCenters(for: frame).enumerated() {
            if point.x >= center.x - half, point.x <= center.x + half,
               point.y >= center.y - half, point.y <= center.y + half {
                return handleIDs[index]
            }
        }
        return nil
    }
}

/// Host-owned overlay guide for editing the custom export frame
/// (`design/50 §7.2`): dims outside the frame, draws 8 handles (44×44 pt) and
/// Done/Cancel actions. It never enters a descriptor or golden.
struct ExportFrameOverlay: View {
    let frame: RectRef
    let locale: UiLocale
    let onCommit: (RectRef) -> Void
    let onCancel: () -> Void

    var body: some View {
        ZStack {
            Color.black.opacity(0.18).allowsHitTesting(false)
            let rect = CGRect(
                x: CGFloat(frame.x),
                y: CGFloat(frame.y),
                width: CGFloat(frame.w),
                height: CGFloat(frame.h)
            )
            Path { path in
                path.addRect(CGRect(origin: .zero, size: CGSize(width: 4096, height: 4096)))
                path.addRect(rect)
            }
            .fill(Color.black.opacity(0.25), style: FillStyle(eoFill: true))
            .allowsHitTesting(false)

            RoundedRectangle(cornerRadius: 2)
                .strokeBorder(UiTokens.Color.accent, lineWidth: 2)
                .frame(width: CGFloat(frame.w), height: CGFloat(frame.h))
                .position(x: rect.midX, y: rect.midY)
                .allowsHitTesting(false)

            ForEach(Array(ExportFrameGuide.handleCenters(for: frame).enumerated()), id: \.offset) { index, center in
                RoundedRectangle(cornerRadius: 4)
                    .fill(UiTokens.Color.surface)
                    .overlay(
                        RoundedRectangle(cornerRadius: 4)
                            .strokeBorder(UiTokens.Color.accent, lineWidth: 1.5)
                    )
                    .frame(
                        width: ExportFrameGuide.handleSize,
                        height: ExportFrameGuide.handleSize
                    )
                    .position(x: CGFloat(center.x), y: CGFloat(center.y))
                    .accessibilityIdentifier("export.frame.handle.\(ExportFrameGuide.handleIDs[index])")
            }

            VStack {
                Spacer()
                HStack(spacing: 12) {
                    Button(Strings.text("export.frame.cancel", locale: locale)) {
                        onCancel()
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("export.frame.cancel")
                    Button(Strings.text("export.frame.apply", locale: locale)) {
                        onCommit(frame)
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("export.frame.apply")
                }
                .padding(16)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(Strings.text("export.frame.guide", locale: locale))
    }
}
