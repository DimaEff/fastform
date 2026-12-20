import Combine
import CoreGraphics
import Foundation
import ImageIO

/// Closed export format vocabulary (`design/48 §2.7`).
enum ExportFormat: String, CaseIterable, Equatable, Hashable, Sendable {
    case png
    case pdf

    var labelKey: I18nKey {
        switch self {
        case .png: "export.format.png"
        case .pdf: "export.format.pdf"
        }
    }
}

/// PNG scale factors; PDF always rasterizes inside at 2x.
enum ExportScale: Int, CaseIterable, Equatable, Hashable, Sendable {
    case one = 1
    case two = 2
    case three = 3

    var labelKey: I18nKey {
        "export.scale.\(rawValue)x"
    }
}

/// Explicit export background. Never derived from the UI theme (D3).
enum ExportBackground: String, CaseIterable, Equatable, Hashable, Sendable {
    case canvas
    case white

    var labelKey: I18nKey {
        switch self {
        case .canvas: "export.background.canvas"
        case .white: "export.background.white"
        }
    }

    /// Fixed values: Canvas `#FAFAF7`, White `#FFFFFF` (`design/48 §2.7`, D3).
    var rgba: (r: UInt8, g: UInt8, b: UInt8, a: UInt8) {
        switch self {
        case .canvas: (0xFA, 0xFA, 0xF7, 0xFF)
        case .white: (0xFF, 0xFF, 0xFF, 0xFF)
        }
    }

    var cgColor: CGColor {
        let value = rgba
        return CGColor(
            red: CGFloat(value.r) / 255,
            green: CGFloat(value.g) / 255,
            blue: CGFloat(value.b) / 255,
            alpha: CGFloat(value.a) / 255
        )
    }
}

/// One export request: format, scale, explicit background.
struct ExportRequest: Equatable, Hashable, Sendable {
    var format: ExportFormat
    var scale: ExportScale
    var background: ExportBackground

    init(
        format: ExportFormat = .png,
        scale: ExportScale = .two,
        background: ExportBackground = .canvas
    ) {
        self.format = format
        self.scale = scale
        self.background = background
    }
}

/// The rendered export plus the exact dimensions it was produced from.
struct ExportResult: Equatable, Sendable {
    var data: Data
    var format: ExportFormat
    var frame: RectRef
    var pixelWidth: Int
    var pixelHeight: Int
    var pageWidthPt: Float
    var pageHeightPt: Float
    var rasterScale: Int
}

/// Export failure vocabulary mapped to localized dialog keys.
enum ExportError: Error, Equatable, Sendable, CustomStringConvertible {
    case emptyDocument
    case limitExceeded(byteCount: Int)
    case renderFailed

    var key: I18nKey {
        switch self {
        case .emptyDocument: "export.disabled.empty"
        case .limitExceeded: "error.limit"
        case .renderFailed: "error.internal"
        }
    }

    var description: String {
        switch self {
        case .emptyDocument:
            "export requires a non-empty document"
        case .limitExceeded(let byteCount):
            "export is \(byteCount) bytes; the limit is \(ExportPresenter.maxFileBytes)"
        case .renderFailed:
            "export rendering failed"
        }
    }
}

/// Neutral document source consumed by the export presenter; `FastForm`
/// conforms through the FFI, tests can supply a fake.
protocol ExportDocumentSource: AnyObject {
    var objectCount: Int { get }
    func exportBounds() throws -> RectRef
    func exportSceneFrame(viewport: RectRef) throws -> CanvasFrame
}

extension FastForm: ExportDocumentSource {
    func exportBounds() throws -> RectRef {
        try bounds()
    }

    func exportSceneFrame(viewport: RectRef) throws -> CanvasFrame {
        try buildScene(viewport: viewport)
    }
}

/// PNG/PDF export presenter (`plan/59` Task 18, `design/48 §2.7`, `§2.9`, D3).
///
/// M4 export area is content bounds + 24 pt on every side (48 pt total):
/// - PNG: pixels = `(bounds + 48 pt) × scale` (1x/2x/3x);
/// - PDF: page = `(bounds + 48 pt)` pt with a 2x raster image inside;
/// - files are capped at 64 MiB (`LimitExceeded`);
/// - the empty document disables Export;
/// - rendering never depends on the UI light/dark theme (`appearance` is
///   accepted only so the independence is explicit and testable).
final class ExportPresenter: ObservableObject {
    static let padding: Float = 24
    static let paddingTotal: Float = 48
    static let maxFileBytes = 64 * 1024 * 1024
    static let pdfRasterScale = 2

