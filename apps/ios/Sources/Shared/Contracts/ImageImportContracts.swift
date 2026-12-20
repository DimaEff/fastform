import Foundation

/// Insert specs, import errors and seams for live image import
/// (`design/50 §8.1`, `§8.3`, `§8.4`). Neutral Contracts DTOs only.

/// A 32-byte BLAKE3 content address.
struct ResourceIdRef: Equatable, Hashable, Sendable {
    var bytes: [UInt8]

    init(bytes: [UInt8] = [UInt8](repeating: 0, count: 32)) {
        self.bytes = bytes
    }
}

/// One `Image` insert request (`design/50 §8.3`).
struct ImageInsertSpec: Equatable, Sendable {
    var resourceId: ResourceIdRef
    var naturalWidth: UInt32
    var naturalHeight: UInt32
    var frame: RectRef
    /// `0` nearest | `1` linear | `2` mipmap.
    var sampling: Int

    init(
        resourceId: ResourceIdRef,
        naturalWidth: UInt32,
        naturalHeight: UInt32,
        frame: RectRef,
        sampling: Int
    ) {
        self.resourceId = resourceId
        self.naturalWidth = naturalWidth
        self.naturalHeight = naturalHeight
        self.frame = frame
        self.sampling = sampling
    }
}

/// One `Embedded` insert request (`design/50 §8.3`).
struct EmbeddedInsertSpec: Equatable, Sendable {
    var resourceId: ResourceIdRef
    var posterId: ResourceIdRef?
    var mediaType: String
    var naturalWidth: UInt32
    var naturalHeight: UInt32
    var frame: RectRef

    init(
        resourceId: ResourceIdRef,
        posterId: ResourceIdRef? = nil,
        mediaType: String,
        naturalWidth: UInt32,
        naturalHeight: UInt32,
        frame: RectRef
    ) {
        self.resourceId = resourceId
        self.posterId = posterId
        self.mediaType = mediaType
        self.naturalWidth = naturalWidth
        self.naturalHeight = naturalHeight
        self.frame = frame
    }
}

/// Closed import failure vocabulary mapped to `import.*` keys
/// (`design/50 §8.4`).
enum ImageImportError: Error, Equatable, Sendable {
    case unsupportedType
    case tooLarge
    case decodeFailed
    case cancelled

    var key: I18nKey {
        switch self {
        case .unsupportedType: "import.unsupported_type"
        case .tooLarge: "import.too_large"
        case .decodeFailed: "import.decode_failed"
        case .cancelled: "import.cancelled"
        }
    }
}

/// Real picker seam (`design/50 §8.4`). The production UIKit adapter lives in
/// `Shared/Platform/DocumentPicker.swift`; tests implement a fake.
protocol DocumentPickerPresenting {
    @MainActor func pickImage() async throws -> URL
}

/// Host-testable ImageIO normalizer boundary (`design/50 §8.4`).
protocol ImageImportNormalizing {
    /// Decodes the image with EXIF orientation applied and re-encodes it as a
    /// metadata-free PNG.
    func normalize(inputURL: URL) throws -> Data
    /// Reads oriented natural dimensions from a normalized PNG.
    func naturalSize(ofPNG data: Data) throws -> (width: UInt32, height: UInt32)
}
