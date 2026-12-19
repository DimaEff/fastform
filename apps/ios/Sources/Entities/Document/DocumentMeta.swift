import Foundation

/// A library document identity (a 16-byte UUID matching `ff_doc_clone`'s
/// `new_document_id` and the `<DocumentId>` thumbnail filename;
/// `design/48 §1.10`, `§2.6`).
struct DocumentId: Hashable, Sendable, CustomStringConvertible {
    let uuid: UUID

    init(_ uuid: UUID = UUID()) {
        self.uuid = uuid
    }

    init?(rawValue: String) {
        guard let uuid = UUID(uuidString: rawValue) else { return nil }
        self.uuid = uuid
    }

    var rawValue: String { uuid.uuidString }

    var description: String { rawValue }

    /// The 16 bytes passed to `ff_doc_clone`.
    var bytes: [UInt8] {
        withUnsafeBytes(of: uuid.uuid) { Array($0) }
    }
}

extension DocumentId: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self)
        guard let value = DocumentId(rawValue: raw) else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "invalid DocumentId `\(raw)`"
            )
        }
        self = value
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// The host-side `replica.json` payload written from `ff_doc_replica` and
/// passed back to `ff_doc_create_ex` (`design/48 §1.10`, `design/49 §7`).
struct DocumentReplica: Equatable, Hashable, Sendable {
    var actor: UInt64
    var nextSeq: UInt64
    var nextOp: UInt64

    init(actor: UInt64, nextSeq: UInt64 = 1, nextOp: UInt64 = 2) {
        self.actor = actor
        self.nextSeq = nextSeq
        self.nextOp = nextOp
    }

    /// False for an actor/counter combination `ff_doc_create_ex` rejects.
    var isValid: Bool {
        actor != 0
            && nextSeq != 0
            && nextOp != 0
            && nextSeq != UInt64.max
            && nextOp != UInt64.max
    }
}

extension DocumentReplica: Codable {
    private enum CodingKeys: String, CodingKey {
        case actor
        case nextSeq = "next_seq"
        case nextOp = "next_op"
    }

    /// The exact `replica.json` bytes: pretty-printed, sorted keys, trailing
    /// newline (`design/48 §2.13`).
    func jsonData() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        var data = try encoder.encode(self)
        data.append(0x0A)
        return data
    }

    static func decode(_ data: Data) throws -> DocumentReplica {
        try JSONDecoder().decode(DocumentReplica.self, from: data)
    }
}

/// Library metadata of one document (`design/48 §2.6`, `§2.13`).
///
/// The library is the source of truth; a thumbnail is valid only for the
/// generation it was rendered from (`thumbnailGeneration == generation`).
struct DocumentMeta: Equatable, Hashable, Sendable, Codable {
    static let maxRecent = 8
    static let defaultDisplayName = "Untitled board"
    static let documentsDirectoryName = "Documents"
    static let thumbnailsDirectoryName = "Thumbnails"
    static let replicaFileName = "replica.json"
    static let fileExtension = "fastform"

    var id: DocumentId
    var displayName: String
    var modifiedAt: Date
    var generation: UInt64
    var thumbnailGeneration: UInt64?

    init(
        id: DocumentId,
        displayName: String,
        modifiedAt: Date = Date(),
        generation: UInt64 = 0,
        thumbnailGeneration: UInt64? = nil
    ) {
        self.id = id
        self.displayName = Self.sanitizedDisplayName(displayName)
        self.modifiedAt = modifiedAt
        self.generation = generation
        self.thumbnailGeneration = thumbnailGeneration
    }

    /// A thumbnail is usable only when rendered for the current generation.
    var thumbnailIsValid: Bool { thumbnailGeneration == generation }

    mutating func invalidateThumbnail() {
        thumbnailGeneration = nil
    }

    mutating func markSaved(generation: UInt64, modifiedAt: Date) {
        self.generation = generation
        self.thumbnailGeneration = generation
        self.modifiedAt = modifiedAt
    }

    mutating func markMutated(generation: UInt64) {
        self.generation = generation
        if thumbnailGeneration != generation {
            thumbnailGeneration = nil
        }
    }

