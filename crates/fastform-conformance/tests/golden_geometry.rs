//! Cross-target golden geometry: `.ffgeom` round trip, digest, replay and the
//! committed fixture matrix (`design/46 §5`).
//!
//! The synthetic tests run everywhere with no fixtures on disk. The committed
//! matrix is `#[ignore]`: a human copies writer output into
//! `golden/inputs/geometry/` and blesses the manifest, and `xtask golden-cross`
//! runs this binary on all three targets with `--ignored`.

use std::path::{Path, PathBuf};

use fastform_api::{BrushEngine, Color, Sample, StrokeStyle, Vertex};
use fastform_conformance::geometry::{
    Difference, GeometryFixture, decode_fixture, encode_fixture, first_difference, geometry_digest,
    replay,
};
use fastform_plugin_brush_pencil::Pencil;

/// Builds a small fixture whose geometry has at least four vertices.
fn synthetic_fixture() -> GeometryFixture {
    let samples = vec![
        Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0),
        Sample::new(4.0, 1.0, 1.0, 0.0, 0.0, 1_000),
    ];
    let vertices = vec![
        vertex(0.0, 0.0, 1.0, 0.0, 0.0),
        vertex(1.0, 0.0, 1.0, 0.0, 1.0),
        vertex(1.0, 1.0, 2.0, 1.0, 0.0),
        vertex(2.0, 1.0, 2.0, 1.0, 1.0),
    ];
    let indices = vec![0, 1, 2, 2, 1, 3];
    let digest = geometry_digest(&vertices, &indices);
    GeometryFixture {
        name: String::from("synthetic"),
        brush_id: String::from("com.fastform.brush.pencil"),
        brush_version: (0, 1, 0),
        style: StrokeStyle {
            size: 4.0,
            color: Color(0x1122_3344),
            opacity: 0.75,
            extra: vec![0xA0],
        },
        params: vec![0xA0],
        batch_size: 7,
        samples,
        vertices,
        indices,
        digest,
    }
}

/// A vertex with predictable remaining fields.
fn vertex(x: f32, y: f32, width: f32, u: f32, v: f32) -> Vertex {
    Vertex {
        pos: [x, y],
        width,
        uv: [u, v],
        color: 0x1122_3344,
    }
}

#[test]
fn ffgeom_round_trips_and_reports_the_first_difference() {
    let fixture = synthetic_fixture();
    let bytes = encode_fixture(&fixture);
    let decoded = decode_fixture(&bytes).unwrap();
    assert_eq!(decoded, fixture);
    assert_eq!(decoded.vertices, fixture.vertices);
    assert_eq!(decoded.indices, fixture.indices);
    assert_eq!(
        decoded.digest,
        geometry_digest(&decoded.vertices, &decoded.indices)
    );
    let mut broken = fixture.clone();
    broken.vertices[3].width = f32::from_bits(0x3f80_0001);
    assert_eq!(
        first_difference(&fixture, &broken),
        Some(Difference::Vertex {
            index: 3,
            field: "width"
        })
    );
}

#[test]
fn first_difference_reports_position_index_and_length_differences() {
    let fixture = synthetic_fixture();

    let mut moved = fixture.clone();
    moved.vertices[1].pos[0] = 9.5;
    assert_eq!(
        first_difference(&fixture, &moved),
        Some(Difference::Vertex {
            index: 1,
            field: "pos.x"
        })
    );

    let mut retriangulated = fixture.clone();
    retriangulated.indices[4] = 99;
    assert_eq!(
        first_difference(&fixture, &retriangulated),
        Some(Difference::Index { index: 4 })
    );

    let mut short = fixture.clone();
    short.vertices.truncate(2);
    assert_eq!(
        first_difference(&fixture, &short),
        Some(Difference::Vertex {
            index: 2,
            field: "missing"
        })
    );

    let mut long = fixture.clone();
    long.vertices.push(vertex(5.0, 5.0, 1.0, 0.0, 0.0));
    assert_eq!(
        first_difference(&fixture, &long),
        Some(Difference::Vertex {
            index: 4,
            field: "extra"
        })
    );

    assert_eq!(first_difference(&fixture, &fixture), None);
}

#[test]
fn negative_zero_and_positive_zero_hash_the_same() {
    let mut a = synthetic_fixture();
    let mut b = a.clone();
    a.vertices[0].width = -0.0;
    b.vertices[0].width = 0.0;
    assert_eq!(
        geometry_digest(&a.vertices, &a.indices),
        geometry_digest(&b.vertices, &b.indices)
    );
    assert_eq!(first_difference(&a, &b), None);
}

