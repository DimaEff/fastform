import Foundation

// R5: два пути геометрии, ровно те, что сравнивает W1-AΔ.
//
// `static` — Rust `staticlib` (`ff_stroke_vertices`), путь R1.
// `wasm`  — тот же `fastform_api`, но собранный в `fastform_wasm.wasm` и исполняемый под `wasmi`
//           прямо в приложении (`ff_wasm_stroke`). Это и есть предмет гейта: дельта между путями.
//
// Модуль лежит в бандле как ресурс — как плагин в продукте, а не как вкомпилированный код.

enum GeometryPath: String {
    case native = "static"
    case wasm = "wasm"
}

enum Geometry {
    private(set) static var wasmReady = false
    private(set) static var wasmError: String?

    /// Загружает `fastform_wasm.wasm` из бандла. Возвращает nil при успехе, иначе текст ошибки.
    @discardableResult
    static func loadWasmModule() -> String? {
        guard let url = Bundle.main.url(forResource: "fastform_wasm", withExtension: "wasm") else {
            let message = "fastform_wasm.wasm нет в бандле"
            wasmError = message
            return message
        }
        let data: Data
        do {
            data = try Data(contentsOf: url)
        } catch {
            let message = "модуль не прочитан: \(error)"
            wasmError = message
            return message
        }
        let ok = data.withUnsafeBytes { raw -> UInt32 in
            guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { return 0 }
            return ff_wasm_init(base, data.count)
        }
        if ok == 1 {
            wasmReady = true
            wasmError = nil
            return nil
        }
        let message = String(cString: ff_wasm_last_error())
        wasmError = message
        return message
    }

    /// Вершины для `count` сэмплов. 0 — путь не сработал (нет модуля, мал буфер).
    static func vertices(
        path: GeometryPath,
        samples: UnsafePointer<FFSample>,
        count: Int,
        width: Float,
        out: UnsafeMutablePointer<FFVertex>,
        cap: Int
    ) -> Int {
        switch path {
        case .native:
            return Int(ff_stroke_vertices(samples, count, width, out, cap))
        case .wasm:
            guard wasmReady else { return 0 }
            return Int(ff_wasm_stroke(samples, count, width, out, cap))
        }
    }

    /// V0-проверка на устройстве: оба пути дают одинаковые байты на одном штрихе.
    /// Без неё «wasm-путь медленнее» могло бы значить «wasm-путь считает другое».
    static func selfCheck(sampleCount: Int = 256) -> String {
        var samples = [FFSample](repeating: FFSample(), count: sampleCount)
        for i in 0..<sampleCount {
            let p = Double(i) / Double(max(sampleCount - 1, 1))
            samples[i].x = Float(sin(p * 11) * 0.8)
            samples[i].y = Float(cos(p * 7) * 0.6)
            samples[i].pressure = Float(0.2 + 0.8 * p)
            samples[i].phase = Float(p)
            samples[i].t = p * 0.5
        }
        let cap = max(Int(ff_vertex_capacity(sampleCount)), 1)
        var native = [FFVertex](repeating: FFVertex(), count: cap)
        var wasm = [FFVertex](repeating: FFVertex(), count: cap)
        let n = samples.withUnsafeBufferPointer { input -> (Int, Int) in
            guard let base = input.baseAddress else { return (0, 0) }
            let a = native.withUnsafeMutableBufferPointer { out -> Int in
                guard let o = out.baseAddress else { return 0 }
                return vertices(path: .native, samples: base, count: sampleCount,
                                width: 0.06, out: o, cap: out.count)
            }
            let b = wasm.withUnsafeMutableBufferPointer { out -> Int in
                guard let o = out.baseAddress else { return 0 }
                return vertices(path: .wasm, samples: base, count: sampleCount,
                                width: 0.06, out: o, cap: out.count)
            }
            return (a, b)
        }
        guard n.0 > 0, n.0 == n.1 else {
            return "R5: self-check ПРОВАЛЕН: вершин static=\(n.0) wasm=\(n.1)"
        }
        // Сравнение по битовым шаблонам, а не по `==`: у NaN `==` даёт false даже для одинаковых бит.
        var bytesEqual = n.0 > 0
        for i in 0..<n.0 where bytesEqual {
            let a = native[i]
            let b = wasm[i]
            if a.x.bitPattern != b.x.bitPattern || a.y.bitPattern != b.y.bitPattern
                || a.phase.bitPattern != b.phase.bitPattern
                || a.alpha.bitPattern != b.alpha.bitPattern {
                bytesEqual = false
            }
        }
        return bytesEqual
            ? "R5: self-check пройден: static == wasm побайтово, вершин \(n.0)"
            : "R5: self-check ПРОВАЛЕН: вершины различаются при равном числе"
    }
}