    /// Normalizes a display/file name; never empty and never contains path
    /// separators.
    static func sanitizedDisplayName(_ rawName: String) -> String {
        var name = rawName.trimmingCharacters(in: .whitespacesAndNewlines)
        if name.lowercased().hasSuffix(".\(fileExtension)") {
            name.removeLast(fileExtension.count + 1)
        }
        let replacements: [Character: Character] = ["/": "-", "\\": "-", ":": "-"]
        name = String(name.map { character in
            if character.unicodeScalars.allSatisfy({ $0.value < 0x20 || $0.value == 0x7F }) {
                return "-"
            }
            return replacements[character] ?? character
        })
        name = String(name.prefix(128)).trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty ? defaultDisplayName : name
    }

    var safeDisplayName: String { Self.sanitizedDisplayName(displayName) }

    // MARK: - Paths

    /// `<root>/Documents`.
    static func documentsDirectory(in root: URL) -> URL {
        root.appendingPathComponent(documentsDirectoryName, isDirectory: true)
    }

    /// `<root>/Documents/Thumbnails`.
    static func thumbnailsDirectory(in root: URL) -> URL {
        documentsDirectory(in: root).appendingPathComponent(
            thumbnailsDirectoryName,
            isDirectory: true
        )
    }

    /// `<root>/Documents/<DocumentId>`: the per-document directory holding
    /// the `.fastform` file and its adjacent `replica.json`.
    static func documentDirectory(in root: URL, id: DocumentId) -> URL {
        documentsDirectory(in: root).appendingPathComponent(id.rawValue, isDirectory: true)
    }

    /// `<root>/Documents/Thumbnails/<DocumentId>.png`.
    static func thumbnailURL(in root: URL, id: DocumentId) -> URL {
        thumbnailsDirectory(in: root).appendingPathComponent("\(id.rawValue).png")
    }

    func documentDirectoryURL(in root: URL) -> URL {
        Self.documentDirectory(in: root, id: id)
    }

    /// `<root>/Documents/<DocumentId>/<displayName>.fastform`.
    func documentFileURL(in root: URL) -> URL {
        documentDirectoryURL(in: root).appendingPathComponent(
            "\(safeDisplayName).\(Self.fileExtension)"
        )
    }

    /// `<root>/Documents/<DocumentId>/replica.json`.
    func replicaURL(in root: URL) -> URL {
        documentDirectoryURL(in: root).appendingPathComponent(Self.replicaFileName)
    }

    /// `<root>/Documents/Thumbnails/<DocumentId>.png`.
    func thumbnailURL(in root: URL) -> URL {
        Self.thumbnailURL(in: root, id: id)
    }

    /// Recent ordering: `modified desc`, at most `maxRecent` entries.
    static func sortedModifiedDesc(_ metas: [DocumentMeta]) -> [DocumentMeta] {
        metas.sorted { lhs, rhs in
            if lhs.modifiedAt != rhs.modifiedAt {
                return lhs.modifiedAt > rhs.modifiedAt
            }
            return lhs.id.rawValue < rhs.id.rawValue
        }
    }

    static func recent(
        from metas: [DocumentMeta],
        limit: Int = maxRecent
    ) -> [DocumentMeta] {
        Array(sortedModifiedDesc(metas).prefix(max(0, limit)))
    }
}

/// Offscreen thumbnail renderer (`design/48 §2.6`, `§2.13`).
///
/// The default renderer produces a deterministic, valid RGBA PNG keyed by
/// the document generation, so a re-save after mutation always produces a
/// new thumbnail while tests remain byte-deterministic. Writing the PNG to
/// disk happens off-main in `DocumentSession`.
enum ThumbnailRenderer {
    struct Size {
        var width: Int
        var height: Int
    }

    static let outputSize = Size(width: 64, height: 64)

