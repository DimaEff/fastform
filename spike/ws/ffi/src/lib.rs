//! C ABI спайка. Один вызов на кадр, никакой сериализации на кадр (`plan/50 §3`).
//!
//! Заголовок для Swift — `spike/app/App/fastform_spike.h`. Он написан руками и обязан
//! совпадать с этим файлом; расхождение ловится тестом `layout_matches_header` ниже.

use fastform_api::{demo_samples, stroke_strip, GeometryBuf, Sample, Vertex, API_VERSION};

#[no_mangle]
pub extern "C" fn ff_api_version() -> u32 {
    API_VERSION
}

/// Сколько вершин нужно для `count` сэмплов. Позволяет Swift выделить буфер один раз.
#[no_mangle]
pub extern "C" fn ff_vertex_capacity(count: usize) -> usize {
    count.saturating_mul(2)
}

/// Записывает полосу для готовых сэмплов. Возвращает число записанных вершин
/// или 0, если буфера не хватило.
///
/// # Safety
/// `samples` должен указывать на `count` инициализированных `Sample`,
/// `out` — на `cap` записываемых `Vertex`. Указатели могут быть не выровнены
/// по требованиям Rust-типов только в том смысле, что вызывающая сторона
/// гарантирует соответствие layout (см. тест `layout_matches_header`).
#[no_mangle]
pub unsafe extern "C" fn ff_stroke_vertices(
    samples: *const Sample,
    count: usize,
    width: f32,
    out: *mut Vertex,
    cap: usize,
) -> usize {
    if samples.is_null() || out.is_null() || count == 0 {
        return 0;
    }
    let input = core::slice::from_raw_parts(samples, count);
    let mut buf = GeometryBuf::with_capacity(ff_vertex_capacity(count));

    if stroke_strip(input, width, &mut buf) > cap {
        return 0;
    }
    let written = buf.as_slice().len();
    core::ptr::copy_nonoverlapping(buf.as_slice().as_ptr(), out, written);
    written
}

/// Фиксированный жест R1: агент и человек видят один и тот же штрих на любом устройстве.
///
/// # Safety
/// `out` должен указывать на `cap` записываемых `Vertex`.
#[no_mangle]
pub unsafe extern "C" fn ff_demo_vertices(n: usize, width: f32, out: *mut Vertex, cap: usize) -> usize {
    if out.is_null() || n < 2 {
        return 0;
    }
    let samples = demo_samples(n);
    ff_stroke_vertices(samples.as_ptr(), samples.len(), width, out, cap)
}

// MARK: - R5: второй путь геометрии — тот же .wasm, что в R3, на устройстве

/// Байты последней ошибки загрузки модуля. Swift читает их как C-строку и печатает в консоль:
/// без этого «wasm не поднялся» неотличим от «модуля нет в бандле».
static mut WASM_ERROR: [u8; 256] = [0; 256];

struct WasmHost {
    store: wasmi::Store<()>,
    memory: wasmi::Memory,
    in_ptr: usize,
    out_ptr: usize,
    max_samples: usize,
    stroke: wasmi::TypedFunc<(u32, f32), u32>,
}

static mut HOST: Option<WasmHost> = None;

impl WasmHost {
    fn load(bytes: &[u8]) -> Result<Self, String> {
        let engine = wasmi::Engine::default();
        let module =
            wasmi::Module::new(&engine, bytes).map_err(|e| format!("модуль не собран: {e}"))?;
        let mut store = wasmi::Store::new(&engine, ());
        let instance = wasmi::Instance::new(&mut store, &module, &[])
            .map_err(|e| format!("модуль не инстанцирован: {e}"))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| "у модуля нет памяти".to_string())?;

        let input_ptr = instance
            .get_typed_func::<(), u32>(&mut store, "ff_input_ptr")
            .and_then(|f| f.call(&mut store, ()))
            .map_err(|e| format!("ff_input_ptr: {e}"))? as usize;
        let out_ptr = instance
            .get_typed_func::<(), u32>(&mut store, "ff_out_ptr")
            .and_then(|f| f.call(&mut store, ()))
            .map_err(|e| format!("ff_out_ptr: {e}"))? as usize;
        let max_samples = instance
            .get_typed_func::<(), u32>(&mut store, "ff_max_samples")
            .and_then(|f| f.call(&mut store, ()))
            .map_err(|e| format!("ff_max_samples: {e}"))? as usize;
        let stroke = instance
            .get_typed_func::<(u32, f32), u32>(&mut store, "ff_stroke")
            .map_err(|e| format!("ff_stroke: {e}"))?;

        Ok(WasmHost { store, memory, in_ptr: input_ptr, out_ptr, max_samples, stroke })
    }
}

