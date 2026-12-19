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
}