    static func render(bounds: RectRef, generation: UInt64) -> Data {
        let width = outputSize.width
        let height = outputSize.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        // Canvas background #FAFAF7.
        for index in stride(from: 0, to: pixels.count, by: 4) {
            pixels[index] = 0xFA
            pixels[index + 1] = 0xFA
            pixels[index + 2] = 0xF7
            pixels[index + 3] = 0xFF
        }
        // A deterministic ink block sized from the content bounds.
        let innerWidth = max(1, min(width - 8, Int(bounds.w.rounded(.up)) % max(1, width - 8)))
        let innerHeight = max(1, min(height - 8, Int(bounds.h.rounded(.up)) % max(1, height - 8)))
        let originX = (width - innerWidth) / 2
        let originY = (height - innerHeight) / 2
        let ink: [UInt8] = [0x1C, 0x18, 0x15, 0xFF]
        for y in originY..<(originY + innerHeight) {
            for x in originX..<(originX + innerWidth) {
                let index = (y * width + x) * 4
                pixels[index] = ink[0]
                pixels[index + 1] = ink[1]
                pixels[index + 2] = ink[2]
                pixels[index + 3] = ink[3]
            }
        }
        // A generation-sensitive corner pixel makes thumbnail bytes change
        // whenever the document generation changes.
        let corner = ((height - 1) * width + (width - 1)) * 4
        pixels[corner] = UInt8(generation & 0xFF)
        pixels[corner + 1] = UInt8((generation >> 8) & 0xFF)
        return PNG.encode(width: width, height: height, rgba: pixels)
    }
}

/// Minimal deterministic RGBA8 PNG encoder using stored DEFLATE blocks.
private enum PNG {
    static func encode(width: Int, height: Int, rgba: [UInt8]) -> Data {
        precondition(rgba.count == width * height * 4)
        var output = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])

        var header = Data()
        header.appendBigEndian(UInt32(width))
        header.appendBigEndian(UInt32(height))
        header.append(contentsOf: [8, 6, 0, 0, 0])
        appendChunk(&output, type: "IHDR", data: header)

        var raw = Data(capacity: height * (1 + width * 4))
        for y in 0..<height {
            raw.append(0)
            let start = y * width * 4
            raw.append(contentsOf: rgba[start..<(start + width * 4)])
        }
        appendChunk(&output, type: "IDAT", data: zlibStored(raw))
        appendChunk(&output, type: "IEND", data: Data())
        return output
    }

    private static func appendChunk(_ output: inout Data, type: String, data: Data) {
        output.appendBigEndian(UInt32(data.count))
        let typeBytes = Array(type.utf8)
        output.append(contentsOf: typeBytes)
        output.append(data)
        var crcInput = Data(typeBytes)
        crcInput.append(data)
        output.appendBigEndian(crc32(crcInput))
    }

    private static func zlibStored(_ raw: Data) -> Data {
        var output = Data([0x78, 0x01])
        let bytes = Array(raw)
        var offset = 0
        repeat {
            let remaining = bytes.count - offset
            let chunkLength = min(remaining, 65_535)
            let isFinal = offset + chunkLength >= bytes.count
            output.append(isFinal ? 0x01 : 0x00)
            output.append(UInt8(chunkLength & 0xFF))
            output.append(UInt8((chunkLength >> 8) & 0xFF))
            let complement = ~UInt16(chunkLength)
            output.append(UInt8(complement & 0xFF))
            output.append(UInt8((complement >> 8) & 0xFF))
            if chunkLength > 0 {
                output.append(contentsOf: bytes[offset..<(offset + chunkLength)])
            }
            offset += chunkLength
        } while offset < bytes.count
        output.appendBigEndian(adler32(bytes))
        return output
    }

    private static func crc32(_ data: Data) -> UInt32 {
        var crc = UInt32.max
        for byte in data {
            crc ^= UInt32(byte)
            for _ in 0..<8 {
                crc = (crc & 1) != 0 ? (crc >> 1) ^ 0xEDB8_8320 : crc >> 1
            }
        }
        return crc ^ UInt32.max
    }

    private static func adler32(_ bytes: [UInt8]) -> UInt32 {
        var a: UInt32 = 1
        var b: UInt32 = 0
        for byte in bytes {
            a = (a + UInt32(byte)) % 65_521
            b = (b + a) % 65_521
        }
        return (b << 16) | a
    }
}

private extension Data {
    mutating func appendBigEndian(_ value: UInt32) {
        append(UInt8((value >> 24) & 0xFF))
        append(UInt8((value >> 16) & 0xFF))
        append(UInt8((value >> 8) & 0xFF))
        append(UInt8(value & 0xFF))
    }
}