#[test]
fn decode_rejects_bad_magic_truncation_and_a_corrupted_digest() {
    let bytes = encode_fixture(&synthetic_fixture());

    let mut bad_magic = bytes.clone();
    bad_magic[0] = b'X';
    assert_eq!(
        decode_fixture(&bad_magic),
        Err(fastform_conformance::geometry::FixtureError::BadMagic)
    );

    assert_eq!(
        decode_fixture(&bytes[..bytes.len() - 1]),
        Err(fastform_conformance::geometry::FixtureError::Truncated)
    );

    let mut corrupted = bytes.clone();
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0xFF;
    assert_eq!(
        decode_fixture(&corrupted),
        Err(fastform_conformance::geometry::FixtureError::DigestMismatch)
    );
}

#[test]
fn replay_is_deterministic_and_batch_invariant() {
    let samples = pressure_ramp_samples();
    let base = GeometryFixture {
        name: String::from("batch_split"),
        brush_id: String::from("com.fastform.brush.pencil"),
        brush_version: (0, 1, 0),
        style: default_style(8.0),
        params: Vec::new(),
        batch_size: u32::try_from(samples.len()).unwrap(),
        samples: samples.clone(),
        vertices: Vec::new(),
        indices: Vec::new(),
        digest: [0; 32],
    };

    let (vertices, indices) = replay(&base, &Pencil);
    assert!(!vertices.is_empty(), "the pencil emits geometry");
    assert!(!indices.is_empty(), "the pencil emits triangles");
    assert_eq!(replay(&base, &Pencil), (vertices.clone(), indices.clone()));

    for batch_size in [1_u32, 7, 32, u32::try_from(samples.len()).unwrap()] {
        let mut split = base.clone();
        split.batch_size = batch_size;
        let (split_vertices, split_indices) = replay(&split, &Pencil);
        assert_eq!(
            split_vertices, vertices,
            "batch size {batch_size} changed the vertices"
        );
        assert_eq!(
            split_indices, indices,
            "batch size {batch_size} changed the indices"
        );
    }
}

#[test]
fn replay_of_a_recorded_fixture_reproduces_its_geometry() {
    let mut fixture = GeometryFixture {
        name: String::from("replayed"),
        brush_id: String::from("com.fastform.brush.pencil"),
        brush_version: (0, 1, 0),
        style: default_style(6.0),
        params: Vec::new(),
        batch_size: 5,
        samples: pressure_ramp_samples(),
        vertices: Vec::new(),
        indices: Vec::new(),
        digest: [0; 32],
    };
    let (vertices, indices) = replay(&fixture, &Pencil);
    fixture.digest = geometry_digest(&vertices, &indices);
    fixture.vertices.clone_from(&vertices);
    fixture.indices.clone_from(&indices);

    let decoded = decode_fixture(&encode_fixture(&fixture)).unwrap();
    assert_eq!(replay(&decoded, &Pencil), (vertices, indices));
}

#[test]
fn no_committed_fixtures_is_not_a_failure_before_bless() {
    // The directory only carries `.gitkeep` until a human blesses the writer
    // output. Listing must stay a no-op instead of panicking on absent files.
    let dir = committed_fixture_dir();
    let fixtures = dir.as_deref().map_or_default(list_fixtures);
    for path in fixtures {
        assert_eq!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("ffgeom")
        );
    }
}

/// `#[ignore]`d writer: replays every scenario and writes candidate fixtures
/// into `target/geometry-fixtures/`. A human reviews the bytes, copies them to
/// `golden/inputs/geometry/`, and blesses the manifest.
#[test]
#[ignore = "writes candidate fixtures into target/geometry-fixtures for a human to bless"]
fn write_geometry_fixtures() {
    let output = workspace_root().join("target/geometry-fixtures");
    std::fs::create_dir_all(&output).expect("create the candidate fixture directory");
    for scenario in scenarios() {
        let fixture = fixture_for(&scenario);
        let path = output.join(format!("{}.ffgeom", fixture.name));
        std::fs::write(&path, encode_fixture(&fixture)).expect("write a candidate fixture");
        println!(
            "wrote {} ({} samples, {} vertices)",
            path.display(),
            fixture.samples.len(),
            fixture.vertices.len()
        );
    }
    println!(
        "review the bytes, copy them to golden/inputs/geometry/, then run \
         `GOLDEN_BLESS=human cargo run -q -p xtask -- golden bless`"
    );
}