    @Published private(set) var request: ExportRequest
    @Published private(set) var isEnabled = false
    @Published private(set) var lastErrorKey: I18nKey?

    private var source: ExportDocumentSource?

    init(
        source: ExportDocumentSource? = nil,
        request: ExportRequest = ExportRequest()
    ) {
        self.source = source
        self.request = request
        refresh()
    }

    func attach(_ source: ExportDocumentSource) {
        self.source = source
        refresh()
    }

    func refresh() {
        isEnabled = Self.isEnabled(source: source)
    }

    static func isEnabled(source: ExportDocumentSource?) -> Bool {
        guard let source, source.objectCount > 0,
              let bounds = try? source.exportBounds()
        else {
            return false
        }
        return bounds.w > 0 && bounds.h > 0 && bounds.w.isFinite && bounds.h.isFinite
    }

    /// Content bounds + 24 pt each side (`design/48 §2.7`, D3).
    static func frame(for bounds: RectRef) -> RectRef {
        RectRef(
            x: bounds.x - padding,
            y: bounds.y - padding,
            w: bounds.w + paddingTotal,
            h: bounds.h + paddingTotal
        )
    }

    /// PNG pixel dimensions = `(frame pt) × scale`, rounded up to whole
    /// pixels.
    static func pngPixelSize(frame: RectRef, scale: ExportScale) -> (width: Int, height: Int) {
        let factor = Float(scale.rawValue)
        return (
            max(1, Int(ceil(frame.w * factor))),
            max(1, Int(ceil(frame.h * factor)))
        )
    }

    /// PDF page size in points = the frame (1 pt = 1/72 in).
    static func pdfPageSize(frame: RectRef) -> CanvasSize {
        CanvasSize(width: frame.w, height: frame.h)
    }

    func selectFormat(_ format: ExportFormat) {
        request.format = format
    }

    func selectScale(_ scale: ExportScale) {
        request.scale = scale
    }

    func selectBackground(_ background: ExportBackground) {
        request.background = background
    }

    /// Renders the document. `appearance` is intentionally ignored: light and
    /// dark must produce identical PNG/PDF bytes (`testExportIsThemeIndependent`).
    func export(
        request override: ExportRequest? = nil,
        appearance: Theme = .light
    ) throws -> ExportResult {
        _ = appearance
        let request = override ?? self.request
        guard let source, source.objectCount > 0,
              let bounds = try? source.exportBounds(),
              bounds.w > 0, bounds.h > 0
        else {
            lastErrorKey = ExportError.emptyDocument.key
            throw ExportError.emptyDocument
        }
        let frame = Self.frame(for: bounds)
        do {
            let scene = try source.exportSceneFrame(viewport: frame)
            switch request.format {
            case .png:
                let scale = request.scale.rawValue
                let raster = try ExportRasterizer.render(
                    frame: frame,
                    scale: scale,
                    background: request.background,
                    scene: scene
                )
                let data = try ExportRasterizer.encodePNG(raster.image)
                guard data.count <= Self.maxFileBytes else {
                    throw ExportError.limitExceeded(byteCount: data.count)
                }
                lastErrorKey = nil
                return ExportResult(
                    data: data,
                    format: .png,
                    frame: frame,
                    pixelWidth: raster.width,
                    pixelHeight: raster.height,
                    pageWidthPt: frame.w,
                    pageHeightPt: frame.h,
                    rasterScale: scale
                )
            case .pdf:
                let scale = Self.pdfRasterScale
                let raster = try ExportRasterizer.render(
                    frame: frame,
                    scale: scale,
                    background: request.background,
                    scene: scene
                )
                let data = try ExportRasterizer.encodePDF(
                    image: raster.image,
                    pageWidthPt: CGFloat(frame.w),
                    pageHeightPt: CGFloat(frame.h)
                )
                guard data.count <= Self.maxFileBytes else {
                    throw ExportError.limitExceeded(byteCount: data.count)
                }
                lastErrorKey = nil
                return ExportResult(
                    data: data,
                    format: .pdf,
                    frame: frame,
                    pixelWidth: raster.width,
                    pixelHeight: raster.height,
                    pageWidthPt: frame.w,
                    pageHeightPt: frame.h,
                    rasterScale: scale
                )
            }
        } catch let error as ExportError {
            lastErrorKey = error.key
            throw error
        } catch {
            lastErrorKey = ExportError.renderFailed.key
            throw ExportError.renderFailed
        }
    }

