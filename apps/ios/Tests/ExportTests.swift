import CoreGraphics
import Foundation
import ImageIO
import XCTest
@testable import FastFormDemo

/// PNG/PDF export frame, dimensions, raster scale, theme independence and
/// the empty-document disable rule (`plan/59` Task 18, `design/48 §2.7`,
/// `§2.9`, D3).
final class ExportTests: XCTestCase {
    private func addStroke(to bridge: FastForm) throws {
        var params = FfBrushParams()
        params.size = 6
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: 7)
        var first = FfSample()
        first.x = 40
        first.y = 50
        first.pressure = 0.5
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = 140
        second.y = 90
        second.pressure = 0.5
        second._reserved = 0
        second.t_micros = 2
        try bridge.push([first, second], into: stroke)
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
    }

    private func makeDocument() throws -> (FastForm, RectRef) {
        let bridge = try FastForm(actor: 1)
        try addStroke(to: bridge)
        return (bridge, try bridge.bounds())
    }

    private func decodePng(_ data: Data) throws -> CGImage {
        let source = try XCTUnwrap(CGImageSourceCreateWithData(data as CFData, nil))
        return try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
    }

    private func decodePdfPage(_ data: Data) throws -> CGPDFPage {
        let provider = try XCTUnwrap(CGDataProvider(data: data as CFData))
        let document = try XCTUnwrap(CGPDFDocument(provider))
        XCTAssertEqual(document.numberOfPages, 1)
        return try XCTUnwrap(document.page(at: 1))
    }

    func testExportPngDimensionsAreBoundsTimesScale() throws {
        let (bridge, bounds) = try makeDocument()
        XCTAssertGreaterThan(bounds.w, 0)
        XCTAssertGreaterThan(bounds.h, 0)
        let presenter = ExportPresenter(source: bridge)
        XCTAssertTrue(presenter.isEnabled)

        let expectedFrame = RectRef(
            x: bounds.x - 24,
            y: bounds.y - 24,
            w: bounds.w + 48,
            h: bounds.h + 48
        )
        XCTAssertEqual(ExportPresenter.frame(for: bounds), expectedFrame)
        XCTAssertEqual(ExportPresenter.padding, 24)
        XCTAssertEqual(ExportPresenter.paddingTotal, 48)

        for scale in ExportScale.allCases {
            let result = try presenter.export(
                request: ExportRequest(
                    format: .png,
                    scale: scale,
                    background: .canvas
                ),
                appearance: .light
            )
            let expectedWidth = Int(ceil(expectedFrame.w * Float(scale.rawValue)))
            let expectedHeight = Int(ceil(expectedFrame.h * Float(scale.rawValue)))
            XCTAssertEqual(result.format, .png)
            XCTAssertEqual(result.frame, expectedFrame)
            XCTAssertEqual(result.pixelWidth, expectedWidth, "PNG width = (bounds.w + 48) * \(scale.rawValue)")
            XCTAssertEqual(result.pixelHeight, expectedHeight, "PNG height = (bounds.h + 48) * \(scale.rawValue)")
            XCTAssertEqual(result.rasterScale, scale.rawValue)
            XCTAssertEqual(
                ExportPresenter.pngPixelSize(frame: expectedFrame, scale: scale).width,
                expectedWidth
            )
            XCTAssertLessThanOrEqual(result.data.count, ExportPresenter.maxFileBytes)
            XCTAssertEqual(ExportPresenter.maxFileBytes, 64 * 1024 * 1024)

            let image = try decodePng(result.data)
            XCTAssertEqual(image.width, expectedWidth)
            XCTAssertEqual(image.height, expectedHeight)
        }
    }

    func testExportPdfPageIsBoundsWithRaster2x() throws {
        let (bridge, bounds) = try makeDocument()
        let presenter = ExportPresenter(source: bridge)
        let frame = ExportPresenter.frame(for: bounds)

        // The PDF page size is the point frame; the scale setting does not
        // change the page or the fixed 2x raster inside it.
        let result = try presenter.export(
            request: ExportRequest(
                format: .pdf,
                scale: .three,
                background: .white
            ),
            appearance: .light
        )
        XCTAssertEqual(result.format, .pdf)
        XCTAssertEqual(result.frame, frame)
        XCTAssertEqual(result.pageWidthPt, frame.w, accuracy: 0.001)
        XCTAssertEqual(result.pageHeightPt, frame.h, accuracy: 0.001)
        XCTAssertEqual(result.rasterScale, 2)
        XCTAssertEqual(ExportPresenter.pdfRasterScale, 2)
        XCTAssertEqual(result.pixelWidth, Int(ceil(frame.w * 2)))
        XCTAssertEqual(result.pixelHeight, Int(ceil(frame.h * 2)))
        XCTAssertLessThanOrEqual(result.data.count, ExportPresenter.maxFileBytes)
        XCTAssertEqual(Array(result.data.prefix(4)), Array("%PDF".utf8))

        let page = try decodePdfPage(result.data)
        let box = page.getBoxRect(.mediaBox)
        XCTAssertEqual(Float(box.width), frame.w, accuracy: 0.01)
        XCTAssertEqual(Float(box.height), frame.h, accuracy: 0.01)
    }

    func testExportIsThemeIndependent() throws {
        let (bridge, _) = try makeDocument()
        let presenter = ExportPresenter(source: bridge)

        for format in ExportFormat.allCases {
            for background in ExportBackground.allCases {
                let request = ExportRequest(
                    format: format,
                    scale: .two,
                    background: background
                )
                let light = try presenter.export(request: request, appearance: .light)
                let dark = try presenter.export(request: request, appearance: .dark)
                XCTAssertEqual(
                    light.data,
                    dark.data,
                    "\(format.rawValue)/\(background.rawValue) export must be theme-independent"
                )
                XCTAssertEqual(light.pixelWidth, dark.pixelWidth)
                XCTAssertEqual(light.pixelHeight, dark.pixelHeight)
                XCTAssertEqual(light.pageWidthPt, dark.pageWidthPt)
                XCTAssertEqual(light.pageHeightPt, dark.pageHeightPt)
                XCTAssertEqual(light.rasterScale, dark.rasterScale)
            }
        }

        let canvasPng = try presenter.export(
            request: ExportRequest(format: .png, scale: .one, background: .canvas),
            appearance: .light
        )
        let whitePng = try presenter.export(
            request: ExportRequest(format: .png, scale: .one, background: .white),
            appearance: .light
        )
        XCTAssertNotEqual(
            canvasPng.data,
            whitePng.data,
            "Canvas #FAFAF7 and White #FFFFFF are distinct explicit backgrounds"
        )
    }

    func testEmptyDocumentExportIsDisabled() throws {
        let bridge = try FastForm(actor: 1)
        let presenter = ExportPresenter(source: bridge)
        XCTAssertFalse(presenter.isEnabled)
        XCTAssertFalse(ExportPresenter.isEnabled(source: bridge))
        XCTAssertThrowsError(
            try presenter.export(
                request: ExportRequest(format: .png, scale: .two, background: .canvas),
                appearance: .light
            )
        ) { error in
            XCTAssertEqual(error as? ExportError, .emptyDocument)
            XCTAssertEqual((error as? ExportError)?.key, "export.disabled.empty")
            let key = "export.disabled.empty"
            XCTAssertNotEqual(Strings.text(key, locale: .en), key)
            XCTAssertNotEqual(Strings.text(key, locale: .ru), key)
        }

        let disabledNode = ExportPresenter.dialogNode(
            request: ExportRequest(),
            enabled: false
        )
        XCTAssertNoThrow(try UiNodeValidator.validate(disabledNode))
        let exportButton = disabledNode.content
        _ = exportButton
        XCTAssertFalse(ExportPresenter.isEnabled(source: nil))

        try addStroke(to: bridge)
        presenter.refresh()
        XCTAssertTrue(presenter.isEnabled)
        XCTAssertNoThrow(
            try presenter.export(
                request: ExportRequest(format: .png, scale: .one, background: .canvas),
                appearance: .light
            )
        )
    }

    // MARK: - M5 export frame

    private func m5Defaults() -> UserDefaults {
        let name = "dev.fastform.export.tests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return defaults
    }

    private func m5Presenter(
        source: ExportDocumentSource?,
        documentRef: String = "doc-\(UUID().uuidString)",
        defaults: UserDefaults? = nil,
        deviceLimits: ExportDeviceLimits = FakeExportDeviceLimits()
    ) -> ExportPresenter {
        ExportPresenter(
            source: source,
            documentRef: documentRef,
            defaults: defaults ?? m5Defaults(),
            deviceLimits: deviceLimits
        )
    }

    func testExportFrameDefaultsToContentBoundsPlus24() {
        let bounds = RectRef(x: 10, y: 20, w: 100, h: 50)
        let frame = ExportPresenter.frame(for: bounds)
        XCTAssertEqual(frame, RectRef(x: -14, y: -4, w: 148, h: 98))
        XCTAssertEqual(frame.x, bounds.x - 24, accuracy: 0.001)
        XCTAssertEqual(frame.y, bounds.y - 24, accuracy: 0.001)
        XCTAssertEqual(frame.w, bounds.w + 48, accuracy: 0.001)
        XCTAssertEqual(frame.h, bounds.h + 48, accuracy: 0.001)

        let contentState = ExportFrameState(mode: .content)
        XCTAssertEqual(
            ExportPresenter.resolveFrame(state: contentState, contentBounds: bounds),
            frame
        )
        let source = FakeExportDocumentSource(bounds: bounds)
        let presenter = m5Presenter(source: source)
        XCTAssertEqual(presenter.effectiveFrame(for: bounds), frame)
        XCTAssertEqual(presenter.frameState.mode, .content)
        XCTAssertNil(presenter.frameState.frame)
    }

    func testExportContentFrameUsesWorldBoundsOfGroupedStrokes() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (20, 20), to: (40, 20))
        let ungrouped = try harness.bridge.bounds()

        let groupReceipt = try harness.editing.apply(.group([first, second]))
        let groupID = try XCTUnwrap(groupReceipt.ids.first)
        let transform = TransformIntent(
            kind: .translate,
            ids: [groupID],
            dx: 100,
            dy: 50,
            sx: 1,
            sy: 1,
            scale: 1,
            angle: 0,
            pivot: nil
        )
        try harness.editing.apply(.transform(transform))
        let world = try harness.bridge.bounds()
        XCTAssertGreaterThan(world.x, ungrouped.x + 90, "group transform moves world bounds")

        let frame = ExportPresenter.frame(for: world)
        XCTAssertEqual(frame, RectRef(x: world.x - 24, y: world.y - 24, w: world.w + 48, h: world.h + 48))
        let presenter = m5Presenter(source: harness.bridge, documentRef: "group-\(UUID().uuidString)")
        XCTAssertEqual(presenter.effectiveFrame(for: world), frame)

        // The children's world bounds already include the parent transform
        // once; their union must equal the group's world bounds (no double
        // application).
        let childA = try harness.bridge.objectInfo(id: first).boundsWorld
        let childB = try harness.bridge.objectInfo(id: second).boundsWorld
        let minX = min(childA.x, childB.x)
        let minY = min(childA.y, childB.y)
        let maxX = max(childA.x + childA.w, childB.x + childB.w)
        let maxY = max(childA.y + childA.h, childB.y + childB.h)
        XCTAssertEqual(world.x, minX, accuracy: 0.5)
        XCTAssertEqual(world.y, minY, accuracy: 0.5)
        XCTAssertEqual(world.w, maxX - minX, accuracy: 0.5)
        XCTAssertEqual(world.h, maxY - minY, accuracy: 0.5)
        XCTAssertEqual(world.w, ungrouped.w, accuracy: 0.5, "translation does not scale the group")
    }

    func testExportUsesCustomFrameForPngAndPdf() throws {
        let source = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 10, h: 10))
        let presenter = m5Presenter(source: source)
        let custom = RectRef(x: 10, y: 20, w: 50, h: 40)
        XCTAssertTrue(presenter.commitFrame(custom))
        XCTAssertEqual(presenter.frameState.mode, .custom)
        XCTAssertEqual(presenter.frameState.frame, custom)

        for scale in ExportScale.allCases {
            let result = try presenter.export(
                request: ExportRequest(format: .png, scale: scale, background: .canvas)
            )
            XCTAssertEqual(result.frame, custom)
            XCTAssertEqual(result.pixelWidth, Int(ceil(50 * Float(scale.rawValue))))
            XCTAssertEqual(result.pixelHeight, Int(ceil(40 * Float(scale.rawValue))))
            XCTAssertEqual(result.rasterScale, scale.rawValue)
        }

        let pdf = try presenter.export(
            request: ExportRequest(format: .pdf, scale: .three, background: .white)
        )
        XCTAssertEqual(pdf.frame, custom)
        XCTAssertEqual(pdf.pageWidthPt, 50, accuracy: 0.001)
        XCTAssertEqual(pdf.pageHeightPt, 40, accuracy: 0.001)
        XCTAssertEqual(pdf.pixelWidth, 100, "PDF raster is 2x")
        XCTAssertEqual(pdf.pixelHeight, 80)
        XCTAssertEqual(pdf.rasterScale, 2)
    }

    func testExportFramePersistsPerDocumentId() throws {
        let defaults = m5Defaults()
        let custom = RectRef(x: 12, y: 24, w: 120, h: 90)
        let first = m5Presenter(
            source: FakeExportDocumentSource(),
            documentRef: "doc-a",
            defaults: defaults
        )
        XCTAssertTrue(first.commitFrame(custom))
        XCTAssertEqual(
            defaults.string(forKey: "canvas.exportFrame.doc-a.mode"),
            "custom"
        )
        XCTAssertEqual(
            defaults.double(forKey: "canvas.exportFrame.doc-a.w"),
            120,
            accuracy: 0.001
        )
        XCTAssertTrue(defaults.bool(forKey: "canvas.exportFrame.doc-a.set"))

        let restored = m5Presenter(
            source: FakeExportDocumentSource(),
            documentRef: "doc-a",
            defaults: defaults
        )
        XCTAssertEqual(restored.frameState.mode, .custom)
        XCTAssertEqual(restored.frameState.frame, custom)

        let other = m5Presenter(
            source: FakeExportDocumentSource(),
            documentRef: "doc-b",
            defaults: defaults
        )
        XCTAssertEqual(other.frameState.mode, .content)
        XCTAssertNil(other.frameState.frame)
        let bounds = RectRef(x: 0, y: 0, w: 10, h: 10)
        XCTAssertEqual(other.effectiveFrame(for: bounds), ExportPresenter.frame(for: bounds))
    }

    func testExportFrameDoesNotChangeDocumentOrGeneration() throws {
        let harness = try SelectionTestSupport()
        _ = try harness.addStroke(from: (10, 10), to: (30, 20))
        let bridge = harness.bridge
        let generation = bridge.generation
        let count = bridge.objectCount
        let history = try bridge.historyView()
        let bytes = try bridge.saveDocument()
        let viewport = RectRef(x: 0, y: 0, w: 500, h: 500)
        let scene = try bridge.buildScene(viewport: viewport)

        let presenter = m5Presenter(source: bridge, documentRef: "doc-frame-nochange")
        presenter.beginFrameEditing()
        XCTAssertTrue(presenter.exportFrameEditing)
        XCTAssertNotNil(presenter.frameDraft)
        XCTAssertTrue(presenter.commitFrame(RectRef(x: 5, y: 5, w: 100, h: 80)))
        presenter.selectArea(.content)
        presenter.selectArea(.custom)
        presenter.cancelFrameEditing()
        presenter.resetFrame()

        XCTAssertEqual(bridge.generation, generation)
        XCTAssertEqual(bridge.objectCount, count)
        XCTAssertEqual(try bridge.saveDocument(), bytes)
        let afterHistory = try bridge.historyView()
        XCTAssertEqual(afterHistory.undoDepth, history.undoDepth)
        XCTAssertEqual(afterHistory.redoDepth, history.redoDepth)
        XCTAssertEqual(afterHistory.generation, history.generation)
        XCTAssertEqual(try bridge.buildScene(viewport: viewport), scene)
    }

    func testExportFrameEmptyOrInvalidFallsBackToContent() {
        let bounds = RectRef(x: 10, y: 20, w: 100, h: 50)
        let content = RectRef(x: bounds.x - 24, y: bounds.y - 24, w: bounds.w + 48, h: bounds.h + 48)
        let invalids: [ExportFrameState] = [
            ExportFrameState(mode: .custom, frame: nil),
            ExportFrameState(mode: .custom, frame: RectRef(x: 0, y: 0, w: 0, h: 10)),
            ExportFrameState(mode: .custom, frame: RectRef(x: 0, y: 0, w: 10, h: -1)),
            ExportFrameState(mode: .custom, frame: RectRef(x: 0, y: 0, w: .nan, h: 10)),
            ExportFrameState(mode: .custom, frame: RectRef(x: 0, y: 0, w: 10, h: .infinity)),
            ExportFrameState(mode: .custom, frame: RectRef(x: .nan, y: 0, w: 10, h: 10)),
        ]
        for state in invalids {
            XCTAssertNil(state.validFrame)
            XCTAssertEqual(
                ExportPresenter.resolveFrame(state: state, contentBounds: bounds),
                content
            )
        }
    }

    func testExportEmptyDocumentStillDisabledWithCustomFrame() throws {
        let source = FakeExportDocumentSource(objectCount: 0)
        let presenter = m5Presenter(source: source)
        XCTAssertTrue(presenter.commitFrame(RectRef(x: 0, y: 0, w: 100, h: 80)))
        XCTAssertEqual(presenter.frameState.mode, .custom)
        XCTAssertFalse(presenter.isEnabled)
        XCTAssertEqual(presenter.dialogState.disabledReasonKey, "export.disabled.empty")

        let state = UiState(objectCount: 0, exportFrame: presenter.frameState)
        let resolver = StateValueResolver(state: state)
        XCTAssertFalse(resolver.isEnabled("document.hasObjects"))
        let dialog = ExportPresenter.dialogNode(state: state)
        let confirm = allNodes(dialog).first { $0.id == "export.dialog.confirm" }
        guard case .leaf(let confirmLeaf) = confirm?.content else {
            return XCTFail("confirm leaf missing")
        }
        XCTAssertEqual(confirmLeaf.enabled, "document.hasObjects")
        XCTAssertFalse(resolver.isEnabled(try XCTUnwrap(confirmLeaf.enabled)))

        XCTAssertThrowsError(try presenter.export()) { error in
            XCTAssertEqual(error as? ExportError, .emptyDocument)
            XCTAssertEqual((error as? ExportError)?.key, "export.disabled.empty")
        }
    }

    func testExportFrameClampsToLimits() throws {
        let wide = try XCTUnwrap(ExportPresenter.clampFrame(RectRef(x: 0, y: 0, w: 10_000, h: 100)))
        XCTAssertLessThanOrEqual(max(wide.w, wide.h), 8192)
        XCTAssertGreaterThanOrEqual(wide.w, 16)
        XCTAssertGreaterThanOrEqual(wide.h, 16)

        let large = try XCTUnwrap(ExportPresenter.clampFrame(RectRef(x: 0, y: 0, w: 5000, h: 5000)))
        XCTAssertLessThanOrEqual(max(large.w, large.h), 8192)
        XCTAssertLessThanOrEqual(large.w * large.h, 1_800_000)
        XCTAssertGreaterThanOrEqual(large.w, 16)
        XCTAssertGreaterThanOrEqual(large.h, 16)

        let tiny = try XCTUnwrap(ExportPresenter.clampFrame(RectRef(x: 5, y: 6, w: 1, h: 2)))
        XCTAssertEqual(tiny, RectRef(x: 5, y: 6, w: 16, h: 16))

        let tall = try XCTUnwrap(ExportPresenter.clampFrame(RectRef(x: 0, y: 0, w: 100, h: 50_000)))
        XCTAssertLessThanOrEqual(tall.h, 8192)
        XCTAssertEqual(tall.w, 100)

        XCTAssertNil(ExportPresenter.clampFrame(RectRef(x: 0, y: 0, w: 0, h: 10)))
        XCTAssertNil(ExportPresenter.clampFrame(RectRef(x: .nan, y: 0, w: 10, h: 10)))
        XCTAssertNil(ExportPresenter.clampFrame(RectRef(x: 0, y: 0, w: 10, h: .infinity)))
    }

    func testExportFramePixelLimitCheckedBeforeRenderAtAllScales() {
        // Content bounds 5000x4000 → frame 5048x4048 = 20,434,304 px > 16M.
        let bounds = RectRef(x: 0, y: 0, w: 5000, h: 4000)
        let cases: [(ExportFormat, ExportScale)] = [
            (.png, .one), (.png, .two), (.png, .three), (.pdf, .three),
        ]
        for (format, scale) in cases {
            let source = FakeExportDocumentSource(bounds: bounds)
            let presenter = m5Presenter(source: source)
            XCTAssertThrowsError(
                try presenter.export(
                    request: ExportRequest(format: format, scale: scale, background: .canvas)
                )
            ) { error in
                guard case .limitExceeded = error as? ExportError else {
                    return XCTFail("\(format)/\(scale): expected LimitExceeded, got \(error)")
                }
                XCTAssertEqual((error as? ExportError)?.key, "export.too_large")
            }
            XCTAssertEqual(source.sceneCalls, 0, "\(format)/\(scale): scene never built")
            XCTAssertEqual(presenter.lastErrorKey, "export.too_large")
        }
    }

    func testExportRejectsRasterSideAboveDeviceLimitAt3x() throws {
        let source = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 10, h: 10))
        let presenter = m5Presenter(source: source)
        let frame = RectRef(x: 0, y: 0, w: 5462, h: 16)
        XCTAssertTrue(presenter.commitFrame(frame))

        let rejected = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 10, h: 10))
        _ = rejected
        XCTAssertThrowsError(
            try presenter.export(request: ExportRequest(format: .png, scale: .three, background: .canvas))
        ) { error in
            guard case .limitExceeded = error as? ExportError else {
                return XCTFail("3x side 16386 exceeds 16384: \(error)")
            }
            XCTAssertEqual((error as? ExportError)?.key, "export.too_large")
        }
        XCTAssertEqual(source.sceneCalls, 0, "rejected before scene/bitmap")

        let one = try presenter.export(request: ExportRequest(format: .png, scale: .one, background: .canvas))
        XCTAssertEqual(one.pixelWidth, 5462)
        XCTAssertEqual(source.sceneCalls, 1)
        let two = try presenter.export(request: ExportRequest(format: .png, scale: .two, background: .canvas))
        XCTAssertEqual(two.pixelWidth, 10_924)
        XCTAssertEqual(source.sceneCalls, 2, "1x/2x are not blocked without reason")

        // A fake device limit below 16384 rejects the same way.
        let limitedSource = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 10, h: 10))
        let limited = m5Presenter(
            source: limitedSource,
            deviceLimits: FakeExportDeviceLimits(maxTextureSide: 4096)
        )
        XCTAssertTrue(limited.commitFrame(RectRef(x: 0, y: 0, w: 2000, h: 16)))
        XCTAssertThrowsError(
            try limited.export(request: ExportRequest(format: .png, scale: .three, background: .canvas))
        ) { error in
            XCTAssertEqual((error as? ExportError)?.key, "export.too_large")
        }
        XCTAssertEqual(limitedSource.sceneCalls, 0)
        let allowed = try limited.export(request: ExportRequest(format: .png, scale: .two, background: .canvas))
        XCTAssertEqual(allowed.pixelWidth, 4000)
        XCTAssertEqual(limitedSource.sceneCalls, 1)

        // Bitmap capability failure is also rejected before the scene.
        let noBitmapSource = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 100, h: 80))
        let noBitmap = m5Presenter(
            source: noBitmapSource,
            deviceLimits: FakeExportDeviceLimits(canAllocate: false)
        )
        XCTAssertThrowsError(try noBitmap.export()) { error in
            XCTAssertEqual((error as? ExportError)?.key, "export.too_large")
        }
        XCTAssertEqual(noBitmapSource.sceneCalls, 0)
    }

    func testExportRasterBytesWithinCap() throws {
        XCTAssertEqual(ExportPresenter.maxRasterPixels * 4, ExportPresenter.maxRasterBytes)
        XCTAssertEqual(ExportPresenter.maxRasterBytes, 64 * 1024 * 1024)
        XCTAssertEqual(ExportPresenter.maxFileBytes, 64 * 1024 * 1024)

        let huge = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 5000, h: 4000))
        let hugePresenter = m5Presenter(source: huge)
        XCTAssertThrowsError(try hugePresenter.export()) { error in
            XCTAssertEqual((error as? ExportError)?.key, "export.too_large")
        }
        XCTAssertEqual(huge.sceneCalls, 0, "pixel/byte cap rejects before scene and write")

        let small = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 100, h: 80))
        let presenter = m5Presenter(source: small)
        let png = try presenter.export(request: ExportRequest(format: .png, scale: .two, background: .canvas))
        XCTAssertLessThanOrEqual(png.data.count, ExportPresenter.maxFileBytes)
        let pdf = try presenter.export(request: ExportRequest(format: .pdf, scale: .two, background: .white))
        XCTAssertLessThanOrEqual(pdf.data.count, ExportPresenter.maxFileBytes)
    }

    func testExportFrameThemeIndependent() throws {
        let source = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 20, h: 20))
        let presenter = m5Presenter(source: source)
        XCTAssertTrue(presenter.commitFrame(RectRef(x: 4, y: 6, w: 60, h: 40)))
        for format in ExportFormat.allCases {
            for background in ExportBackground.allCases {
                let request = ExportRequest(format: format, scale: .two, background: background)
                let light = try presenter.export(request: request, appearance: .light)
                let dark = try presenter.export(request: request, appearance: .dark)
                XCTAssertEqual(light.data, dark.data, "\(format)/\(background)")
                XCTAssertEqual(light.frame, RectRef(x: 4, y: 6, w: 60, h: 40))
            }
        }
    }

    func testExportFrameGuideDoesNotEnterDescriptorOrGolden() throws {
        XCTAssertEqual(ExportFrameGuide.handleCount, 8)
        XCTAssertEqual(ExportFrameGuide.handleSize, 44)
        let frame = RectRef(x: 10, y: 20, w: 200, h: 100)
        let centers = ExportFrameGuide.handleCenters(for: frame)
        let rects = ExportFrameGuide.handleRects(for: frame)
        XCTAssertEqual(centers.count, 8)
        XCTAssertEqual(rects.count, 8)
        for rect in rects {
            XCTAssertEqual(rect.w, 44)
            XCTAssertEqual(rect.h, 44)
        }
        XCTAssertEqual(
            ExportFrameGuide.handle(at: PointRef(x: 10, y: 20), in: frame),
            "topLeft"
        )
        XCTAssertEqual(
            ExportFrameGuide.handle(at: PointRef(x: 210, y: 120), in: frame),
            "bottomRight"
        )
        XCTAssertNil(
            ExportFrameGuide.handle(at: PointRef(x: 110, y: 70), in: frame),
            "the frame interior is not a handle"
        )

        let dialog = ExportPresenter.dialogNode(state: UiState(objectCount: 1))
        let json = String(decoding: try DescriptorCodec.encode(dialog), as: UTF8.self)
        XCTAssertFalse(json.contains("handle"))
        XCTAssertFalse(json.contains("guide"))
        XCTAssertFalse(json.contains("overlay.handles"))
        let goldenURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .appendingPathComponent("Conformance/descriptor-goldens/state-export-dialog.json")
        let golden = String(decoding: try Data(contentsOf: goldenURL), as: UTF8.self)
        XCTAssertFalse(golden.contains("handle"))
        XCTAssertFalse(golden.contains("guide"))
    }

    func testExportFrameResetReturnsToContent() {
        let defaults = m5Defaults()
        let source = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 10, h: 10))
        let presenter = m5Presenter(source: source, documentRef: "doc-reset", defaults: defaults)
        XCTAssertTrue(presenter.commitFrame(RectRef(x: 5, y: 5, w: 80, h: 60)))
        XCTAssertEqual(presenter.frameState.mode, .custom)
        presenter.resetFrame()
        for suffix in ["x", "y", "w", "h", "set", "mode"] {
            XCTAssertNil(
                defaults.object(forKey: "canvas.exportFrame.doc-reset.\(suffix)"),
                "reset removes \(suffix)"
            )
        }
        XCTAssertEqual(presenter.frameState.mode, .content)
        XCTAssertNil(presenter.frameState.validFrame)
        let bounds = RectRef(x: 0, y: 0, w: 10, h: 10)
        XCTAssertEqual(presenter.effectiveFrame(for: bounds), ExportPresenter.frame(for: bounds))
        XCTAssertEqual(presenter.dialogState.area, .content)
        XCTAssertFalse(presenter.dialogState.hasCustomFrame)
    }

    func testExportAreaCustomWithoutFrameEntersEditMode() {
        let source = FakeExportDocumentSource(bounds: RectRef(x: 0, y: 0, w: 10, h: 10))
        let presenter = m5Presenter(source: source)
        presenter.selectArea(.custom)
        XCTAssertTrue(presenter.exportFrameEditing, "custom without a frame enters frame editing")
        XCTAssertEqual(presenter.frameState.mode, .content)
        XCTAssertEqual(presenter.frameDraft, ExportPresenter.frame(for: RectRef(x: 0, y: 0, w: 10, h: 10)))
        presenter.cancelFrameEditing()
        XCTAssertFalse(presenter.exportFrameEditing)

        let custom = RectRef(x: 2, y: 3, w: 90, h: 70)
        XCTAssertTrue(presenter.commitFrame(custom))
        XCTAssertFalse(presenter.exportFrameEditing)
        XCTAssertEqual(presenter.frameState.mode, .custom)
        XCTAssertEqual(presenter.dialogState.area, .custom)

        presenter.selectArea(.content)
        XCTAssertEqual(presenter.frameState.mode, .content)
        presenter.selectArea(.custom)
        XCTAssertEqual(presenter.frameState.mode, .custom, "valid saved frame switches mode")
        XCTAssertFalse(presenter.exportFrameEditing)
        XCTAssertEqual(presenter.frameState.frame, custom)
    }

    func testExportDialogCompatibilityOverloadMatchesStateBuilder() {
        for format in ExportFormat.allCases {
            for scale in ExportScale.allCases {
                for background in ExportBackground.allCases {
                    for enabled in [true, false] {
                        let request = ExportRequest(
                            format: format,
                            scale: scale,
                            background: background
                        )
                        let legacy = ExportPresenter.dialogNode(request: request, enabled: enabled)
                        var state = UiState()
                        state.objectCount = enabled ? 1 : 0
                        state.exportDialog = ExportDialogState(
                            format: format.rawValue,
                            scale: scale.rawValue,
                            background: background.rawValue,
                            area: .content,
                            hasCustomFrame: false,
                            enabled: enabled,
                            disabledReasonKey: enabled ? nil : "export.disabled.empty"
                        )
                        let modern = ExportPresenter.dialogNode(state: state)
                        XCTAssertEqual(legacy, modern, "\(format)/\(scale)/\(background)/\(enabled)")
                    }
                }
            }
        }
    }

    private func allNodes(_ node: UiNode) -> [UiNode] {
        var result = [node]
        switch node.content {
        case .stack(_, _, let children):
            for child in children { result.append(contentsOf: allNodes(child)) }
        case .keyed(let child), .slot(_, let child):
            result.append(contentsOf: allNodes(child))
        case .list(let items, _):
            for item in items { result.append(contentsOf: allNodes(item)) }
        case .when(_, let then, let otherwise):
            result.append(contentsOf: allNodes(then))
            if let otherwise { result.append(contentsOf: allNodes(otherwise)) }
        case .empty, .leaf, .pluginPanel:
            break
        }
        return result
    }
}

