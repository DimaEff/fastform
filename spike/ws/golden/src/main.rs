//! R8: golden-геометрия. Печатает детерминированный отпечаток геометрии, чтобы сравнить
//! aarch64, x86_64 и wasm32 побайтово (`plan/52 §4`, D1–D3).
//!
//! Хеш — FNV-1a 64 над байтами битовых представлений. Никакого `std::hash`: он не обязан быть
//! одинаковым между версиями и платформами, а нам нужна именно побайтовая сверка.

use fastform_api::{demo_samples, stroke_strip, GeometryBuf, Sample, API_VERSION};

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn fingerprint(samples: &[Sample], width: f32) -> (usize, u64) {
    let mut buf = GeometryBuf::with_capacity(samples.len() * 2);
    let n = stroke_strip(samples, width, &mut buf);

    let mut bytes = Vec::with_capacity(n * 16);
    for v in buf.as_slice() {
        bytes.extend_from_slice(&v.pos[0].to_bits().to_le_bytes());
        bytes.extend_from_slice(&v.pos[1].to_bits().to_le_bytes());
        bytes.extend_from_slice(&v.phase.to_bits().to_le_bytes());
        bytes.extend_from_slice(&v.alpha.to_bits().to_le_bytes());
    }
    (n, fnv1a(&bytes))
}

fn main() {
    println!("api_version={API_VERSION}");

    let wave = fingerprint(&demo_samples(512), 0.06);
    println!("wave vertices={} fnv1a={:016x}", wave.0, wave.1);

    let dot = Sample { x: 0.25, y: -0.5, pressure: 1.0, phase: 0.0, t: 0.0 };
    let degenerate = fingerprint(&[dot, dot, dot], 0.1);
    println!("degenerate vertices={} fnv1a={:016x}", degenerate.0, degenerate.1);

    // Разные ширины и округление: проверяем, что `q()` ведёт себя одинаково везде.
    let widths = fingerprint(&demo_samples(64), 0.0123);
    println!("thin vertices={} fnv1a={:016x}", widths.0, widths.1);

    // Большие, но допустимые координаты: `q()` на границе округления.
    let big: Vec<Sample> = (0..64)
        .map(|i| {
            let p = i as f32 / 63.0;
            Sample { x: -5.0e5 + 1.0e6 * p, y: 5.0e5 * p, pressure: 1.0, phase: p, t: 0.0 }
        })
        .collect();
    let large = fingerprint(&big, 1234.5678);
    println!("large vertices={} fnv1a={:016x}", large.0, large.1);

    // Вне домена: ширина, при которой знак NaN расходился между архитектурами (проверяющий
    // нашёл это в R8). Теперь вход отвергается одинаково везде — vertices=0 и ни одного бита.
    let rejected = fingerprint(&demo_samples(64), 7.0e35);
    println!("rejected vertices={}", rejected.0);
}
