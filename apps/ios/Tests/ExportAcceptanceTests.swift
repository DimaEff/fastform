import CoreGraphics
import Foundation
import ImageIO
import XCTest
@testable import FastFormDemo

/// Export acceptance (`plan/59` Task 22, `design/48 §2.7`, `§2.9`, `§7.3`,
/// D3): real files exist on disk, PNG pixels are `(bounds + 48 pt) × scale`,
/// PDF page is `(bounds + 48 pt)` with a 2× raster, light/dark themes render
/// identical bytes, and no file exceeds 64 MiB.
///
/// The canvas pixel/SSIM golden against a human-blessed reference remains
/// pending human acceptance (`testCanvasGoldenPerBackend` pins the structural
/// golden with `human_bless: pending`); this test does not claim that pass.
final class ExportAcceptanceTests: XCTestCase {
    private let maxFileBytes = 64 * 1024 * 1024

    private func addStroke(to bridge: FastForm, offset: Float) throws {
        var params = FfBrushParams()
        params.size = 6
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: 7)
        var first = FfSample()
        first.x = 40 + offset
        first.y = 50
        first.pressure = 0.5
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = 140 + offset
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
        try addStroke(to: bridge, offset: 0)
        try addStroke(to: bridge, offset: 80)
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

    /// Canvas golden bless decision (`design/48 §7.4`, `plan/60` Task 7):
    /// until the human bless artifact exists the committed structural golden
    /// must stay `pending`. Task 13 records the bless and a separate
    /// `test-change` flips this expectation to `blessed` together with
    /// `reports/ios/golden-bless.json`; the agent never edits `golden/**` or
    /// the golden expectation here.
    func testCanvasGoldenBlessMatchesRecordedHumanDecision() throws {
        let goldenURL = ConformanceRepo.conformanceDirectory
            .appendingPathComponent("canvas-golden-ios.json")
        let golden = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(contentsOf: goldenURL)) as? [String: Any]
        )
        XCTAssertEqual(golden["schema"] as? String, "fastform.canvas.golden/1")
        XCTAssertEqual(golden["backend"] as? String, "ios")

        let blessURL = ConformanceRepo.root
            .appendingPathComponent("reports/ios/golden-bless.json")
        let blessExists = FileManager.default.fileExists(atPath: blessURL.path)
        if blessExists {
            let bless = try XCTUnwrap(
                JSONSerialization.jsonObject(with: Data(contentsOf: blessURL)) as? [String: Any]
            )
            XCTAssertEqual(
                golden["human_bless"] as? String,
                "blessed",
                "a recorded human bless must match the golden decision"
            )
            XCTAssertNotNil(bless["decided_at"] ?? bless["blessed_at"] ?? bless["date"])
        } else {
            XCTAssertEqual(
                golden["human_bless"] as? String,
                "pending",
                "without reports/ios/golden-bless.json the golden must stay pending"
            )
            XCTAssertFalse(
                FileManager.default.fileExists(atPath: blessURL.path),
                "no human bless artifact exists before the human decision"
            )
        }
    }

    func testExportFileSpecsMatchContract() throws {
        let (bridge, bounds) = try makeDocument()
        XCTAssertGreaterThan(bounds.w, 0)
        XCTAssertGreaterThan(bounds.h, 0)
        let presenter = ExportPresenter(source: bridge)
        XCTAssertTrue(presenter.isEnabled)

        // D3 export frame: content bounds + 24 pt on every side (48 pt total).
        let frame = ExportPresenter.frame(for: bounds)
        XCTAssertEqual(frame.x, bounds.x - 24, accuracy: 0.001)
        XCTAssertEqual(frame.y, bounds.y - 24, accuracy: 0.001)
        XCTAssertEqual(frame.w, bounds.w + 48, accuracy: 0.001)
        XCTAssertEqual(frame.h, bounds.h + 48, accuracy: 0.001)

        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("fastform-export-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: true
        )
        defer { try? FileManager.default.removeItem(at: directory) }

        for background in ExportBackground.allCases {
            for format in ExportFormat.allCases {
                let scales: [ExportScale] = format == .png
                    ? ExportScale.allCases
                    : [.one, .three]
                for scale in scales {
                    let request = ExportRequest(
                        format: format,
                        scale: scale,
                        background: background
                    )
                    let light = try presenter.export(
                        request: request,
                        appearance: .light
                    )
                    let dark = try presenter.export(
                        request: request,
                        appearance: .dark
                    )
                    XCTAssertEqual(
                        light.data,
                        dark.data,
                        "\(format.rawValue)/\(scale.rawValue)x/\(background.rawValue) export is theme-independent"
                    )
                    XCTAssertEqual(light.format, format)
                    XCTAssertEqual(light.frame, frame)
                    XCTAssertEqual(light.rasterScale, format == .pdf ? 2 : scale.rawValue)
                    XCTAssertLessThanOrEqual(
                        light.data.count,
                        maxFileBytes,
                        "\(format.rawValue) export stays under 64 MiB"
                    )

                    let fileURL = directory.appendingPathComponent(
                        "export-\(format.rawValue)-\(scale.rawValue)x-\(background.rawValue).\(format.rawValue)"
                    )
                    try light.data.write(to: fileURL, options: .atomic)
                    XCTAssertTrue(
                        FileManager.default.fileExists(atPath: fileURL.path),
                        "export writes \(fileURL.lastPathComponent)"
                    )
                    XCTAssertEqual(try Data(contentsOf: fileURL), light.data)

                    switch format {
                    case .png:
                        let expectedWidth = Int(ceil(frame.w * Float(scale.rawValue)))
                        let expectedHeight = Int(ceil(frame.h * Float(scale.rawValue)))
                        XCTAssertEqual(light.pixelWidth, expectedWidth)
                        XCTAssertEqual(light.pixelHeight, expectedHeight)
                        let image = try decodePng(light.data)
                        XCTAssertEqual(
                            image.width,
                            expectedWidth,
                            "PNG width = ceil((bounds.w + 48) * \(scale.rawValue))"
                        )
                        XCTAssertEqual(
                            image.height,
                            expectedHeight,
                            "PNG height = ceil((bounds.h + 48) * \(scale.rawValue))"
                        )
                    case .pdf:
                        XCTAssertEqual(light.pageWidthPt, frame.w, accuracy: 0.001)
                        XCTAssertEqual(light.pageHeightPt, frame.h, accuracy: 0.001)
                        XCTAssertEqual(light.rasterScale, 2)
                        XCTAssertEqual(light.pixelWidth, Int(ceil(frame.w * 2)))
                        XCTAssertEqual(light.pixelHeight, Int(ceil(frame.h * 2)))
                        let page = try decodePdfPage(light.data)
                        let box = page.getBoxRect(.mediaBox)
                        XCTAssertEqual(Float(box.width), frame.w, accuracy: 0.01)
                        XCTAssertEqual(Float(box.height), frame.h, accuracy: 0.01)
                    }
                }
            }
        }

        // Canvas pixel/SSIM golden against a human-blessed reference is a
        // human acceptance item (`design/48 §7.4`); the committed structural
        // golden must remain explicitly pending rather than claim a pass.
        let goldenURL = ConformanceRepo.conformanceDirectory
            .appendingPathComponent("canvas-golden-ios.json")
        let golden = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(contentsOf: goldenURL)) as? [String: Any]
        )
        XCTAssertEqual(golden["schema"] as? String, "fastform.canvas.golden/1")
        XCTAssertEqual(golden["backend"] as? String, "ios")
        XCTAssertEqual(
            golden["human_bless"] as? String,
            "pending",
            "canvas pixel/SSIM golden awaits human bless; no pixel pass is claimed here"
        )
    }
}
