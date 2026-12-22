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
        case .limitExceeded: "export.too_large"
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

/// PNG/PDF export presenter (`plan/59` Task 18, `design/48 §2.7`, `§2.9`, D3;
/// M5 export frame `design/50 §7`).
///
/// - `.content` frame = content world bounds + 24 pt on every side (+48 pt per
///   axis); the bounds come from the core's world `Document::bounds`.
/// - `.custom` frame is view state persisted per `DocumentId`
///   (`canvas.exportFrame.<docRef>.{x,y,w,h,set,mode}`); it never touches the
///   document, generation, undo or scene.
/// - pre-render checks run before scene build/bitmap/file: pixel cap, raster
///   side vs `min(16384, device limit)`, raster bytes cap and bitmap capability.
/// - files are capped at 64 MiB; the empty document disables Export;
/// - rendering never depends on the UI light/dark theme.
final class ExportPresenter: ObservableObject {
    static let padding: Float = 24
    static let paddingTotal: Float = 48
    static let maxFileBytes = 64 * 1024 * 1024
    static let maxRasterBytes = 64 * 1024 * 1024
    static let maxRasterPixels = 16_777_216
    static let maxRasterSidePx = 16384
    static let maxSidePt: Float = 8192
    static let maxAreaPt2: Float = 1_800_000
    static let minFramePt: Float = 16
    static let pdfRasterScale = 2

    @Published private(set) var request: ExportRequest
    @Published private(set) var isEnabled = false
    @Published private(set) var lastErrorKey: I18nKey?
    @Published private(set) var frameState: ExportFrameState
    @Published private(set) var exportFrameEditing = false
    @Published private(set) var frameDraft: RectRef?

    private var source: ExportDocumentSource?
    private let defaults: UserDefaults
    private let deviceLimits: ExportDeviceLimits
    private(set) var documentRef: String

    init(
        source: ExportDocumentSource? = nil,
        request: ExportRequest = ExportRequest(),
        documentRef: String = "untitled",
        defaults: UserDefaults = .standard,
        deviceLimits: ExportDeviceLimits = SystemExportDeviceLimits()
    ) {
        self.source = source
        self.request = request
        self.documentRef = documentRef
        self.defaults = defaults
        self.deviceLimits = deviceLimits
        self.frameState = Self.loadFrame(documentRef: documentRef, defaults: defaults)
        refresh()
    }

