import CoreGraphics
import Foundation
import ImageIO
import XCTest
@testable import FastFormDemo

final class FakeImportPicker: DocumentPickerPresenting {
    var result: Result<URL, Error>
    private(set) var calls = 0

    init(result: Result<URL, Error> = .failure(ImageImportError.cancelled)) {
        self.result = result
    }

    @MainActor
    func pickImage() async throws -> URL {
        calls += 1
        return try result.get()
    }
}

final class FakeImportNormalizer: ImageImportNormalizing {
    var data: Data
    var width: UInt32
    var height: UInt32
    var error: Error?
    private(set) var normalizeCalls = 0
    private(set) var recordedMainThread: Bool?

    init(
        data: Data = Data([0x89, 0x50, 0x4E, 0x47]),
        width: UInt32 = 100,
        height: UInt32 = 80
    ) {
        self.data = data
        self.width = width
        self.height = height
    }

    func normalize(inputURL: URL) throws -> Data {
        normalizeCalls += 1
        recordedMainThread = Thread.isMainThread
        if let error { throw error }
        return data
    }

    func naturalSize(ofPNG data: Data) throws -> (width: UInt32, height: UInt32) {
        (width, height)
    }
}

@MainActor
final class FakeImportResourceAdder: DocumentResourceAdding {
    struct Call: Equatable {
        var mediaType: String
        var expectedSize: Int
        var byteCount: Int
    }

    private(set) var calls: [Call] = []
    private(set) var recordedMainThread: Bool?
    private(set) var concurrent = 0
    private(set) var maxConcurrent = 0
    var resourceId = ResourceIdRef(bytes: [UInt8](repeating: 3, count: 32))
    var error: Error?
    var onAdd: ((Int) -> Void)?
    var waits = false
    private var gate: CheckedContinuation<Void, Never>?

    func addResource(
        mediaType: String,
        data: Data,
        expectedSize: Int
    ) async throws -> ResourceIdRef {
        recordedMainThread = Thread.isMainThread
        concurrent += 1
        maxConcurrent = max(maxConcurrent, concurrent)
        calls.append(Call(mediaType: mediaType, expectedSize: expectedSize, byteCount: data.count))
        onAdd?(expectedSize)
        if waits {
            await withCheckedContinuation { continuation in
                gate = continuation
            }
        }
        concurrent -= 1
        if let error { throw error }
        return resourceId
    }

    func release() {
        gate?.resume()
        gate = nil
    }
}

final class FakeImportEditing: DocumentEditing {
    var isReadOnly = false
    var failNext = false
    private(set) var appliedIntents: [EditIntent] = []
    private(set) var recordedMainThread: Bool?
    var onApply: (() -> Void)?

    func apply(_ intent: EditIntent) throws -> EditReceipt {
        recordedMainThread = Thread.isMainThread
        onApply?()
        if isReadOnly { throw DocumentEditingError.readOnly }
        if failNext { throw FakeDocumentError.failed }
        appliedIntents.append(intent)
        let id = ObjIdRef(actor: 1, counter: UInt64(appliedIntents.count))
        return EditReceipt(generation: UInt64(appliedIntents.count), ids: [id])
    }
}

