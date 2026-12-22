import Combine
import Foundation

/// Closed import failure vocabulary owned by the presenter
/// (`design/50 §8.4`). ImageIO failures keep their `ImageImportError` cases.
enum ImportFailure: Error, Equatable, Sendable {
    case busy
    case failed

    var key: I18nKey {
        switch self {
        case .busy: "import.busy"
        case .failed: "import.failed"
        }
    }
}

/// One successful live image import.
struct ImportOutcome: Equatable, Sendable {
    var resourceId: ResourceIdRef
    var receipt: EditReceipt
    var frame: RectRef
    var naturalWidth: UInt32
    var naturalHeight: UInt32
    var pngByteCount: Int

    var objectID: ObjIdRef? { receipt.ids.first }
}

/// Static incremental-memory model for the import pipeline (`design/50 §8.4`,
/// M5-D8). The cap is 96 MiB: off-main decode/encode peaks at ≤80 MiB and the
/// owner-thread writer + finish at ≤48 MiB.
struct ImportMemoryBudget: Equatable, Sendable {
    static let maxIncrementalBytes = 96 * 1024 * 1024
    static let maxInputBytes = 16 * 1024 * 1024
    static let maxPngBytes = 24 * 1024 * 1024
    static let maxPixels: UInt64 = 4_000_000
    static let transientBytes = 16 * 1024 * 1024
    static let serviceBytes = 8 * 1024 * 1024

    var inputBytes: Int
    var decodedBytes: Int
    var transientBytes: Int
    var pngBytes: Int
    var writerBytes: Int

    /// Off-main phase: input + RGBA decode + ImageIO transients + PNG output +
    /// service headroom.
    var offMainPeakBytes: Int {
        inputBytes + decodedBytes + transientBytes + pngBytes + Self.serviceBytes
    }

    /// Owner-thread phase: PNG data + the preallocated writer buffer (moved
    /// into `add_resource` without a second copy).
    var ownerPeakBytes: Int {
        pngBytes + writerBytes
    }

    var peakBytes: Int { max(offMainPeakBytes, ownerPeakBytes) }

    var withinCap: Bool {
        peakBytes <= Self.maxIncrementalBytes
            && inputBytes <= Self.maxInputBytes
            && pngBytes <= Self.maxPngBytes
    }

    /// Upper-bound estimate for one image. `decodedBytes` assumes RGBA8
    /// (`pixels × 4`) capped by the input/output format limits.
    static func estimate(
        naturalWidth: UInt32,
        naturalHeight: UInt32,
        pngBytes: Int,
        inputBytes: Int? = nil
    ) -> ImportMemoryBudget {
        let pixels = UInt64(naturalWidth) * UInt64(naturalHeight)
        let decoded = Int(min(pixels * 4, UInt64(maxPngBytes)))
        let input = min(inputBytes ?? maxInputBytes, maxInputBytes)
        return ImportMemoryBudget(
            inputBytes: input,
            decodedBytes: decoded,
            transientBytes: transientBytes,
            pngBytes: pngBytes,
            writerBytes: pngBytes
        )
    }
}

/// Live image import coordinator (`design/50 §8.4`, `§10.3`).
///
/// The picker, ImageIO normalizer, owner-thread resource-add writer and
/// document editing are injected as neutral `Shared/Contracts` protocols; this
/// presenter never touches FFI. Imports are strictly serialized: one active
/// import at a time, preprocessing runs off the main thread, and only the
/// resource-add state machine plus the single `insertImage` apply run on the
/// owner thread.
@MainActor
final class ImportPresenter: ObservableObject {
    @Published private(set) var isImporting = false
    @Published private(set) var lastErrorKey: I18nKey?

    let picker: DocumentPickerPresenting
    let normalizer: ImageImportNormalizing
    let resources: DocumentResourceAdding
    let editing: DocumentEditing
    let viewport: CanvasSize
    let queue: DispatchQueue
    /// Mirrors `isImporting` into the screen's `UiState.importing`.
    var onImportingChange: ((Bool) -> Void)?

    init(
        picker: DocumentPickerPresenting,
        normalizer: ImageImportNormalizing,
        resources: DocumentResourceAdding,
        editing: DocumentEditing,
        viewport: CanvasSize = CanvasSize(width: 1024, height: 1366),
        queue: DispatchQueue = DispatchQueue(
            label: "dev.fastform.image-import.normalize",
            qos: .utility
        ),
        onImportingChange: ((Bool) -> Void)? = nil
    ) {
        self.picker = picker
        self.normalizer = normalizer
        self.resources = resources
        self.editing = editing
        self.viewport = viewport
        self.queue = queue
        self.onImportingChange = onImportingChange
    }

    /// The Insert → Image command is disabled in read-only recovery.
    var isEnabled: Bool { !editing.isReadOnly }

