import Foundation
import ImageIO

/// ImageIO normalizer for live image import (`design/50 §8.4`).
///
/// Stub for the Task 5 red commit; the normalization pipeline lands in the
/// feature commit.
final class ImageImportNormalizer: ImageImportNormalizing {
    static let maxInputBytes = 16 * 1024 * 1024
    static let maxSide: UInt32 = 8192
    static let maxPixels: UInt64 = 4_000_000
    static let maxPngBytes = 24 * 1024 * 1024

    func normalize(inputURL: URL) throws -> Data {
        _ = inputURL
        throw ImageImportError.unsupportedType
    }

    func naturalSize(ofPNG data: Data) throws -> (width: UInt32, height: UInt32) {
        _ = data
        throw ImageImportError.decodeFailed
    }
}