fn set_error(message: &str) {
    unsafe {
        let buf = &mut *core::ptr::addr_of_mut!(WASM_ERROR);
        let bytes = message.as_bytes();
        let n = bytes.len().min(buf.len() - 1);
        buf[..n].copy_from_slice(&bytes[..n]);
        buf[n] = 0;
    }
}

/// Загружает wasm-модуль из байтов (Swift читает `fastform_wasm.wasm` из бандла).
/// Возвращает 1 при успехе и 0 при ошибке; текст ошибки — в `ff_wasm_last_error`.
///
/// # Safety
/// `bytes` должен указывать на `len` инициализированных байт.
#[no_mangle]
pub unsafe extern "C" fn ff_wasm_init(bytes: *const u8, len: usize) -> u32 {
    if bytes.is_null() || len == 0 {
        set_error("пустой модуль");
        return 0;
    }
    let bytes = core::slice::from_raw_parts(bytes, len);
    match WasmHost::load(bytes) {
        Ok(host) => {
            *core::ptr::addr_of_mut!(HOST) = Some(host);
            1
        }
        Err(e) => {
            set_error(&e);
            0
        }
    }
}

/// Текст последней ошибки загрузки модуля как C-строка.
#[no_mangle]
pub extern "C" fn ff_wasm_last_error() -> *const u8 {
    core::ptr::addr_of!(WASM_ERROR).cast::<u8>()
}

/// Сколько сэмплов принимает загруженный модуль (0 — модуль не загружен).
#[no_mangle]
pub unsafe extern "C" fn ff_wasm_max_samples() -> usize {
    match &*core::ptr::addr_of!(HOST) {
        Some(host) => host.max_samples,
        None => 0,
    }
}

/// Та же полоса, что `ff_stroke_vertices`, но геометрию считает wasm-модуль под `wasmi`.
/// Возвращает число вершин или 0 (модуль не загружен, буфер мал, штрих длиннее `max_samples`).
///
/// # Safety
/// Как у `ff_stroke_vertices`: `samples` — `count` сэмплов, `out` — `cap` вершин.
#[no_mangle]
pub unsafe extern "C" fn ff_wasm_stroke(
    samples: *const Sample,
    count: usize,
    width: f32,
    out: *mut Vertex,
    cap: usize,
) -> usize {
    if samples.is_null() || out.is_null() || count < 2 {
        return 0;
    }
    let host = match &mut *core::ptr::addr_of_mut!(HOST) {
        Some(host) => host,
        None => return 0,
    };
    if count > host.max_samples || cap < count.saturating_mul(2) {
        return 0;
    }

    let input = core::slice::from_raw_parts(samples as *const u8, count * core::mem::size_of::<Sample>());
    {
        let WasmHost { store, memory, in_ptr, .. } = host;
        let data = memory.data_mut(store);
        data[*in_ptr..*in_ptr + input.len()].copy_from_slice(input);
    }

    let written = match host.stroke.call(&mut host.store, (count as u32, width)) {
        Ok(n) => n as usize,
        Err(e) => {
            set_error(&format!("ff_stroke упал: {e}"));
            return 0;
        }
    };
    if written > cap {
        return 0;
    }

    {
        let WasmHost { store, memory, out_ptr, .. } = host;
        let size = written * core::mem::size_of::<Vertex>();
        let data = memory.data(store);
        core::ptr::copy_nonoverlapping(data[*out_ptr..*out_ptr + size].as_ptr(), out as *mut u8, size);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, size_of};


    /// Заголовок `fastform_spike.h` объявляет `FFVertex { float x, y, phase, alpha; }`
    /// и `FFSample { float x, y, pressure, phase; double t; }`. Если этот тест падает —
    /// правится заголовок, а не тест.
    #[test]
    fn layout_matches_header() {
        assert_eq!(size_of::<Vertex>(), 16);
        assert_eq!(align_of::<Vertex>(), 4);
        assert_eq!(size_of::<Sample>(), 24);
        assert_eq!(align_of::<Sample>(), 8);
    }

    #[test]
    fn demo_draws_expected_count() {
        let samples = demo_samples(8);
        let mut out = vec![Vertex::default(); ff_vertex_capacity(samples.len())];
        let n = unsafe {
            ff_stroke_vertices(samples.as_ptr(), samples.len(), 0.1, out.as_mut_ptr(), out.len())
        };
        assert_eq!(n, 16);
    }

    #[test]
    fn small_buffer_is_refused_not_truncated() {
        let samples = demo_samples(8);
        let mut out = vec![Vertex::default(); 4];
        let n = unsafe {
            ff_stroke_vertices(samples.as_ptr(), samples.len(), 0.1, out.as_mut_ptr(), out.len())
        };
        assert_eq!(n, 0, "частичная запись запрещена: вызывающий не должен получить обрезанный штрих");
    }
}
