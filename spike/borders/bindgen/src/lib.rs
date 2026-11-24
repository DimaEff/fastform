//! R12: одна и та же работа по двум путям — через обвязку wasm-bindgen и сырым экспортом.
//!
//! Обвязка — это не геометрия, а переход: JS отдаёт `Float32Array`, обвязка копирует его
//! в линейную память, зовёт функцию и копирует результат обратно. Сырой путь делает то же самое
//! руками хоста, без обвязки. Разница двух путей на одном и том же вводе и есть цена границы.
//!
//! Сборка двух вариантов:
//!   `cargo build -p borders-bindgen --release --target wasm32-unknown-unknown`
//!   `cargo build -p borders-bindgen --release --target wasm32-unknown-unknown --features bindgen`
//! Во втором случае был ещё `wasm-bindgen --target nodejs`.

use core::ptr::addr_of_mut;

use fastform_api::{stroke_strip, GeometryBuf, Sample};

/// Точка передаётся пятью `f32`: x, y, pressure, phase, t. Так её видит и JS-массив.
const FLOATS_PER_SAMPLE: usize = 5;
const MAX_SAMPLES: usize = 1 << 13;

const ZERO: Sample = Sample {
    x: 0.0,
    y: 0.0,
    pressure: 0.0,
    phase: 0.0,
    t: 0.0,
};

static mut INPUT: [f32; MAX_SAMPLES * FLOATS_PER_SAMPLE] =
    [0.0; MAX_SAMPLES * FLOATS_PER_SAMPLE];
static mut SCRATCH: [Sample; MAX_SAMPLES] = [ZERO; MAX_SAMPLES];
static mut BUF: Option<GeometryBuf> = None;

fn buffer() -> &'static mut GeometryBuf {
    unsafe {
        let slot = &mut *addr_of_mut!(BUF);
        if slot.is_none() {
            *slot = Some(GeometryBuf::with_capacity(MAX_SAMPLES * 2));
        }
        slot.as_mut().expect("буфер инициализирован")
    }
}

/// Разбор в общий статический буфер: аллокации нет ни на одном пути, иначе разница путей
/// мерила бы не границу, а размер `Vec::with_capacity`.
fn decode(floats: &[f32]) -> (&'static [Sample], usize) {
    let slot: &'static mut [Sample; MAX_SAMPLES] = unsafe { &mut *addr_of_mut!(SCRATCH) };
    let count = (floats.len() / FLOATS_PER_SAMPLE).min(MAX_SAMPLES);
    for i in 0..count {
        let base = i * FLOATS_PER_SAMPLE;
        slot[i] = Sample {
            x: floats[base],
            y: floats[base + 1],
            pressure: floats[base + 2],
            phase: floats[base + 3],
            t: floats[base + 4] as f64,
        };
    }
    (&slot[..count], count)
}

// --- сырой путь: указатели в линейную память, обвязки нет -------------------------------------

/// Указатель на входной буфер: хост пишет сюда точки один раз.
#[no_mangle]
pub extern "C" fn raw_input() -> *const f32 {
    addr_of_mut!(INPUT) as *const f32
}

/// Сколько вершин записано последним вызовом и где они лежат (4 `f32` на вершину).
#[no_mangle]
pub extern "C" fn raw_out() -> *const f32 {
    buffer().as_slice().as_ptr() as *const f32
}

/// Полный вызов: разбор из линейной памяти и геометрия. Возвращает число вершин.
#[no_mangle]
pub extern "C" fn raw_vertices(count: usize, width: f32) -> usize {
    let floats = unsafe { core::slice::from_raw_parts(addr_of_mut!(INPUT) as *const f32,
                                                      MAX_SAMPLES * FLOATS_PER_SAMPLE) };
    let (samples, used) = decode(&floats[..count.min(MAX_SAMPLES) * FLOATS_PER_SAMPLE]);
    if used < 2 {
        return 0;
    }
    stroke_strip(samples, width, buffer())
}

/// Копия без геометрии: сложить точки. Верхняя оценка цены входа (20 КБ на 1000 точек).
#[no_mangle]
pub extern "C" fn raw_copy(count: usize) -> f32 {
    let floats = unsafe { core::slice::from_raw_parts(addr_of_mut!(INPUT) as *const f32,
                                                      MAX_SAMPLES * FLOATS_PER_SAMPLE) };
    floats[..count.min(MAX_SAMPLES) * FLOATS_PER_SAMPLE].iter().sum()
}

// --- путь wasm-bindgen: всё то же, но через сгенерированную обвязку -----------------------------

#[cfg(feature = "bindgen")]
mod bound {
    use super::*;
    use fastform_api::Vertex;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    pub fn bench_copy(samples: &[f32]) -> f32 {
        samples.iter().sum()
    }

    /// Вход + геометрия, результат — только число вершин в общем буфере: так же, как сырой путь.
    #[wasm_bindgen]
    pub fn bench_vertices_in(samples: &[f32], width: f32) -> usize {
        let (decoded, used) = decode(samples);
        if used < 2 {
            return 0;
        }
        stroke_strip(decoded, width, buffer())
    }

    /// То же плюс копия результата наружу — то, что обвязка платит за возвращаемый `Vec`.
    #[wasm_bindgen]
    pub fn bench_vertices(samples: &[f32], width: f32) -> Vec<f32> {
        let (decoded, used) = decode(samples);
        if used < 2 {
            return Vec::new();
        }
        let written = stroke_strip(decoded, width, buffer());
        let mut out = Vec::with_capacity(written * 4);
        for vertex in buffer().as_slice().iter().take(written) {
            out.extend_from_slice(&[vertex.pos[0], vertex.pos[1], vertex.phase, vertex.alpha]);
        }
        out
    }
}
