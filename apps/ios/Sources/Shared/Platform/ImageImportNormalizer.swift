import CoreGraphics
import Foundation
import ImageIO

/// ImageIO normalizer for live image import (`design/50 §8.4`).
///
/// Type is detected from content, never from the file extension. Limits are
/// checked from ImageIO properties before decoding:
/// - input ≤ `maxInputBytes` (16 MiB)
/// - side ≤ `maxSide` (8192)
/// - pixels ≤ `maxPixels` (4 000 000)
/// - output PNG ≤ `maxPngBytes` (24 MiB)
///
/// Decoding applies the EXIF orientation; re-encoding to PNG drops EXIF, GPS,
/// ICC and all other metadata. No temporary files are created and the network
/// is never used. The file is UIKit-free so the host proxy test can run it.
final class ImageImportNormalizer: ImageImportNormalizing, @unchecked Sendable {
    static let maxInputBytes = 16 * 1024 * 1024
    static let maxSide: UInt32 = 8192
    static let maxPixels: UInt64 = 4_000_000
    static let maxPngBytes = 24 * 1024 * 1024

    private static let supportedTypes: Set<String> = [
        "public.png",
        "public.jpeg",
        "public.heic",
        "org.webmproject.webp",
    ]
    private static let pngSignature: [UInt8] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
    ]

    private let queue = DispatchQueue(
        label: "dev.fastform.image-import.normalize",
        qos: .utility
    )

    /// Normalizes a picked file with security-scoped access wrapped in
    /// `defer`. Runs the ImageIO pipeline off the main thread when called
    /// through `normalizeOffMain`.
    func normalize(inputURL: URL) throws -> Data {
        let accessing = inputURL.startAccessingSecurityScopedResource()
        defer {
            if accessing {
                inputURL.stopAccessingSecurityScopedResource()
            }
        }
        if let size = (try? inputURL.resourceValues(forKeys: [.fileSizeKey]))?.fileSize,
           size > Self.maxInputBytes {
            throw ImageImportError.tooLarge
        }
        let data: Data
        do {
            data = try Data(contentsOf: inputURL, options: [.mappedIfSafe])
        } catch {
            throw ImageImportError.decodeFailed
        }
        return try normalize(data: data)
    }

    /// Runs `normalize(inputURL:)` on the utility queue.
    func normalizeOffMain(inputURL: URL) async throws -> Data {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                do {
                    continuation.resume(returning: try self.normalize(inputURL: inputURL))
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    /// Normalizes in-memory image bytes; the host test uses this through a
    /// temporary file URL.
    func normalize(data: Data) throws -> Data {
        guard data.count <= Self.maxInputBytes else {
            throw ImageImportError.tooLarge
        }
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let typeRef = CGImageSourceGetType(source)
        else {
            throw ImageImportError.unsupportedType
        }
        let type = typeRef as String
        guard Self.supportedTypes.contains(type) else {
            throw ImageImportError.unsupportedType
        }
        guard let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil)
            as? [String: Any],
              let widthNumber = properties[kCGImagePropertyPixelWidth as String] as? NSNumber,
              let heightNumber = properties[kCGImagePropertyPixelHeight as String] as? NSNumber
        else {
            throw ImageImportError.decodeFailed
        }
        let width = widthNumber.uint64Value
        let height = heightNumber.uint64Value
        guard width > 0, height > 0 else {
            throw ImageImportError.decodeFailed
        }
        guard max(width, height) <= UInt64(Self.maxSide) else {
            throw ImageImportError.tooLarge
        }
        guard width <= UInt64.max / height, width * height <= Self.maxPixels else {
            throw ImageImportError.tooLarge
        }
        let orientation = (
            properties[kCGImagePropertyOrientation as String] as? NSNumber
        )?.intValue ?? 1
        guard (1...8).contains(orientation) else {
            throw ImageImportError.decodeFailed
        }
        let swapped = (5...8).contains(orientation)
        let orientedWidth = Int(swapped ? height : width)
        let orientedHeight = Int(swapped ? width : height)

        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: Int(max(width, height)),
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let decoded = CGImageSourceCreateThumbnailAtIndex(
            source,
            0,
            options as CFDictionary
        ) else {
            throw ImageImportError.decodeFailed
        }
        guard decoded.width == orientedWidth, decoded.height == orientedHeight else {
            throw ImageImportError.decodeFailed
        }
        let pixels = try normalizePixels(
            decoded,
            width: orientedWidth,
            height: orientedHeight
        )
        let encoded = try encodePNG(pixels)
        let png = try Self.stripMetadataChunks(encoded)
        guard png.count <= Self.maxPngBytes else {
            throw ImageImportError.tooLarge
        }
        return png
    }

    func naturalSize(ofPNG data: Data) throws -> (width: UInt32, height: UInt32) {
        let bytes = [UInt8](data)
        guard bytes.count >= 24,
              Array(bytes.prefix(8)) == Self.pngSignature,
              Array(bytes[12..<16]) == Array("IHDR".utf8)
        else {
            throw ImageImportError.decodeFailed
        }
        let width = Self.readUInt32(bytes, at: 16)
        let height = Self.readUInt32(bytes, at: 20)
        guard width > 0, height > 0 else {
            throw ImageImportError.decodeFailed
        }
        return (width, height)
    }

    // MARK: - Helpers

    /// Re-draws the decoded image into a fresh sRGB bitmap and encodes that
    /// copy, discarding any embedded ICC profile and metadata.
    private func normalizePixels(
        _ image: CGImage,
        width: Int,
        height: Int
    ) throws -> CGImage {
        guard let colorSpace = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(
                  data: nil,
                  width: width,
                  height: height,
                  bitsPerComponent: 8,
                  bytesPerRow: width * 4,
                  space: colorSpace,
                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
              )
        else {
            throw ImageImportError.decodeFailed
        }
        context.interpolationQuality = .none
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let normalized = context.makeImage() else {
            throw ImageImportError.decodeFailed
        }
        return normalized
    }

    private func encodePNG(_ image: CGImage) throws -> Data {
        let output = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(
            output,
            "public.png" as CFString,
            1,
            nil
        ) else {
            throw ImageImportError.decodeFailed
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else {
            throw ImageImportError.decodeFailed
        }
        return output as Data
    }

    /// Keeps only the PNG data chunks (`IHDR`, `PLTE`, `tRNS`, `IDAT`,
    /// `IEND`) so no ancillary metadata (EXIF, ICC, text, gamma) survives the
    /// re-encode. Chunk bytes and CRCs are copied unchanged.
    private static func stripMetadataChunks(_ data: Data) throws -> Data {
        let bytes = [UInt8](data)
        guard bytes.count >= 8, Array(bytes.prefix(8)) == pngSignature else {
            throw ImageImportError.decodeFailed
        }
        let allowed: Set<String> = ["IHDR", "PLTE", "tRNS", "IDAT", "IEND"]
        var output = Array(bytes.prefix(8))
        var offset = 8
        var sawIHDR = false
        var sawIEND = false
        while offset + 12 <= bytes.count {
            let length = Int(readUInt32(bytes, at: offset))
            let typeEnd = offset + 8
            guard typeEnd <= bytes.count, length >= 0,
                  length <= bytes.count - typeEnd - 4
            else {
                throw ImageImportError.decodeFailed
            }
            let typeBytes = bytes[(offset + 4)..<typeEnd]
            let type = String(bytes: typeBytes, encoding: .ascii) ?? ""
            let chunkEnd = typeEnd + length + 4
            if allowed.contains(type) {
                if type == "IHDR" { sawIHDR = true }
                if type == "IEND" { sawIEND = true }
                output.append(contentsOf: bytes[offset..<chunkEnd])
            }
            offset = chunkEnd
            if sawIEND { break }
        }
        guard sawIHDR, sawIEND, offset == bytes.count else {
            throw ImageImportError.decodeFailed
        }
        return Data(output)
    }

    private static func readUInt32(_ bytes: [UInt8], at offset: Int) -> UInt32 {
        UInt32(bytes[offset]) << 24
            | UInt32(bytes[offset + 1]) << 16
            | UInt32(bytes[offset + 2]) << 8
            | UInt32(bytes[offset + 3])
    }
}