/// `#[ignore]`d matrix: replays the committed fixtures on this target and
/// prints one `GEOMETRY` line per fixture for `xtask golden-cross`.
#[test]
#[ignore = "requires a human golden bless of golden/inputs/geometry"]
fn committed_fixtures_match_on_this_target() {
    let Some(dir) = committed_fixture_dir() else {
        println!(
            "SKIP: no golden/inputs/geometry directory on this target; \
             run the committed matrix after a human bless"
        );
        return;
    };
    let paths = list_fixtures(&dir);
    if paths.is_empty() {
        println!(
            "SKIP: no .ffgeom fixtures in {}; run `write_geometry_fixtures`, \
             copy its output and bless the golden manifest",
            dir.display()
        );
        return;
    }
    let target = std::env::var("FASTFORM_TARGET").unwrap_or_else(|_| String::from("host"));
    for path in paths {
        let bytes = std::fs::read(&path).expect("read a committed fixture");
        let fixture =
            decode_fixture(&bytes).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let (vertices, indices) = replay(&fixture, &Pencil);
        assert_eq!(vertices, fixture.vertices, "fixture {}", fixture.name);
        assert_eq!(indices, fixture.indices, "fixture {}", fixture.name);
        let digest = geometry_digest(&vertices, &indices);
        assert_eq!(digest, fixture.digest, "fixture {} digest", fixture.name);
        println!(
            "GEOMETRY target={target} fixture={} digest={}",
            fixture.name,
            hex(&digest)
        );
    }
}

/// One golden scenario (`design/46 §5.2`).
struct Scenario {
    name: &'static str,
    style: StrokeStyle,
    params: Vec<u8>,
    batch_size: u32,
    samples: Vec<Sample>,
}

/// Every scenario the golden matrix must cover.
fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "pressure_ramp",
            style: default_style(8.0),
            params: Vec::new(),
            batch_size: 480,
            samples: pressure_ramp_samples(),
        },
        Scenario {
            name: "taper_both",
            style: default_style(10.0),
            params: Vec::new(),
            batch_size: 4,
            samples: line_samples(0.0, 0.0, 40.0, 0.0, 8, 0.9),
        },
        Scenario {
            name: "sharp_turn",
            style: default_style(6.0),
            params: Vec::new(),
            batch_size: 7,
            samples: sharp_turn_samples(),
        },
        Scenario {
            name: "degenerate",
            style: default_style(5.0),
            params: Vec::new(),
            batch_size: 3,
            samples: degenerate_samples(),
        },
        Scenario {
            name: "width_clamp",
            style: default_style(5_000.0),
            params: cbor_f32(&[("max_width", 100.0)]),
            batch_size: 16,
            samples: line_samples(0.0, 0.0, 200.0, 0.0, 40, 1.0),
        },
        Scenario {
            name: "long_stroke",
            style: default_style(2.0),
            params: Vec::new(),
            batch_size: 32,
            samples: long_stroke_samples(),
        },
        Scenario {
            name: "fma_canary",
            style: default_style(3.000_000_2),
            params: Vec::new(),
            batch_size: 11,
            samples: fma_canary_samples(),
        },
    ]
}

/// Replays one scenario into a complete fixture.
fn fixture_for(scenario: &Scenario) -> GeometryFixture {
    let mut fixture = GeometryFixture {
        name: String::from(scenario.name),
        brush_id: String::from(Pencil.id().as_str()),
        brush_version: (0, 1, 0),
        style: scenario.style.clone(),
        params: scenario.params.clone(),
        batch_size: scenario.batch_size,
        samples: scenario.samples.clone(),
        vertices: Vec::new(),
        indices: Vec::new(),
        digest: [0; 32],
    };
    let (vertices, indices) = replay(&fixture, &Pencil);
    fixture.digest = geometry_digest(&vertices, &indices);
    fixture.vertices = vertices;
    fixture.indices = indices;
    fixture
}

/// A style with the shared default color and opacity.
fn default_style(size: f32) -> StrokeStyle {
    StrokeStyle {
        size,
        color: Color(0x1122_3344),
        opacity: 0.8,
        extra: Vec::new(),
    }
}

/// 480 samples along +x with pressure ramping from 0 to 1.
fn pressure_ramp_samples() -> Vec<Sample> {
    let count = 480_u32;
    (0..count)
        .map(|index| {
            let pressure = f32::from(u16::try_from(index).unwrap())
                / f32::from(u16::try_from(count - 1).unwrap());
            Sample::new(
                f32::from(u16::try_from(index).unwrap()),
                0.0,
                pressure,
                0.0,
                0.0,
                u64::from(index) * 1_000,
            )
        })
        .collect()
}