    /// The export dialog descriptor (`design/48 §2.7`, `state-export-dialog`
    /// fixture shape) with an explicit empty-document disable predicate.
    static func dialogNode(
        request: ExportRequest,
        enabled: Bool
    ) -> UiNode {
        let title = UiNode(
            id: "export.dialog.title",
            slot: .dialogsExport,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: "export.title", valueRef: nil),
                style: StyleRef(type: .title)
            )),
            a11y: A11yNode(
                a11yID: A11yID("export.dialog.title"),
                labelKey: "export.title",
                role: .header
            )
        )
        let format = UiNode(
            id: "export.dialog.format",
            slot: .dialogsExport,
            content: .leaf(Leaf(
                kind: .segmented,
                fields: .segmented(
                    options: ExportFormat.allCases.map { format in
                        SegmentedOption(
                            id: "export.format.\(format.rawValue)",
                            labelKey: format.labelKey,
                            value: .string(format.rawValue)
                        )
                    },
                    valueRef: "export.format"
                )
            )),
            a11y: A11yNode(
                a11yID: A11yID("export.dialog.format"),
                labelKey: "export.format",
                role: .adjustable
            )
        )
        let scale = UiNode(
            id: "export.dialog.scale",
            slot: .dialogsExport,
            content: .leaf(Leaf(
                kind: .segmented,
                fields: .segmented(
                    options: ExportScale.allCases.map { scale in
                        SegmentedOption(
                            id: "export.scale.\(scale.rawValue)x",
                            labelKey: scale.labelKey,
                            value: .integer(scale.rawValue)
                        )
                    },
                    valueRef: "export.scale"
                )
            )),
            a11y: A11yNode(
                a11yID: A11yID("export.dialog.scale"),
                labelKey: "export.scale",
                role: .adjustable
            )
        )
        let background = UiNode(
            id: "export.dialog.background",
            slot: .dialogsExport,
            content: .leaf(Leaf(
                kind: .segmented,
                fields: .segmented(
                    options: ExportBackground.allCases.map { background in
                        SegmentedOption(
                            id: "export.background.\(background.rawValue)",
                            labelKey: background.labelKey,
                            value: .string(background.rawValue)
                        )
                    },
                    valueRef: "export.background"
                )
            )),
            a11y: A11yNode(
                a11yID: A11yID("export.dialog.background"),
                labelKey: "export.background",
                role: .adjustable
            )
        )
        let confirm = UiNode(
            id: "export.dialog.confirm",
            slot: .dialogsExport,
            content: .leaf(Leaf(
                kind: .button,
                fields: .button(labelKey: "export.confirm", iconId: nil, role: .primary),
                style: StyleRef(role: .primary),
                command: .exportConfirm,
                enabled: enabled ? nil : "document.empty"
            )),
            a11y: A11yNode(
                a11yID: A11yID("export.dialog.confirm"),
                labelKey: "export.confirm",
                role: .button
            )
        )
        let cancel = UiNode(
            id: "export.dialog.cancel",
            slot: .dialogsExport,
            content: .leaf(Leaf(
                kind: .button,
                fields: .button(labelKey: "export.cancel", iconId: nil, role: .normal),
                command: .exportCancel
            )),
            a11y: A11yNode(
                a11yID: A11yID("export.dialog.cancel"),
                labelKey: "export.cancel",
                role: .button
            )
        )
        let actions = UiNode(
            id: "export.dialog.actions",
            slot: .dialogsExport,
            content: .stack(axis: .horizontal, gap: .space2, children: [cancel, confirm])
        )
        return UiNode(
            id: "export.dialog.root",
            slot: .dialogsExport,
            content: .stack(
                axis: .vertical,
                gap: .space3,
                children: [title, format, scale, background, actions]
            )
        )
    }
}

/// CoreGraphics rasterization/encoding for export (`design/48 §2.7`).
private enum ExportRasterizer {
    struct Raster {
        let image: CGImage
        let width: Int
        let height: Int
    }

    static func render(
        frame: RectRef,
        scale: Int,
        background: ExportBackground,
        scene: CanvasFrame
    ) throws -> Raster {
        let width = max(1, Int(ceil(CGFloat(frame.w) * CGFloat(scale))))
        let height = max(1, Int(ceil(CGFloat(frame.h) * CGFloat(scale))))
        guard width <= 65_535, height <= 65_535 else {
            throw ExportError.limitExceeded(byteCount: width * height * 4)
        }
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let context = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw ExportError.renderFailed
        }
        // Explicit background, independent of any UI theme.
        context.setFillColor(background.cgColor)
        context.fill(CGRect(x: 0, y: 0, width: CGFloat(width), height: CGFloat(height)))

