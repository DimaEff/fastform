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