/// `count` samples evenly distributed along a line.
fn line_samples(x0: f32, y0: f32, x1: f32, y1: f32, count: u32, pressure: f32) -> Vec<Sample> {
    let last = f32::from(u16::try_from(count - 1).unwrap());
    (0..count)
        .map(|index| {
            let t = f32::from(u16::try_from(index).unwrap()) / last;
            Sample::new(
                x0 + (x1 - x0) * t,
                y0 + (y1 - y0) * t,
                pressure,
                0.0,
                0.0,
                u64::from(index) * 1_000,
            )
        })
        .collect()
}

/// Two segments meeting at a 150° turn.
fn sharp_turn_samples() -> Vec<Sample> {
    let mut samples = Vec::new();
    for index in 0..10_u32 {
        let t = f32::from(u16::try_from(index).unwrap());
        samples.push(Sample::new(
            t * 5.0,
            0.0,
            0.9,
            0.0,
            0.0,
            u64::from(index) * 1_000,
        ));
    }
    // The second segment leaves the corner at 150° from +x.
    let (dx, dy) = (-0.866_025_4_f32, 0.5_f32);
    for index in 0..10_u32 {
        let step = f32::from(u16::try_from(index + 1).unwrap()) * 5.0;
        samples.push(Sample::new(
            45.0 + dx * step,
            dy * step,
            0.9,
            0.0,
            0.0,
            u64::from(index + 10) * 1_000,
        ));
    }
    samples
}

/// Repeated and zero-length points: the flush must draw the dot circle.
fn degenerate_samples() -> Vec<Sample> {
    let mut samples = Vec::new();
    for index in 0..6_u32 {
        samples.push(Sample::new(
            10.0,
            10.0,
            0.7,
            0.0,
            0.0,
            u64::from(index) * 1_000,
        ));
    }
    samples
}

/// 10 000 samples: stresses the `f64` length accumulator and point limit.
fn long_stroke_samples() -> Vec<Sample> {
    (0..10_000_u32)
        .map(|index| {
            Sample::new(
                f32::from(u16::try_from(index % 1_000).unwrap()) * 0.1,
                0.0,
                0.5,
                0.0,
                0.0,
                u64::from(index) * 500,
            )
        })
        .collect()
}

/// Values whose `a*b + c` results differ under FMA contraction.
fn fma_canary_samples() -> Vec<Sample> {
    (0..64_u32)
        .map(|index| {
            let i = f32::from(u16::try_from(index).unwrap());
            Sample::new(
                i * 0.100_000_1,
                i * 0.200_000_1,
                0.300_000_1 + i * 0.000_000_1,
                0.0,
                0.0,
                u64::from(index) * 1_001,
            )
        })
        .collect()
}

/// Encodes a CBOR map of `f32` entries; the plugin parses the same shape.
fn cbor_f32(entries: &[(&str, f32)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(0xA0 | u8::try_from(entries.len()).expect("a short fixture map fits the CBOR head"));
    for (key, value) in entries {
        let len = u8::try_from(key.len()).expect("a short CBOR key fits the head");
        assert!(len < 24, "fixture keys stay in the short CBOR text range");
        out.push(0x60 | len);
        out.extend_from_slice(key.as_bytes());
        out.push(0xFA);
        out.extend_from_slice(&value.to_bits().to_be_bytes());
    }
    out
}

/// Directory that holds the committed fixtures on this target, if any.
fn committed_fixture_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("FASTFORM_GEOMETRY_DIR") {
        let dir = PathBuf::from(dir);
        if dir.is_dir() {
            return Some(dir);
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        // Native and x86_64: the checkout path compiled into the test.
        manifest.join("../../golden/inputs/geometry"),
        // Workspace-root and package-root relative fallbacks.
        PathBuf::from("golden/inputs/geometry"),
        PathBuf::from("../../golden/inputs/geometry"),
        // `wasmtime --dir <host>::/geometry` preopens the fixtures here.
        PathBuf::from("/geometry"),
    ];
    candidates.into_iter().find(|path| path.is_dir())
}

/// Sorted `.ffgeom` files under `dir`.
fn list_fixtures(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("ffgeom"))
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

/// Repository root, resolved from this crate.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Lowercase hexadecimal digest.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}