        // Document space (y down) → export frame → pixels.
        context.saveGState()
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: 1, y: -1)
        context.scaleBy(x: CGFloat(scale), y: CGFloat(scale))
        context.translateBy(x: CGFloat(-frame.x), y: CGFloat(-frame.y))
        draw(scene: scene, into: context)
        context.restoreGState()

        guard let image = context.makeImage() else {
            throw ExportError.renderFailed
        }
        return Raster(image: image, width: width, height: height)
    }

    private static func draw(scene: CanvasFrame, into context: CGContext) {
        let vertices = scene.vertices
        let indices = scene.indices
        guard !vertices.isEmpty, indices.count >= 3 else { return }
        var index = 0
        while index + 2 < indices.count {
            let first = Int(indices[index])
            let second = Int(indices[index + 1])
            let third = Int(indices[index + 2])
            index += 3
            guard first < vertices.count, second < vertices.count, third < vertices.count else {
                continue
            }
            let a = vertices[first]
            let b = vertices[second]
            let c = vertices[third]
            let color = a.color
            let red = CGFloat(color & 0xFF) / 255
            let green = CGFloat((color >> 8) & 0xFF) / 255
            let blue = CGFloat((color >> 16) & 0xFF) / 255
            let alpha = CGFloat((color >> 24) & 0xFF) / 255
            context.setFillColor(CGColor(red: red, green: green, blue: blue, alpha: alpha))
            context.beginPath()
            context.move(to: CGPoint(x: CGFloat(a.x), y: CGFloat(a.y)))
            context.addLine(to: CGPoint(x: CGFloat(b.x), y: CGFloat(b.y)))
            context.addLine(to: CGPoint(x: CGFloat(c.x), y: CGFloat(c.y)))
            context.closePath()
            context.fillPath()
        }
    }

    static func encodePNG(_ image: CGImage) throws -> Data {
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(
            data,
            "public.png" as CFString,
            1,
            nil
        ) else {
            throw ExportError.renderFailed
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else {
            throw ExportError.renderFailed
        }
        return data as Data
    }

    static func encodePDF(
        image: CGImage,
        pageWidthPt: CGFloat,
        pageHeightPt: CGFloat
    ) throws -> Data {
        let data = NSMutableData()
        guard let consumer = CGDataConsumer(data: data as CFMutableData) else {
            throw ExportError.renderFailed
        }
        var mediaBox = CGRect(x: 0, y: 0, width: pageWidthPt, height: pageHeightPt)
        let auxiliaryInfo: [CFString: Any] = [
            kCGPDFContextCreator: "FastForm",
        ]
        guard let context = CGContext(
            consumer: consumer,
            mediaBox: &mediaBox,
            auxiliaryInfo as CFDictionary
        ) else {
            throw ExportError.renderFailed
        }
        context.beginPDFPage(nil)
        context.draw(image, in: CGRect(x: 0, y: 0, width: pageWidthPt, height: pageHeightPt))
        context.endPDFPage()
        context.closePDF()
        // CoreGraphics writes a random trailer /ID on every call. Pin it so
        // identical inputs (and light/dark themes) produce identical bytes;
        // the replacement keeps the exact byte length, so xref offsets stay
        // valid.
        return normalizePDFIdentifier(data as Data)
    }

    private static func normalizePDFIdentifier(_ data: Data) -> Data {
        var result = data
        let marker = Data("/ID [ <".utf8)
        guard let markerRange = result.range(of: marker) else { return result }
        let firstStart = markerRange.upperBound
        guard let firstEnd = result[firstStart...].firstIndex(of: UInt8(ascii: ">")),
              firstEnd - firstStart == 32
        else {
            return result
        }
        let secondMarker = Data("\n<".utf8)
        guard let secondRange = result.range(
            of: secondMarker,
            options: [],
            in: firstEnd..<result.endIndex
        ) else {
            return result
        }
        let secondStart = secondRange.upperBound
        guard let secondEnd = result[secondStart...].firstIndex(of: UInt8(ascii: ">")),
              secondEnd - secondStart == 32
        else {
            return result
        }
        let pinned = [UInt8](repeating: UInt8(ascii: "0"), count: 32)
        result.replaceSubrange(firstStart..<firstEnd, with: pinned)
        result.replaceSubrange(secondStart..<secondEnd, with: pinned)
        return result
    }
}
