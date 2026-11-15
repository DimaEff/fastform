//! Минимальный API спайка: ровно то, что нужно R1, и ничего больше (`plan/52 §7`).
//!
//! Правила, которые здесь соблюдаются намеренно:
//! - нет `std::time`, `rand`, `HashMap` — геометрия детерминирована (`design/41 §7`);
//! - порядок обхода сэмплов фиксирован, никакой параллельности;
//! - все координаты округляются до 3 знаков одной функцией `q`, чтобы x86_64 и wasm32
//!   давали побайтово одинаковый результат (R8).

/// Версия ABI. Меняется только вместе с `ffi` и заголовком `fastform_spike.h`.
pub const API_VERSION: u32 = 1;

/// Один сэмпл ввода. Layout совпадает с `FFSample` в C-заголовке.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    /// Позиция вдоль штриха, 0..1.
    pub phase: f32,
    /// Время события (`UITouch.timestamp`), секунды. В геометрию не попадает.
    pub t: f64,
}

/// Вершина для рендера. Layout совпадает с `FFVertex` (16 байт, читается в Metal как float4).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub pos: [f32; 2],
    pub phase: f32,
    pub alpha: f32,
}

/// Буфер геометрии. Переиспользуется между кадрами, чтобы не аллоцировать на горячем пути.
#[derive(Default)]
pub struct GeometryBuf {
    verts: Vec<Vertex>,
}

impl GeometryBuf {
    pub fn new() -> Self {
        Self { verts: Vec::new() }
    }

    pub fn with_capacity(n: usize) -> Self {
        Self { verts: Vec::with_capacity(n) }
    }

    pub fn clear(&mut self) {
        self.verts.clear();
    }

    pub fn as_slice(&self) -> &[Vertex] {
        &self.verts
    }

    pub fn len(&self) -> usize {
        self.verts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.verts.is_empty()
    }
}

/// Верхняя граница ширины. За ней `q(width * 0.5)` переполняется в `inf`, и знак NaN в вершинах
/// начинает зависеть от архитектуры: проверено в R8 — aarch64 и wasm32 дают `0x7fc00000`,
/// x86_64 — `0xffc00000`. Детерминизм держится только внутри домена, поэтому домен закрыт явно.
pub const MAX_WIDTH: f32 = 1.0e6;

/// Верхняя граница модуля координаты: дальше `q(v)` переполняется, и результат перестаёт
/// быть числом.
pub const MAX_COORD: f32 = 1.0e6;

