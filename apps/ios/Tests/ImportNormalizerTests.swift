import CoreGraphics
import Foundation
import ImageIO
import XCTest
@testable import FastFormDemo

/// Host-proxy test for the ImageIO import normalizer
/// (`design/50 §8.4`). The simulator/device `.fileImporter` path remains `[Д]`.
final class ImportNormalizerTests: XCTestCase {
    private final class FakePicker: DocumentPickerPresenting {
        let url: URL

        init(url: URL) {
            self.url = url
        }

        @MainActor
        func pickImage() async throws -> URL {
            url
        }
    }

    private func writeTemp(_ data: Data, suffix: String) throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("fastform-import-\(UUID().uuidString).\(suffix)")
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

    private func makeTestImage(width: Int, height: Int, leftRed: Bool) throws -> CGImage {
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
        if leftRed {
            context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
            context.fill(CGRect(x: 0, y: 0, width: width / 2, height: height))
            context.setFillColor(CGColor(red: 0, green: 0, blue: 1, alpha: 1))
            context.fill(CGRect(x: width / 2, y: 0, width: width / 2, height: height))
        } else {
            context.setFillColor(CGColor(red: 0, green: 1, blue: 0, alpha: 1))
            context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        }
        return try XCTUnwrap(context.makeImage())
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
            kCGImageDestinationLossyCompressionQuality: 1.0,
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

    private func pixel(_ image: CGImage, x: Int, y: Int) throws -> (UInt8, UInt8, UInt8) {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        var bytes = [UInt8](repeating: 0, count: 4)
        let context = try XCTUnwrap(CGContext(
            data: &bytes,
            width: 1,
            height: 1,
            bitsPerComponent: 8,
            bytesPerRow: 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.draw(image, in: CGRect(x: -x, y: -(image.height - 1 - y), width: image.width, height: image.height))
        return (bytes[0], bytes[1], bytes[2])
    }

    @MainActor
    func testImportNormalizerStripsMetadataAndOrientation() async throws {
        let normalizer = ImageImportNormalizer()

        // Orientation 6 (rotate 90° CW) turns a 4x2 image into 2x4.
        let source = try makeTestImage(width: 4, height: 2, leftRed: true)
        let jpeg = try encodeJPEGWithMetadata(source)
        let jpegURL = try writeTemp(jpeg, suffix: "jpg")
        defer { try? FileManager.default.removeItem(at: jpegURL) }

        let picker = FakePicker(url: jpegURL)
        let picked = try await picker.pickImage()
        XCTAssertEqual(picked, jpegURL, "the fake picker drives the host path")

        let png = try normalizer.normalize(inputURL: picked)
        XCTAssertEqual(Array(png.prefix(8)), [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        let chunks = pngChunkTypes(png)
        XCTAssertTrue(chunks.contains("IHDR"))
        XCTAssertTrue(chunks.contains("IDAT"))
        XCTAssertTrue(chunks.contains("IEND"))
        for forbidden in ["eXIf", "iCCP", "tEXt", "zTXt", "iTXt", "gPS ", "gAMA"] {
            XCTAssertFalse(chunks.contains(forbidden), "metadata chunk \(forbidden) must be stripped")
        }

        let natural = try normalizer.naturalSize(ofPNG: png)
        XCTAssertEqual(natural.width, 2, "EXIF orientation is applied to natural width")
        XCTAssertEqual(natural.height, 4, "EXIF orientation is applied to natural height")

        let decodedSource = try XCTUnwrap(CGImageSourceCreateWithData(png as CFData, nil))
        let decoded = try XCTUnwrap(CGImageSourceCreateImageAtIndex(decodedSource, 0, nil))
        XCTAssertEqual(decoded.width, 2)
        XCTAssertEqual(decoded.height, 4)
        let top = try pixel(decoded, x: 0, y: 0)
        let bottom = try pixel(decoded, x: 0, y: 3)
        XCTAssertGreaterThan(Int(top.0), 200, "rotated left half is red at the top")
        XCTAssertLessThan(Int(top.2), 60)
        XCTAssertGreaterThan(Int(bottom.2), 200, "rotated right half is blue at the bottom")
        XCTAssertLessThan(Int(bottom.0), 60)

        // Input limit is enforced before decode (16 MiB).
        let oversized = Data(count: ImageImportNormalizer.maxInputBytes + 1)
        let oversizedURL = try writeTemp(oversized, suffix: "png")
        defer { try? FileManager.default.removeItem(at: oversizedURL) }
        XCTAssertThrowsError(try normalizer.normalize(inputURL: oversizedURL)) { error in
            XCTAssertEqual(error as? ImageImportError, .tooLarge)
        }

        // Side limit is enforced from ImageIO properties before decoding (>8192).
        let wide = try makeTestImage(width: 8200, height: 1, leftRed: false)
        let wideURL = try writeTemp(try encodePNG(wide), suffix: "png")
        defer { try? FileManager.default.removeItem(at: wideURL) }
        XCTAssertThrowsError(try normalizer.normalize(inputURL: wideURL)) { error in
            XCTAssertEqual(error as? ImageImportError, .tooLarge)
        }

        // Pixel limit is enforced before decoding (4_000_000 px).
        let large = try makeTestImage(width: 2500, height: 1800, leftRed: false)
        let largeURL = try writeTemp(try encodePNG(large), suffix: "png")
        defer { try? FileManager.default.removeItem(at: largeURL) }
        XCTAssertThrowsError(try normalizer.normalize(inputURL: largeURL)) { error in
            XCTAssertEqual(error as? ImageImportError, .tooLarge)
        }

        // Unsupported content is rejected by content type, not extension.
        let textURL = try writeTemp(Data("not an image".utf8), suffix: "png")
        defer { try? FileManager.default.removeItem(at: textURL) }
        XCTAssertThrowsError(try normalizer.normalize(inputURL: textURL)) { error in
            XCTAssertEqual(error as? ImageImportError, .unsupportedType)
        }
    }
}