    private struct NormalizedImage: Sendable {
        var data: Data
        var width: UInt32
        var height: UInt32
    }

    /// Picks, normalizes, adds the resource and inserts one `Image` object.
    ///
    /// Throws `DocumentEditingError.readOnly`, `ImportFailure.busy`,
    /// `ImportFailure.failed` or an `ImageImportError`.
    func importImage() async throws -> ImportOutcome {
        guard !editing.isReadOnly else {
            lastErrorKey = "import.failed"
            throw DocumentEditingError.readOnly
        }
        guard !isImporting else {
            lastErrorKey = ImportFailure.busy.key
            throw ImportFailure.busy
        }
        isImporting = true
        onImportingChange?(true)
        defer {
            isImporting = false
            onImportingChange?(false)
        }
        lastErrorKey = nil

        let url: URL
        do {
            url = try await picker.pickImage()
        } catch let error as ImageImportError {
            lastErrorKey = error.key
            throw error
        } catch {
            lastErrorKey = ImageImportError.cancelled.key
            throw ImageImportError.cancelled
        }

        let normalized: NormalizedImage
        do {
            normalized = try await Self.normalizeOffMain(
                normalizer,
                inputURL: url,
                queue: queue
            )
        } catch let error as ImageImportError {
            lastErrorKey = error.key
            throw error
        } catch {
            lastErrorKey = ImageImportError.decodeFailed.key
            throw ImageImportError.decodeFailed
        }
        guard !normalized.data.isEmpty,
              normalized.data.count <= ImageImportNormalizer.maxPngBytes
        else {
            lastErrorKey = ImageImportError.tooLarge.key
            throw ImageImportError.tooLarge
        }
        let budget = ImportMemoryBudget.estimate(
            naturalWidth: normalized.width,
            naturalHeight: normalized.height,
            pngBytes: normalized.data.count
        )
        guard budget.withinCap else {
            lastErrorKey = ImageImportError.tooLarge.key
            throw ImageImportError.tooLarge
        }

        let resourceId: ResourceIdRef
        do {
            resourceId = try await resources.addResource(
                mediaType: "image/png",
                data: normalized.data,
                expectedSize: normalized.data.count
            )
        } catch let error as ImageImportError {
            lastErrorKey = error.key
            throw error
        } catch {
            lastErrorKey = ImportFailure.failed.key
            throw ImportFailure.failed
        }

        let frame = Self.placementFrame(
            naturalWidth: normalized.width,
            naturalHeight: normalized.height,
            viewport: viewport
        )
        let spec = ImageInsertSpec(
            resourceId: resourceId,
            naturalWidth: normalized.width,
            naturalHeight: normalized.height,
            frame: frame,
            sampling: 1
        )
        do {
            let receipt = try editing.apply(.insertImage(spec))
            lastErrorKey = nil
            return ImportOutcome(
                resourceId: resourceId,
                receipt: receipt,
                frame: frame,
                naturalWidth: normalized.width,
                naturalHeight: normalized.height,
                pngByteCount: normalized.data.count
            )
        } catch DocumentEditingError.readOnly {
            lastErrorKey = "import.failed"
            throw DocumentEditingError.readOnly
        } catch {
            lastErrorKey = ImportFailure.failed.key
            throw ImportFailure.failed
        }
    }

    /// Decode/encode runs on the utility queue, never on the main thread.
    private nonisolated static func normalizeOffMain(
        _ normalizer: ImageImportNormalizing,
        inputURL: URL,
        queue: DispatchQueue
    ) async throws -> NormalizedImage {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                do {
                    let png = try normalizer.normalize(inputURL: inputURL)
                    let natural = try normalizer.naturalSize(ofPNG: png)
                    continuation.resume(
                        returning: NormalizedImage(
                            data: png,
                            width: natural.width,
                            height: natural.height
                        )
                    )
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    /// Centers the image in the visible viewport, natural pixels at 1 pt per
    /// pixel scaled down to at most 80% of the viewport, preserving aspect.
    static func placementFrame(
        naturalWidth: UInt32,
        naturalHeight: UInt32,
        viewport: CanvasSize
    ) -> RectRef {
        let naturalW = Float(max(naturalWidth, 1))
        let naturalH = Float(max(naturalHeight, 1))
        let viewW = max(viewport.width, 1)
        let viewH = max(viewport.height, 1)
        let maxW = viewW * 0.8
        let maxH = viewH * 0.8
        let scale = min(1, maxW / naturalW, maxH / naturalH)
        let width = max(1, naturalW * scale)
        let height = max(1, naturalH * scale)
        return RectRef(
            x: (viewW - width) / 2,
            y: (viewH - height) / 2,
            w: width,
            h: height
        )
    }
}