/// Округление до 3 знаков. Единственное место, где появляется «шум» — и оно одинаково
/// на всех платформах, потому что это одна и та же операция над IEEE-754.
#[inline]
fn q(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

/// Треугольная полоса постоянной ширины вдоль ломаной. Наивно и намеренно: задача R1 —
/// увидеть непрерывный штрих, а не красивую кисть (`plan/50 §2, п. 3`).
///
/// Возвращает число вершин, записанных в `out` (2 на сэмпл).
pub fn stroke_strip(samples: &[Sample], width: f32, out: &mut GeometryBuf) -> usize {
    out.clear();
    if samples.len() < 2 || !(width > 0.0) || !width.is_finite() || width > MAX_WIDTH {
        return 0;
    }
    if samples
        .iter()
        .any(|s| !s.x.is_finite() || !s.y.is_finite() || s.x.abs() > MAX_COORD || s.y.abs() > MAX_COORD)
    {
        return 0;
    }
    let half = q(width * 0.5);
    let last = samples.len() - 1;

    for i in 0..samples.len() {
        let a = samples[if i == 0 { 0 } else { i - 1 }];
        let b = samples[if i + 1 > last { last } else { i + 1 }];

        let mut dx = q(b.x - a.x);
        let mut dy = q(b.y - a.y);
        let len = (dx * dx + dy * dy).sqrt();

        if len <= 1e-6 {
            // Вырожденный сегмент: нормаль по умолчанию, чтобы не получить NaN.
            dx = 0.0;
            dy = 1.0;
        } else {
            dx = q(dx / len);
            dy = q(dy / len);
        }

        let nx = q(-dy * half);
        let ny = q(dx * half);
        let s = samples[i];

        out.verts.push(Vertex {
            pos: [q(s.x + nx), q(s.y + ny)],
            phase: s.phase,
            alpha: 1.0,
        });
        out.verts.push(Vertex {
            pos: [q(s.x - nx), q(s.y - ny)],
            phase: s.phase,
            alpha: 1.0,
        });
    }

    out.verts.len()
}

/// Фиксированный жест для R1: одна и та же ломаная на любом устройстве и любой платформе.
/// Треугольная волна вместо синуса — чтобы не тянуть тригонометрию в геометрию.
pub fn demo_samples(n: usize) -> Vec<Sample> {
    let n = n.max(2);
    let mut v = Vec::with_capacity(n);
    let denom = (n - 1) as f32;

    for i in 0..n {
        let p = i as f32 / denom;
        // Треугольная волна: два полных периода на ширину экрана (`p*4 % 2` проходит цикл за 0.5).
        let s = (p * 4.0) % 2.0;
        let y = if s < 1.0 { -1.0 + 2.0 * s } else { 3.0 - 2.0 * s };
        v.push(Sample {
            x: q(-0.9 + 1.8 * p),
            y: q(y * 0.42),
            pressure: 1.0,
            phase: p,
            t: 0.0,
        });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_stroke_gives_no_vertices() {
        let mut buf = GeometryBuf::new();
        assert_eq!(stroke_strip(&[], 0.1, &mut buf), 0);
        assert!(buf.is_empty());
    }

    #[test]
    fn vertex_per_sample_pairs() {
        let samples = demo_samples(16);
        let mut buf = GeometryBuf::new();
        assert_eq!(stroke_strip(&samples, 0.1, &mut buf), 32);
    }

    #[test]
    fn degenerate_segment_is_not_nan() {
        let s = Sample { x: 0.0, y: 0.0, pressure: 1.0, phase: 0.0, t: 0.0 };
        let mut buf = GeometryBuf::new();
        stroke_strip(&[s, s, s], 0.1, &mut buf);
        assert!(buf.as_slice().iter().all(|v| v.pos[0].is_finite() && v.pos[1].is_finite()));
    }

    #[test]
    fn rejects_input_outside_domain() {
        let s = Sample { x: 0.0, y: 0.0, pressure: 1.0, phase: 0.0, t: 0.0 };
        let mut buf = GeometryBuf::new();

        for width in [f32::INFINITY, f32::NAN, 7.0e35, MAX_WIDTH * 2.0, 0.0, -0.1] {
            assert_eq!(stroke_strip(&[s, s], width, &mut buf), 0, "width={width} вне домена");
        }

        let nan = Sample { x: f32::NAN, ..s };
        assert_eq!(stroke_strip(&[nan, s], 0.1, &mut buf), 0);
        let inf = Sample { y: f32::INFINITY, ..s };
        assert_eq!(stroke_strip(&[s, inf], 0.1, &mut buf), 0);
        let far = Sample { x: 1.0e7, ..s };
        assert_eq!(stroke_strip(&[s, far], 0.1, &mut buf), 0, "координата за MAX_COORD");
    }

    #[test]
    fn domain_edges_are_inside() {
        let s = Sample { x: 0.0, y: 0.0, pressure: 1.0, phase: 0.0, t: 0.0 };
        let edge = Sample { x: MAX_COORD, y: -MAX_COORD, pressure: 1.0, phase: 1.0, t: 0.0 };
        let mut buf = GeometryBuf::new();
        assert_eq!(stroke_strip(&[s, edge], MAX_WIDTH, &mut buf), 4, "граница домена должна считаться");
        assert!(buf.as_slice().iter().all(|v| v.pos[0].is_finite() && v.pos[1].is_finite()));
    }

    #[test]
    fn width_is_respected() {
        let s0 = Sample { x: 0.0, y: 0.0, pressure: 1.0, phase: 0.0, t: 0.0 };
        let s1 = Sample { x: 1.0, y: 0.0, pressure: 1.0, phase: 1.0, t: 0.0 };
        let mut buf = GeometryBuf::new();
        stroke_strip(&[s0, s1], 0.2, &mut buf);
        let v = buf.as_slice();
        assert_eq!(v.len(), 4);
        // Направление +x: нормаль `(-dy, dx)` = (0, 1), значит первая вершина пары — «левая».
        // Порядок вершин фиксирован: от него зависит сторона треугольника в strip.
        assert!((v[0].pos[1] - 0.1).abs() < 1e-4);
        assert!((v[1].pos[1] - (-0.1)).abs() < 1e-4);
    }
}