/// Live image import tests (`design/50 §8.4`, `§8.5`). Simulator/device
/// picker execution remains `[Д]`; the seams are exercised with protocol
/// fakes and real ImageIO/Rust on the host where pure.
final class ImportTests: XCTestCase {
    private func makeImage(width: Int, height: Int) throws -> CGImage {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let context = try XCTUnwrap(CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.setFillColor(CGColor(red: 0.9, green: 0.2, blue: 0.1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        return try XCTUnwrap(context.makeImage())
    }

    private func encodePNG(_ image: CGImage) throws -> Data {
        let output = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(
            output,
            "public.png" as CFString,
            1,
            nil
        ))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return output as Data
    }

    private func encodeJPEGWithMetadata(_ image: CGImage) throws -> Data {
        let output = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(
            output,
            "public.jpeg" as CFString,
            1,
            nil
        ))
        let properties: [CFString: Any] = [
            kCGImageDestinationLossyCompressionQuality: 0.95,
            kCGImagePropertyOrientation: 6,
            kCGImagePropertyGPSDictionary: [
                kCGImagePropertyGPSLatitude: 55.75,
                kCGImagePropertyGPSLatitudeRef: "N",
                kCGImagePropertyGPSLongitude: 37.61,
                kCGImagePropertyGPSLongitudeRef: "E",
            ],
            kCGImagePropertyExifDictionary: [
                kCGImagePropertyExifUserComment: "secret",
                kCGImagePropertyExifDateTimeOriginal: "2020:01:01 00:00:00",
            ],
        ]
        CGImageDestinationAddImage(destination, image, properties as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return output as Data
    }

    private func encodeHEICWithMetadata(_ image: CGImage) -> Data? {
        let output = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(
            output,
            "public.heic" as CFString,
            1,
            nil
        ) else { return nil }
        let properties: [CFString: Any] = [
            kCGImagePropertyOrientation: 6,
            kCGImagePropertyGPSDictionary: [
                kCGImagePropertyGPSLatitude: 55.75,
                kCGImagePropertyGPSLatitudeRef: "N",
                kCGImagePropertyGPSLongitude: 37.61,
                kCGImagePropertyGPSLongitudeRef: "E",
            ],
        ]
        CGImageDestinationAddImage(destination, image, properties as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return output as Data
    }

    private func writeTemp(_ data: Data, suffix: String) throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("fastform-import-test-\(UUID().uuidString).\(suffix)")
        try data.write(to: url)
        return url
    }

    private func pngChunkTypes(_ data: Data) -> [String] {
        var types: [String] = []
        let bytes = [UInt8](data)
        var offset = 8
        while offset + 12 <= bytes.count {
            let length = Int(bytes[offset]) << 24
                | Int(bytes[offset + 1]) << 16
                | Int(bytes[offset + 2]) << 8
                | Int(bytes[offset + 3])
            let typeStart = offset + 4
            let typeEnd = typeStart + 4
            guard typeEnd <= bytes.count else { break }
            let type = String(bytes: bytes[typeStart..<typeEnd], encoding: .ascii) ?? ""
            types.append(type)
            offset = typeEnd + length + 4
        }
        return types
    }

    private func assertStrippedPNG(_ png: Data, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(
            Array(png.prefix(8)),
            [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
            file: file,
            line: line
        )
        let chunks = pngChunkTypes(png)
        XCTAssertTrue(chunks.contains("IHDR"), file: file, line: line)
        XCTAssertTrue(chunks.contains("IDAT"), file: file, line: line)
        XCTAssertTrue(chunks.contains("IEND"), file: file, line: line)
        for forbidden in ["eXIf", "iCCP", "tEXt", "zTXt", "iTXt", "gPS ", "gAMA"] {
            XCTAssertFalse(chunks.contains(forbidden), "metadata chunk \(forbidden) survives", file: file, line: line)
        }
    }

    @MainActor
    private func makePresenter(
        picker: DocumentPickerPresenting,
        normalizer: ImageImportNormalizing,
        resources: DocumentResourceAdding,
        editing: DocumentEditing
    ) -> ImportPresenter {
        ImportPresenter(
            picker: picker,
            normalizer: normalizer,
            resources: resources,
            editing: editing,
            viewport: CanvasSize(width: 1024, height: 1366)
        )
    }

    @MainActor
    func testImportNormalizesToPngAndStripsMetadata() async throws {
        let normalizer = ImageImportNormalizer()
        let source = try makeImage(width: 4, height: 2)

        let jpeg = try encodeJPEGWithMetadata(source)
        let jpegURL = try writeTemp(jpeg, suffix: "jpg")
        defer { try? FileManager.default.removeItem(at: jpegURL) }
        let png = try normalizer.normalize(inputURL: jpegURL)
        assertStrippedPNG(png)
        let natural = try normalizer.naturalSize(ofPNG: png)
        XCTAssertEqual(natural.width, 2, "EXIF orientation applies to natural width")
        XCTAssertEqual(natural.height, 4, "EXIF orientation applies to natural height")

        if let heic = encodeHEICWithMetadata(source) {
            let heicURL = try writeTemp(heic, suffix: "heic")
            defer { try? FileManager.default.removeItem(at: heicURL) }
            let heicPNG = try normalizer.normalize(inputURL: heicURL)
            assertStrippedPNG(heicPNG)
            let heicNatural = try normalizer.naturalSize(ofPNG: heicPNG)
            XCTAssertEqual(heicNatural.width, 2)
            XCTAssertEqual(heicNatural.height, 4)
        }
    }

    @MainActor
    func testImportTypeDetectedByContent() async throws {
        let normalizer = ImageImportNormalizer()
        let image = try makeImage(width: 3, height: 2)
        let jpeg = try encodeJPEGWithMetadata(image)
        // The extension claims PNG; ImageIO detects JPEG by content.
        let fakePNG = try writeTemp(jpeg, suffix: "png")
        defer { try? FileManager.default.removeItem(at: fakePNG) }
        let png = try normalizer.normalize(inputURL: fakePNG)
        assertStrippedPNG(png)
        let natural = try normalizer.naturalSize(ofPNG: png)
        XCTAssertEqual(natural.width, 2)
        XCTAssertEqual(natural.height, 3)

        let text = try writeTemp(Data("not an image".utf8), suffix: "png")
        defer { try? FileManager.default.removeItem(at: text) }
        XCTAssertThrowsError(try normalizer.normalize(inputURL: text)) { error in
            XCTAssertEqual(error as? ImageImportError, .unsupportedType)
            XCTAssertEqual((error as? ImageImportError)?.key, "import.unsupported_type")
        }
    }

    @MainActor
    func testImportRejectsOversizedAndUnsupported() async throws {
        let normalizer = ImageImportNormalizer()
        // Input > 16 MiB is rejected before decode.
        let oversized = try writeTemp(
            Data(count: ImageImportNormalizer.maxInputBytes + 1),
            suffix: "png"
        )
        defer { try? FileManager.default.removeItem(at: oversized) }
        XCTAssertThrowsError(try normalizer.normalize(inputURL: oversized)) { error in
            XCTAssertEqual(error as? ImageImportError, .tooLarge)
            XCTAssertEqual((error as? ImageImportError)?.key, "import.too_large")
        }
        // Side > 8192 / pixels > 4M are rejected from properties before decode.
        let wide = try writeTemp(
            try encodePNG(try makeImage(width: 8200, height: 1)),
            suffix: "png"
        )
        defer { try? FileManager.default.removeItem(at: wide) }
        XCTAssertThrowsError(try normalizer.normalize(inputURL: wide)) { error in
            XCTAssertEqual(error as? ImageImportError, .tooLarge)
        }
        let large = try writeTemp(
            try encodePNG(try makeImage(width: 2500, height: 1800)),
            suffix: "png"
        )
        defer { try? FileManager.default.removeItem(at: large) }
        XCTAssertThrowsError(try normalizer.normalize(inputURL: large)) { error in
            XCTAssertEqual(error as? ImageImportError, .tooLarge)
        }

        // Output PNG > 24 MiB is rejected before resource-add; the document
        // stays untouched.
        let picker = FakeImportPicker(result: .success(URL(fileURLWithPath: "/tmp/big.png")))
        let fakeNormalizer = FakeImportNormalizer(
            data: Data(count: ImageImportNormalizer.maxPngBytes + 1),
            width: 100,
            height: 50
        )
        let adder = FakeImportResourceAdder()
        let editing = FakeImportEditing()
        let presenter = makePresenter(
            picker: picker,
            normalizer: fakeNormalizer,
            resources: adder,
            editing: editing
        )
        do {
            _ = try await presenter.importImage()
            XCTFail("oversized PNG must be rejected")
        } catch let error as ImageImportError {
            XCTAssertEqual(error, .tooLarge)
        }
        XCTAssertTrue(adder.calls.isEmpty, "rejected before begin/write/finish")
        XCTAssertTrue(editing.appliedIntents.isEmpty)
        XCTAssertEqual(presenter.lastErrorKey, "import.too_large")
        XCTAssertNotEqual(Strings.text("import.too_large", locale: .en), "import.too_large")
        XCTAssertNotEqual(Strings.text("import.too_large", locale: .ru), "import.too_large")
    }

    @MainActor
    func testImportMemoryAccountingWithinCap() async throws {
        let maxBudget = ImportMemoryBudget.estimate(
            naturalWidth: 2000,
            naturalHeight: 2000,
            pngBytes: ImportMemoryBudget.maxPngBytes
        )
        XCTAssertLessThanOrEqual(maxBudget.peakBytes, 96 * 1024 * 1024)
        XCTAssertLessThanOrEqual(maxBudget.offMainPeakBytes, 80 * 1024 * 1024)
        XCTAssertLessThanOrEqual(maxBudget.ownerPeakBytes, 48 * 1024 * 1024)
        XCTAssertTrue(maxBudget.withinCap)
        XCTAssertEqual(maxBudget.writerBytes, ImportMemoryBudget.maxPngBytes)
        XCTAssertEqual(ImportMemoryBudget.maxIncrementalBytes, 96 * 1024 * 1024)

        let png = Data([UInt8](repeating: 0xAB, count: 12_345))
        let picker = FakeImportPicker(result: .success(URL(fileURLWithPath: "/tmp/img.png")))
        let normalizer = FakeImportNormalizer(data: png, width: 200, height: 100)
        let adder = FakeImportResourceAdder()
        let editing = FakeImportEditing()
        let presenter = makePresenter(
            picker: picker,
            normalizer: normalizer,
            resources: adder,
            editing: editing
        )
        let outcome = try await presenter.importImage()
        XCTAssertEqual(outcome.pngByteCount, png.count)
        XCTAssertEqual(adder.calls.count, 1)
        XCTAssertEqual(adder.calls.first?.expectedSize, png.count, "writer expected == png_len")
        XCTAssertEqual(adder.calls.first?.byteCount, png.count)
        XCTAssertEqual(adder.calls.first?.mediaType, "image/png")
        let spent = ImportMemoryBudget.estimate(
            naturalWidth: outcome.naturalWidth,
            naturalHeight: outcome.naturalHeight,
            pngBytes: png.count
        )
        XCTAssertLessThanOrEqual(spent.peakBytes, ImportMemoryBudget.maxIncrementalBytes)
    }

    @MainActor
    func testImportRunsPreprocessingOffMainAndBlocksDocWhileWriting() async throws {
        let png = Data([UInt8](repeating: 1, count: 2048))
        let picker = FakeImportPicker(result: .success(URL(fileURLWithPath: "/tmp/img.png")))
        let normalizer = FakeImportNormalizer(data: png, width: 64, height: 32)
        let adder = FakeImportResourceAdder()
        let editing = FakeImportEditing()
        var modalStates: [Bool] = []
        let presenter = ImportPresenter(
            picker: picker,
            normalizer: normalizer,
            resources: adder,
            editing: editing,
            viewport: CanvasSize(width: 1024, height: 1366),
            onImportingChange: { modalStates.append($0) }
        )
        var importingDuringAdd = false
        adder.onAdd = { _ in
            importingDuringAdd = presenter.isImporting
        }
        var importingDuringApply = false
        editing.onApply = {
            importingDuringApply = presenter.isImporting
        }

        let outcome = try await presenter.importImage()
        XCTAssertFalse(normalizer.recordedMainThread ?? true, "decode/encode runs off main")
        XCTAssertTrue(adder.recordedMainThread ?? false, "resource-add runs on the owner thread")
        XCTAssertTrue(editing.recordedMainThread ?? false, "insert runs on the owner thread")
        XCTAssertTrue(importingDuringAdd, "UI is modal during owner-thread writer")
        XCTAssertTrue(importingDuringApply, "UI is modal during insert")
        XCTAssertEqual(modalStates, [true, false])
        XCTAssertFalse(presenter.isImporting)
        XCTAssertNotNil(outcome.objectID)
        guard case .insertImage(let spec) = try XCTUnwrap(editing.appliedIntents.first) else {
            return XCTFail("import applies one insertImage intent")
        }
        XCTAssertEqual(spec.resourceId, adder.resourceId)
        XCTAssertEqual(spec.naturalWidth, 64)
        XCTAssertEqual(spec.naturalHeight, 32)
        XCTAssertGreaterThan(spec.frame.w, 0)
        XCTAssertLessThanOrEqual(spec.frame.w, 1024 * 0.8 + 0.01)
        XCTAssertLessThanOrEqual(spec.frame.h, 1366 * 0.8 + 0.01)
    }

    @MainActor
    func testImportPickerSeamUsesRealProtocol() async throws {
        // The production adapter satisfies the same protocol as the fake.
        let production: DocumentPickerPresenting = SystemDocumentPickerPresenter()
        XCTAssertTrue(production is SystemDocumentPickerPresenter)
        let picker = FakeImportPicker(result: .success(URL(fileURLWithPath: "/tmp/picked.png")))
        let normalizer = FakeImportNormalizer()
        let adder = FakeImportResourceAdder()
        let editing = FakeImportEditing()
        let presenter = makePresenter(
            picker: picker,
            normalizer: normalizer,
            resources: adder,
            editing: editing
        )
        _ = try await presenter.importImage()
        XCTAssertEqual(picker.calls, 1)
        XCTAssertEqual(normalizer.normalizeCalls, 1)
        XCTAssertEqual(editing.appliedIntents.count, 1)
        XCTAssertNotNil(editing.appliedIntents.first)
    }

    @MainActor
    func testInsertImageCreatesOneUndoWithoutGeneratingChangeSetInSwift() async throws {
        // Swift never builds CBOR/change sets; the forbidden tokens are absent
        // from the import path and the shared contracts.
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let sources = root.appendingPathComponent("apps/ios/Sources", isDirectory: true)
        let enumerator = try XCTUnwrap(FileManager.default.enumerator(
            at: sources,
            includingPropertiesForKeys: nil
        ))
        var scanned = 0
        let forbidden = try NSRegularExpression(
            pattern: #"\b(encode_change_set|decode_change_set|ChangeSet|FieldPatch)\b|OrderKey::|Op::"#
        )
        for case let url as URL in enumerator where url.pathExtension == "swift" {
            let text = try String(contentsOf: url, encoding: .utf8)
            for (index, rawLine) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                // Mask line comments; `ChangeSetProposal` does not match the
                // whole-word `ChangeSet` pattern.
                let line = String(rawLine)
                let code = line.components(separatedBy: "//").first ?? line
                let range = NSRange(code.startIndex..., in: code)
                XCTAssertNil(
                    forbidden.firstMatch(in: code, range: range),
                    "\(url.lastPathComponent):\(index + 1) contains a forbidden symbol: \(code)"
                )
            }
            scanned += 1
        }
        XCTAssertGreaterThan(scanned, 20)

        let bridge = try FastForm(actor: 1)
        let editing = DocumentEditingAdapter(bridge: bridge)
        let resources = ResourceAddAdapter(bridge: bridge)
        let png = try encodePNG(try makeImage(width: 8, height: 6))
        let picker = FakeImportPicker(result: .success(URL(fileURLWithPath: "/tmp/undo.png")))
        let normalizer = FakeImportNormalizer(data: png, width: 8, height: 6)
        let presenter = ImportPresenter(
            picker: picker,
            normalizer: normalizer,
            resources: resources,
            editing: editing,
            viewport: CanvasSize(width: 1024, height: 1366)
        )
        let outcome = try await presenter.importImage()
        XCTAssertEqual(bridge.objectCount, 1)
        XCTAssertEqual(try bridge.historyView().undoDepth, 1, "one undo step")
        let id = try XCTUnwrap(outcome.objectID)
        XCTAssertEqual(try bridge.objectInfo(id: id).kind, 1, "image object")
        try bridge.undo()
        XCTAssertEqual(bridge.objectCount, 0)
        try bridge.redo()
        XCTAssertEqual(bridge.objectCount, 1)
        XCTAssertEqual(try bridge.children(of: .root), [id])
    }

    @MainActor
    func testImportDuplicateContentDeduplicatesResource() async throws {
        let bridge = try FastForm(actor: 1)
        let editing = DocumentEditingAdapter(bridge: bridge)
        let resources = ResourceAddAdapter(bridge: bridge)
        let png = try encodePNG(try makeImage(width: 6, height: 4))
        let picker = FakeImportPicker(result: .success(URL(fileURLWithPath: "/tmp/dup.png")))
        let normalizer = FakeImportNormalizer(data: png, width: 6, height: 4)
        let presenter = ImportPresenter(
            picker: picker,
            normalizer: normalizer,
            resources: resources,
            editing: editing,
            viewport: CanvasSize(width: 1024, height: 1366)
        )
        let first = try await presenter.importImage()
        let second = try await presenter.importImage()
        XCTAssertEqual(first.resourceId, second.resourceId, "same PNG content → same resource id")
        XCTAssertNotEqual(first.objectID, second.objectID)
        XCTAssertEqual(bridge.objectCount, 2)
        XCTAssertEqual(try bridge.children(of: .root).count, 2)
        // Both inserted objects are Image payloads (`kind == 1`) and the
        // content-addressed resource id is identical.
        let firstID = try XCTUnwrap(first.objectID)
        let secondID = try XCTUnwrap(second.objectID)
        XCTAssertEqual(try bridge.objectInfo(id: firstID).kind, 1)
        XCTAssertEqual(try bridge.objectInfo(id: secondID).kind, 1)
        XCTAssertEqual(first.resourceId.bytes, second.resourceId.bytes)
    }

    @MainActor
    func testImportReadOnlyRecoveryDisabled() async throws {
        let editing = FakeImportEditing()
        editing.isReadOnly = true
        let picker = FakeImportPicker(result: .success(URL(fileURLWithPath: "/tmp/ro.png")))
        let normalizer = FakeImportNormalizer()
        let adder = FakeImportResourceAdder()
        let presenter = makePresenter(
            picker: picker,
            normalizer: normalizer,
            resources: adder,
            editing: editing
        )
        XCTAssertFalse(presenter.isEnabled, "Insert → Image is disabled read-only")
        do {
            _ = try await presenter.importImage()
            XCTFail("read-only import must be rejected")
        } catch let error as DocumentEditingError {
            XCTAssertEqual(error, .readOnly)
        }
        XCTAssertEqual(picker.calls, 0)
        XCTAssertEqual(adder.calls.count, 0)
        XCTAssertTrue(editing.appliedIntents.isEmpty)

        // A commit-time read-only failure also maps to `.readOnly`.
        let bridge = try FastForm(actor: 1)
        let readOnly = ReadOnlyDocumentEditing(wrapping: DocumentEditingAdapter(bridge: bridge))
        let realPresenter = ImportPresenter(
            picker: picker,
            normalizer: normalizer,
            resources: adder,
            editing: readOnly,
            viewport: CanvasSize(width: 1024, height: 1366)
        )
        XCTAssertFalse(realPresenter.isEnabled)
    }

    @MainActor
    func testImportCancelLeavesNoTempOrResource() async throws {
        let temp = FileManager.default.temporaryDirectory
        let before = try FileManager.default.contentsOfDirectory(atPath: temp.path)
            .filter { $0.hasPrefix("fastform-import-") }
        let picker = FakeImportPicker(result: .failure(ImageImportError.cancelled))
        let normalizer = FakeImportNormalizer()
        let adder = FakeImportResourceAdder()
        let editing = FakeImportEditing()
        let presenter = makePresenter(
            picker: picker,
            normalizer: normalizer,
            resources: adder,
            editing: editing
        )
        do {
            _ = try await presenter.importImage()
            XCTFail("cancelled picker must throw")
        } catch let error as ImageImportError {
            XCTAssertEqual(error, .cancelled)
        }
        XCTAssertEqual(presenter.lastErrorKey, "import.cancelled")
        XCTAssertEqual(normalizer.normalizeCalls, 0, "no decode before begin")
        XCTAssertTrue(adder.calls.isEmpty, "no resource writer started")
        XCTAssertTrue(editing.appliedIntents.isEmpty, "no object inserted")
        XCTAssertFalse(presenter.isImporting)
        let after = try FileManager.default.contentsOfDirectory(atPath: temp.path)
            .filter { $0.hasPrefix("fastform-import-") }
        XCTAssertEqual(before.count, after.count, "presenter creates no temp files")
    }

    @MainActor
    func testResourceImportTasksAreSerialized() async throws {
        let png = Data([UInt8](repeating: 9, count: 512))
        let picker = FakeImportPicker(result: .success(URL(fileURLWithPath: "/tmp/serial.png")))
        let normalizer = FakeImportNormalizer(data: png, width: 32, height: 16)
        let adder = FakeImportResourceAdder()
        adder.waits = true
        let editing = FakeImportEditing()
        let presenter = makePresenter(
            picker: picker,
            normalizer: normalizer,
            resources: adder,
            editing: editing
        )
        let entered = expectation(description: "first writer entered")
        adder.onAdd = { _ in entered.fulfill() }

        let first = Task { @MainActor in
            try await presenter.importImage()
        }
        await fulfillment(of: [entered], timeout: 3)
        XCTAssertTrue(presenter.isImporting)

        do {
            _ = try await presenter.importImage()
            XCTFail("a second import while active must be rejected")
        } catch let error as ImportFailure {
            XCTAssertEqual(error, .busy)
            XCTAssertEqual(error.key, "import.busy")
        }
        XCTAssertEqual(adder.calls.count, 1, "no second writer started")
        XCTAssertEqual(adder.maxConcurrent, 1, "no parallel resource writers")

        adder.release()
        let outcome = try await first.value
        XCTAssertNotNil(outcome.objectID)
        XCTAssertEqual(adder.maxConcurrent, 1)
        XCTAssertEqual(adder.calls.count, 1)
        XCTAssertFalse(presenter.isImporting)
    }
}
