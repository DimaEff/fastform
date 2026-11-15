import CoreGraphics
import Foundation

// Формат дампа ввода R2. Формат — контракт между приложением и скриптом разбора
// (spike/tools/dump_stats.py), поэтому он описан здесь целиком, а не «как получилось».
//
// little-endian, заголовок 32 байта:
//   0  u32 magic = 0x32444646 (байты "FFD2")
//   4  u32 version = 1
//   8  u32 число штрихов
//  12  u32 число записанных сэмплов
//  16  f32 ширина вида в точках
//  20  f32 высота вида в точках
//  24  u32 резерв (0)
//  28  u32 резерв (0)
// затем на каждый штрих: заголовок 16 байт
//   u32 kind (0 — палец, 1 — перо), u32 count, u32 delivered, u32 predicted
// и count сэмплов по 20 байт: f32 x, f32 y, f32 pressure, f64 t
//
// В дамп попадают только coalesced-сэмплы: они и есть ввод, который дошёл.
// predicted считаются и пишутся числом в заголовок штриха, но в геометрию не идут.

struct TouchSample {
    var x: Float
    var y: Float
    var pressure: Float
    /// `UITouch.timestamp`, секунды с загрузки устройства.
    var t: Double
}

struct Stroke {
    var kind: UInt32
    var samples: [TouchSample]
    /// Сколько «живых» событий ввода дало этот штрих (coalesced не считаются).
    var delivered: UInt32
    /// Сколько predicted-сэмплов пришло за время штриха.
    var predicted: UInt32
}

enum DumpError: Error {
    case badMagic(UInt32)
    case badVersion(UInt32)
    case truncated(at: Int)
}

enum Dump {
    static let magicValue: UInt32 = 0x3244_4646
    static let versionValue: UInt32 = 1
    static let headerSize = 32
    static let strokeHeaderSize = 16
    static let sampleSize = 20

    static let kindFinger: UInt32 = 0
    static let kindPencil: UInt32 = 1

    /// `Documents/spike/s02.f32dump`; каталог создаётся при первом обращении.
    static var defaultURL: URL {
        let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let dir = documents.appendingPathComponent("spike", isDirectory: true)
        if !FileManager.default.fileExists(atPath: dir.path) {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        return dir.appendingPathComponent("s02.f32dump")
    }

    static func write(_ strokes: [Stroke], viewSize: CGSize, to url: URL) throws {
        var data = Data()
        data.appendLE(magicValue)
        data.appendLE(versionValue)
        data.appendLE(UInt32(strokes.count))
        data.appendLE(UInt32(strokes.reduce(0) { $0 + $1.samples.count }))
        data.appendLE(Float(viewSize.width))
        data.appendLE(Float(viewSize.height))
        data.appendLE(UInt32(0))
        data.appendLE(UInt32(0))
        for stroke in strokes {
            data.appendLE(stroke.kind)
            data.appendLE(UInt32(stroke.samples.count))
            data.appendLE(stroke.delivered)
            data.appendLE(stroke.predicted)
            for s in stroke.samples {
                data.appendLE(s.x)
                data.appendLE(s.y)
                data.appendLE(s.pressure)
                data.appendLE(s.t)
            }
        }
        try data.write(to: url, options: .atomic)
    }

    static func load(from url: URL) throws -> (strokes: [Stroke], viewSize: CGSize) {
        let data = try Data(contentsOf: url)
        var reader = Reader(data: data)

        let magic: UInt32 = try reader.u32()
        guard magic == magicValue else { throw DumpError.badMagic(magic) }
        let version: UInt32 = try reader.u32()
        guard version == versionValue else { throw DumpError.badVersion(version) }
        let strokeCount: UInt32 = try reader.u32()
        _ = try reader.u32() // общее число сэмплов: проверяется ниже по факту
        let width: Float = try reader.f32()
        let height: Float = try reader.f32()
        _ = try reader.u32()
        _ = try reader.u32()

        var strokes: [Stroke] = []
        strokes.reserveCapacity(Int(strokeCount))
        for _ in 0..<strokeCount {
            let kind: UInt32 = try reader.u32()
            let count: UInt32 = try reader.u32()
            let delivered: UInt32 = try reader.u32()
            let predicted: UInt32 = try reader.u32()
            var samples: [TouchSample] = []
            samples.reserveCapacity(Int(count))
            for _ in 0..<count {
                let x: Float = try reader.f32()
                let y: Float = try reader.f32()
                let pressure: Float = try reader.f32()
                let t: Double = try reader.f64()
                samples.append(TouchSample(x: x, y: y, pressure: pressure, t: t))
            }
            strokes.append(Stroke(kind: kind, samples: samples, delivered: delivered, predicted: predicted))
        }
        return (strokes, CGSize(width: CGFloat(width), height: CGFloat(height)))
    }

    // MARK: - Вспомогательное

    private struct Reader {
        let data: Data
        var offset = 0

        mutating func u32() throws -> UInt32 {
            let raw: UInt32 = try load()
            return UInt32(littleEndian: raw)
        }

        mutating func f32() throws -> Float {
            let bits: UInt32 = try u32()
            return Float(bitPattern: bits)
        }

        mutating func f64() throws -> Double {
            guard offset + 8 <= data.count else { throw DumpError.truncated(at: offset) }
            let raw = data.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: offset, as: UInt64.self) }
            offset += 8
            return Double(bitPattern: UInt64(littleEndian: raw))
        }

        private mutating func load<T>() throws -> T {
            let size = MemoryLayout<T>.size
            guard offset + size <= data.count else { throw DumpError.truncated(at: offset) }
            let value = data.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: offset, as: T.self) }
            offset += size
            return value
        }
    }
}

private extension Data {
    /// Явные сдвиги, а не `withUnsafeBytes`: в расширении `Data` это имя разрешается в метод
    /// `Data.withUnsafeBytes`, а не в глобальную функцию, и компилятор справедливо ругается.
    mutating func appendLE(_ value: UInt32) {
        let le = value.littleEndian
        append(contentsOf: [
            UInt8(truncatingIfNeeded: le),
            UInt8(truncatingIfNeeded: le >> 8),
            UInt8(truncatingIfNeeded: le >> 16),
            UInt8(truncatingIfNeeded: le >> 24),
        ])
    }

    mutating func appendLE(_ value: Float) {
        appendLE(value.bitPattern)
    }

    mutating func appendLE(_ value: Double) {
        let bits = value.bitPattern
        appendLE(UInt32(truncatingIfNeeded: bits))
        appendLE(UInt32(truncatingIfNeeded: bits >> 32))
    }
}
