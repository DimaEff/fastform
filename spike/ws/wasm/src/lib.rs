//! R3: граница WASM для геометрии штриха.
//!
//! Модуль без WASI и без импортов: хост пишет сэмплы прямо в линейную память по указателю,
//! вызывает `ff_stroke`, читает вершины по указателю из того же буфера `GeometryBuf`.
//! Геометрию считает тот же `fastform_api::stroke_strip`, что и на нативном пути — иначе
//! сравнение мерило бы две разные реализации.

use core::ptr::addr_of_mut;

use fastform_api::{stroke_strip, GeometryBuf, Sample, Vertex, API_VERSION, MAX_COORD};

/// Верхняя граница штриха, которую принимает модуль. Совпадает с окном замера в домене.
pub const MAX_SAMPLES: usize = 1 << 14;
const MAX_VERTS: usize = MAX_SAMPLES * 2;

const ZERO: Sample = Sample { x: 0.0, y: 0.0, pressure: 0.0, phase: 0.0, t: 0.0 };

static mut INPUT: [Sample; MAX_SAMPLES] = [ZERO; MAX_SAMPLES];
static mut BUF: Option<GeometryBuf> = None;

/// Буфер создаётся один раз и больше не переаллоцируется: адрес вершин обязан быть стабильным
/// между вызовами, иначе хост прочтёт чужие байты.
fn buffer() -> &'static mut GeometryBuf {
    unsafe {
        let slot = &mut *addr_of_mut!(BUF);
        if slot.is_none() {
            *slot = Some(GeometryBuf::with_capacity(MAX_VERTS));
        }
        slot.as_mut().expect("буфер инициализирован")
    }
}

#[no_mangle]
pub extern "C" fn ff_api_version() -> u32 {
    API_VERSION
}

#[no_mangle]
pub extern "C" fn ff_max_samples() -> u32 {
    MAX_SAMPLES as u32
}

#[no_mangle]
pub extern "C" fn ff_max_coord() -> f32 {
    MAX_COORD
}

/// Куда хост кладёт сэмплы: `Sample` — `repr(C)`, 24 байта (проверено в ffi-крейте).
#[no_mangle]
pub extern "C" fn ff_input_ptr() -> *mut Sample {
    addr_of_mut!(INPUT).cast::<Sample>()
}

/// Куда модуль кладёт вершины после `ff_stroke`.
#[no_mangle]
pub extern "C" fn ff_out_ptr() -> *mut Vertex {
    buffer().as_slice().as_ptr() as *mut Vertex
}

/// Геометрия по `len` сэмплам из входного буфера. Возвращает число вершин.
#[no_mangle]
pub extern "C" fn ff_stroke(len: u32, width: f32) -> u32 {
    let len = (len as usize).min(MAX_SAMPLES);
    if len < 2 {
        return 0;
    }
    let samples = unsafe { core::slice::from_raw_parts(addr_of_mut!(INPUT).cast::<Sample>(), len) };
    stroke_strip(samples, width, buffer()) as u32
}
