//! R12: базовая линия границы C ABI — та же работа без перехода из чужого драйвера.
//!
//! Меряется две вещи на одних и тех же 1000 точках:
//!   * `stroke_strip` напрямую из Rust — цена самой геометрии;
//!   * тот же вызов через объявленный `extern "C"` — проверка, что переход из Rust в Rust
//!     дешёвый, то есть накладные C-драйвера не приписываются второй раз.
//!
//! Формат строк — как у C-драйвера (`borders/c/bench.c`), чтобы оба вывода легли в один CSV:
//! `граница,вид,путь,N,p50_мкс,p95_мкс,p99_мкс`. Шапку пишет `tools/r12_borders.sh` один раз.

use std::time::Instant;

use fastform_api::{stroke_strip, GeometryBuf, Sample, Vertex};

const WIDTH: f32 = 0.06;
const BATCH: usize = 1000;
const WARMUP: usize = 200;
const N: usize = 2000;

extern "C" {
    /// Из `fastform-spike-ffi`: полный вызов C ABI (та же подпись, что в заголовке для Swift).
    fn ff_stroke_vertices(
        samples: *const Sample,
        count: usize,
        width: f32,
        out: *mut Vertex,
        cap: usize,
    ) -> usize;
}

/// Тело `ff_stroke_vertices`, скопированное один в один: буфер заводится на вызов и вершины
/// копируются наружу. Нужно, чтобы сравнивать с `extern "C"` вызовом ту же работу, а не
/// «геометрию без буфера»: иначе разница мерила бы аллокацию и копию, а не переход.
#[inline(never)]
fn local_full(samples: &[Sample], width: f32, out: &mut [Vertex]) -> usize {
    let mut buf = GeometryBuf::with_capacity(samples.len() * 2);
    if stroke_strip(samples, width, &mut buf) > out.len() {
        return 0;
    }
    let written = buf.as_slice().len();
    out[..written].copy_from_slice(buf.as_slice());
    written
}

/// Сэмплы батча. Формула обязана совпадать с генератором в C-драйвере — иначе сравнивались бы
/// разные входы; трансцендентных функций здесь нет намеренно.
pub fn samples() -> Vec<Sample> {
    (0..BATCH)
        .map(|i| {
            let f = i as f32;
            Sample {
                x: 0.1 + f * 0.0008,
                y: (((i as u32) * 37 % 1000) as f32) * 0.001,
                pressure: 0.5,
                phase: f / 999.0,
                t: i as f64 * 0.001,
            }
        })
        .collect()
}

fn percentile(values: &mut [f64], p: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(|a, b| a.partial_cmp(b).expect("конечные числа"));
    let index = ((values.len() as f64 * p).ceil() as usize).saturating_sub(1);
    values[index.min(values.len() - 1)]
}

fn report(kind: &str, path: &str, mut us: Vec<f64>) {
    let n = us.len();
    println!(
        "C ABI,{},{},{},{:.4},{:.4},{:.4}",
        kind,
        path,
        n,
        percentile(&mut us, 0.50),
        percentile(&mut us, 0.95),
        percentile(&mut us, 0.99)
    );
}

fn main() {
    // Обращение к функции rlib-крейта: без него cargo считает зависимость неиспользованной
    // и не линкует её, а тогда `ff_stroke_vertices` остаётся неразрешённым символом.
    assert_eq!(fastform_spike::ff_api_version(), fastform_api::API_VERSION);

    let input = samples();
    let mut buf = GeometryBuf::with_capacity(BATCH * 2);

    let mut out = vec![Vertex::default(); BATCH * 2];

    // Прогрев: все три пути до начала счёта.
    for _ in 0..WARMUP {
        stroke_strip(&input, WIDTH, &mut buf);
        unsafe { ff_stroke_vertices(input.as_ptr(), input.len(), WIDTH, out.as_mut_ptr(), out.len()) };
        local_full(&input, WIDTH, &mut out);
    }

    // Три пути меряются вперемешку, порядок сдвигается каждый вызов: фазы, снятые подряд,
    // расходятся на проценты — частота хоста плывёт за секунды (проверено: каждая следующая
    // фаза была быстрее предыдущей на 0,5–1 мкс). Вперемешку дрейф гасится.
    let mut direct = Vec::with_capacity(N);
    let mut via_abi = Vec::with_capacity(N);
    let mut local = Vec::with_capacity(N);
    for i in 0..N {
        let order = i % 3;
        for step in 0..3 {
            let path = (order + step) % 3;
            let t = Instant::now();
            let written = match path {
                0 => stroke_strip(&input, WIDTH, &mut buf),
                1 => unsafe {
                    ff_stroke_vertices(input.as_ptr(), input.len(), WIDTH, out.as_mut_ptr(), out.len())
                },
                _ => local_full(&input, WIDTH, &mut out),
            };
            let us = t.elapsed().as_nanos() as f64 / 1000.0;
            assert!(written > 0);
            match path {
                0 => direct.push(us),
                1 => via_abi.push(us),
                _ => local.push(us),
            }
        }
    }

    report("stroke_strip", "геометрия без обвязки", direct);
    report("ff_stroke_vertices", "extern C из Rust", via_abi);
    report("ff_stroke_vertices (в процессе)", "базовая линия", local);
}