final class FakeExportDocumentSource: ExportDocumentSource {
    var objectCount: Int
    var bounds: RectRef
    var scene: CanvasFrame
    private(set) var sceneCalls = 0

    static let simpleScene: CanvasFrame = {
        let color: UInt32 = 0xFF1C1815
        let vertices = [
            CanvasVertex(x: 0, y: 0, width: 2, u: 0, v: 0, color: color),
            CanvasVertex(x: 40, y: 0, width: 2, u: 1, v: 0, color: color),
            CanvasVertex(x: 20, y: 40, width: 2, u: 0, v: 1, color: color),
        ]
        return CanvasFrame(
            vertices: vertices,
            indices: [0, 1, 2],
            batches: [CanvasDrawBatch(indexStart: 0, indexCount: 3, z: 0, pipeline: 1)],
            items: [],
            textures: [],
            bounds: RectRef(x: 0, y: 0, w: 40, h: 40),
            generation: 1,
            fullRebuild: true
        )
    }()

    init(
        objectCount: Int = 1,
        bounds: RectRef = RectRef(x: 0, y: 0, w: 100, h: 80),
        scene: CanvasFrame = FakeExportDocumentSource.simpleScene
    ) {
        self.objectCount = objectCount
        self.bounds = bounds
        self.scene = scene
    }

    func exportBounds() throws -> RectRef { bounds }

    func exportSceneFrame(viewport: RectRef) throws -> CanvasFrame {
        sceneCalls += 1
        return scene
    }
}

struct FakeExportDeviceLimits: ExportDeviceLimits {
    var maxTextureSide: Int = 16384
    var canAllocate: Bool = true

    func canAllocateBitmap(width: Int, height: Int) -> Bool {
        canAllocate
    }
}