    /// Attaches the document source; an optional document ref reloads the
    /// persisted frame for that document.
    func attach(_ source: ExportDocumentSource, documentRef: String? = nil) {
        if let documentRef, documentRef != self.documentRef {
            self.documentRef = documentRef
            frameState = Self.loadFrame(documentRef: documentRef, defaults: defaults)
            exportFrameEditing = false
            frameDraft = nil
        }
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

    // MARK: - Frames

    /// Content bounds + 24 pt each side (`design/48 §2.7`, D3; +48 pt total
    /// per axis).
    static func frame(for bounds: RectRef) -> RectRef {
        RectRef(
            x: bounds.x - padding,
            y: bounds.y - padding,
            w: bounds.w + paddingTotal,
            h: bounds.h + paddingTotal
        )
    }

    /// Clamps a custom frame to the M5 limits (side ≤8192 pt, area ≤1.8M pt²,
    /// sides ≥16 pt). Non-finite or non-positive frames are invalid (`nil`).
    static func clampFrame(_ frame: RectRef) -> RectRef? {
        guard frame.x.isFinite, frame.y.isFinite,
              frame.w.isFinite, frame.h.isFinite,
              frame.w > 0, frame.h > 0
        else {
            return nil
        }
        var w = min(max(frame.w, minFramePt), maxSidePt)
        var h = min(max(frame.h, minFramePt), maxSidePt)
        if w * h > maxAreaPt2 {
            let factor = sqrt(maxAreaPt2 / (w * h))
            w = max(minFramePt, (w * factor).rounded(.down))
            h = max(minFramePt, (h * factor).rounded(.down))
            while w * h > maxAreaPt2 {
                if w >= h, w > minFramePt {
                    w -= 1
                } else if h > minFramePt {
                    h -= 1
                } else {
                    break
                }
            }
        }
        return RectRef(x: frame.x, y: frame.y, w: w, h: h)
    }

    /// Effective frame for a content bounds: the valid clamped custom frame
    /// when `mode == .custom`, otherwise the content frame.
    static func resolveFrame(state: ExportFrameState, contentBounds: RectRef) -> RectRef {
        if state.mode == .custom, state.validFrame != nil, let frame = state.frame,
           let clamped = clampFrame(frame) {
            return clamped
        }
        return self.frame(for: contentBounds)
    }

    func effectiveFrame(for bounds: RectRef) -> RectRef {
        Self.resolveFrame(state: frameState, contentBounds: bounds)
    }

    /// The persisted custom frame is kept even while `mode == .content`, so
    /// switching back to Custom is immediate.
    private func currentContentBounds() -> RectRef? {
        guard let source,
              let bounds = try? source.exportBounds(),
              bounds.w > 0, bounds.h > 0,
              bounds.w.isFinite, bounds.h.isFinite
        else {
            return nil
        }
        return bounds
    }

    func selectArea(_ area: ExportArea) {
        switch area {
        case .content:
            frameState.mode = .content
            exportFrameEditing = false
            frameDraft = nil
            persistFrame()
        case .custom:
            if frameState.validFrame != nil {
                frameState.mode = .custom
                exportFrameEditing = false
                frameDraft = nil
                persistFrame()
            } else {
                beginFrameEditing()
            }
        }
        refresh()
    }

    /// Opens frame editing: the draft starts from the current effective frame
    /// (content bounds + 24 pt when in `.content`).
    func beginFrameEditing() {
        if let bounds = currentContentBounds() {
            frameDraft = effectiveFrame(for: bounds)
        } else {
            frameDraft = frameState.validFrame ?? frameState.frame
        }
        exportFrameEditing = true
    }

    /// Commits a custom frame (clamped to the M5 limits); returns `false` for
    /// invalid input without changing state.
    @discardableResult
    func commitFrame(_ frame: RectRef) -> Bool {
        guard let clamped = Self.clampFrame(frame),
              clamped.w >= Self.minFramePt, clamped.h >= Self.minFramePt
        else {
            return false
        }
        frameState = ExportFrameState(mode: .custom, frame: clamped)
        frameDraft = nil
        exportFrameEditing = false
        persistFrame()
        refresh()
        return true
    }

    func cancelFrameEditing() {
        frameDraft = nil
        exportFrameEditing = false
    }

    /// Removes the persisted keys and returns to `.content`.
    func resetFrame() {
        for suffix in ["x", "y", "w", "h", "set", "mode"] {
            defaults.removeObject(forKey: frameKey(suffix))
        }
        frameState = ExportFrameState(mode: .content, frame: nil)
        frameDraft = nil
        exportFrameEditing = false
        refresh()
    }

    // MARK: - Persistence

    private func frameKey(_ suffix: String) -> String {
        "canvas.exportFrame.\(documentRef).\(suffix)"
    }

    private func persistFrame() {
        defaults.set(frameState.mode.rawValue, forKey: frameKey("mode"))
        if let frame = frameState.frame {
            defaults.set(Double(frame.x), forKey: frameKey("x"))
            defaults.set(Double(frame.y), forKey: frameKey("y"))
            defaults.set(Double(frame.w), forKey: frameKey("w"))
            defaults.set(Double(frame.h), forKey: frameKey("h"))
            defaults.set(true, forKey: frameKey("set"))
        } else {
            defaults.removeObject(forKey: frameKey("set"))
        }
    }

    static func loadFrame(documentRef: String, defaults: UserDefaults) -> ExportFrameState {
        func key(_ suffix: String) -> String {
            "canvas.exportFrame.\(documentRef).\(suffix)"
        }
        let storedMode = ExportFrameMode(
            rawValue: defaults.string(forKey: key("mode")) ?? ""
        ) ?? .content
        let isSet = defaults.bool(forKey: key("set"))
        var storedFrame: RectRef?
        if isSet,
           defaults.object(forKey: key("x")) != nil,
           defaults.object(forKey: key("y")) != nil,
           defaults.object(forKey: key("w")) != nil,
           defaults.object(forKey: key("h")) != nil {
            let raw = RectRef(
                x: Float(defaults.double(forKey: key("x"))),
                y: Float(defaults.double(forKey: key("y"))),
                w: Float(defaults.double(forKey: key("w"))),
                h: Float(defaults.double(forKey: key("h")))
            )
            storedFrame = clampFrame(raw)
        }
        if storedMode == .custom, let storedFrame {
            return ExportFrameState(mode: .custom, frame: storedFrame)
        }
        // An invalid/missing custom frame falls back to content.
        return ExportFrameState(mode: .content, frame: storedFrame)
    }

    // MARK: - Request selection and dialog state

    var dialogState: ExportDialogState {
        ExportDialogState(
            format: request.format.rawValue,
            scale: request.scale.rawValue,
            background: request.background.rawValue,
            area: frameState.mode == .custom ? .custom : .content,
            hasCustomFrame: frameState.validFrame != nil,
            enabled: isEnabled,
            disabledReasonKey: isEnabled ? nil : "export.disabled.empty"
        )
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

    /// Routes one `setControlValue` export ref (`design/50 §10.2`).
    @discardableResult
    func applyControl(ref: ValueRef, value: ControlValue) -> Bool {
        switch ref {
        case "export.area":
            guard case .string(let raw) = value,
                  let area = ExportArea(rawValue: raw)
            else {
                return false
            }
            selectArea(area)
            return true
        case "export.format":
            guard case .string(let raw) = value,
                  let format = ExportFormat(rawValue: raw)
            else {
                return false
            }
            selectFormat(format)
            return true
        case "export.scale":
            switch value {
            case .integer(let raw):
                guard let scale = ExportScale(rawValue: raw) else { return false }
                selectScale(scale)
                return true
            case .number(let raw) where raw == raw.rounded():
                guard let scale = ExportScale(rawValue: Int(raw)) else { return false }
                selectScale(scale)
                return true
            default:
                return false
            }
        case "export.background":
            guard case .string(let raw) = value,
                  let background = ExportBackground(rawValue: raw)
            else {
                return false
            }
            selectBackground(background)
            return true
        default:
            return false
        }
    }

    // MARK: - Pre-render limits

    /// PNG pixel dimensions = `(frame pt) × scale`, rounded up to whole
    /// pixels.
    static func pngPixelSize(frame: RectRef, scale: ExportScale) -> (width: Int, height: Int) {
        pixelSize(frame: frame, scale: scale.rawValue)
    }

    static func pixelSize(frame: RectRef, scale: Int) -> (width: Int, height: Int) {
        let factor = Float(scale)
        let width = frame.w * factor
        let height = frame.h * factor
        guard width.isFinite, height.isFinite, width > 0, height > 0,
              width <= 1_000_000_000, height <= 1_000_000_000
        else {
            return (Int.max, Int.max)
        }
        return (max(1, Int(ceil(width))), max(1, Int(ceil(height))))
    }

    /// PDF page size in points = the frame (1 pt = 1/72 in).
    static func pdfPageSize(frame: RectRef) -> CanvasSize {
        CanvasSize(width: frame.w, height: frame.h)
    }

    /// Pre-render guard (`design/50 §7.2`): pixel cap, raster side against the
    /// device limit, raster bytes cap and bitmap allocation capability. Runs
    /// before scene build, bitmap creation and file writes.
    static func validatePreRender(
        frame: RectRef,
        scale: Int,
        deviceLimits: ExportDeviceLimits
    ) throws {
        let (width, height) = pixelSize(frame: frame, scale: scale)
        guard width != Int.max, height != Int.max else {
            throw ExportError.limitExceeded(byteCount: maxRasterBytes)
        }
        let pixels = Int64(width) * Int64(height)
        let rasterBytes = pixels * 4
        guard pixels <= Int64(maxRasterPixels), rasterBytes <= Int64(maxRasterBytes) else {
            throw ExportError.limitExceeded(
                byteCount: Int(min(rasterBytes, Int64(Int.max)))
            )
        }
        let sideLimit = min(maxRasterSidePx, deviceLimits.maxTextureSide)
        guard max(width, height) <= sideLimit else {
            throw ExportError.limitExceeded(byteCount: Int(rasterBytes))
        }
        guard deviceLimits.canAllocateBitmap(width: width, height: height) else {
            throw ExportError.limitExceeded(byteCount: Int(rasterBytes))
        }
    }

    // MARK: - Export

    /// Renders the document. `appearance` is intentionally ignored: light and
    /// dark must produce identical PNG/PDF bytes (`testExportIsThemeIndependent`,
    /// `testExportFrameThemeIndependent`).
    func export(
        request override: ExportRequest? = nil,
        appearance: Theme = .light
    ) throws -> ExportResult {
        _ = appearance
        let request = override ?? self.request
        guard let source, source.objectCount > 0,
              let bounds = try? source.exportBounds(),
              bounds.w > 0, bounds.h > 0,
              bounds.w.isFinite, bounds.h.isFinite
        else {
            lastErrorKey = ExportError.emptyDocument.key
            throw ExportError.emptyDocument
        }
        let frame = effectiveFrame(for: bounds)
        let rasterScale = request.format == .pdf
            ? Self.pdfRasterScale
            : request.scale.rawValue
        do {
            try Self.validatePreRender(
                frame: frame,
                scale: rasterScale,
                deviceLimits: deviceLimits
            )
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

    // MARK: - Dialog descriptor

    /// The canonical export dialog (`design/50 §7.4`) built from `UiState`.
    /// The leaf bindings and enable predicates resolve through `ValueResolving`.
    static func dialogNode(state: UiState) -> UiNode {
        _ = state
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
        let area = segmentedNode(
            id: "export.dialog.area",
            valueRef: "export.area",
            labelKey: "export.area",
            options: [
                SegmentedOption(
                    id: "export.area.content",
                    labelKey: "export.area.content",
                    value: .string(ExportArea.content.rawValue)
                ),
                SegmentedOption(
                    id: "export.area.custom",
                    labelKey: "export.area.custom",
                    value: .string(ExportArea.custom.rawValue)
                ),
            ]
        )
        let format = segmentedNode(
            id: "export.dialog.format",
            valueRef: "export.format",
            labelKey: "export.format",
            options: ExportFormat.allCases.map { format in
                SegmentedOption(
                    id: "export.format.\(format.rawValue)",
                    labelKey: format.labelKey,
                    value: .string(format.rawValue)
                )
            }
        )
        let scale = segmentedNode(
            id: "export.dialog.scale",
            valueRef: "export.scale",
            labelKey: "export.scale",
            options: ExportScale.allCases.map { scale in
                SegmentedOption(
                    id: "export.scale.\(scale.rawValue)x",
                    labelKey: scale.labelKey,
                    value: .integer(scale.rawValue)
                )
            }
        )
        let background = segmentedNode(
            id: "export.dialog.background",
            valueRef: "export.background",
            labelKey: "export.background",
            options: ExportBackground.allCases.map { background in
                SegmentedOption(
                    id: "export.background.\(background.rawValue)",
                    labelKey: background.labelKey,
                    value: .string(background.rawValue)
                )
            }
        )
        let editFrame = actionButton(
            id: "export.dialog.frame.edit",
            labelKey: "export.frame.edit",
            command: .exportFrameEdit,
            enabled: nil,
            role: .normal
        )
        let resetFrame = actionButton(
            id: "export.dialog.frame.reset",
            labelKey: "export.frame.reset",
            command: .exportFrameReset,
            enabled: "exportFrame.custom",
            role: .normal
        )
        let confirm = actionButton(
            id: "export.dialog.confirm",
            labelKey: "export.confirm",
            command: .exportConfirm,
            enabled: "document.hasObjects",
            role: .primary
        )
        let cancel = actionButton(
            id: "export.dialog.cancel",
            labelKey: "export.cancel",
            command: .exportCancel,
            enabled: nil,
            role: .normal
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
                children: [title, area, format, scale, background, editFrame, resetFrame, actions]
            )
        )
    }

    /// Compatibility overload for M4 callers/tests (`A11yConformanceTests`,
    /// existing `ExportTests`): delegates to the state builder.
    static func dialogNode(
        request: ExportRequest,
        enabled: Bool
    ) -> UiNode {
        var state = UiState()
        state.objectCount = enabled ? 1 : 0
        state.exportDialog = ExportDialogState(
            format: request.format.rawValue,
            scale: request.scale.rawValue,
            background: request.background.rawValue,
            area: .content,
            hasCustomFrame: false,
            enabled: enabled,
            disabledReasonKey: enabled ? nil : "export.disabled.empty"
        )
        return dialogNode(state: state)
    }

    private static func segmentedNode(
        id: StableID,
        valueRef: ValueRef,
        labelKey: I18nKey,
        options: [SegmentedOption]
    ) -> UiNode {
        UiNode(
            id: id,
            slot: .dialogsExport,
            content: .leaf(Leaf(
                kind: .segmented,
                fields: .segmented(options: options, valueRef: valueRef)
            )),
            a11y: A11yNode(
                a11yID: A11yID(id),
                labelKey: labelKey,
                role: .adjustable
            )
        )
    }

    private static func actionButton(
        id: StableID,
        labelKey: I18nKey,
        command: CommandId,
        enabled: ValueRef?,
        role: ButtonRole
    ) -> UiNode {
        UiNode(
            id: id,
            slot: .dialogsExport,
            content: .leaf(Leaf(
                kind: .button,
                fields: .button(labelKey: labelKey, iconId: nil, role: role),
                style: StyleRef(role: role == .primary ? .primary : nil),
                command: command,
                enabled: enabled
            )),
            a11y: A11yNode(
                a11yID: A11yID(id),
                labelKey: labelKey,
                role: .button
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
