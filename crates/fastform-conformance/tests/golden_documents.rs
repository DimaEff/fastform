//! Cross-target golden documents D1–D3 (`design/50 §12.2`, `plan/60` Task 8).
//!
//! Every fixture is a canonical `.fastform` container (container v1) that
//! decodes, re-encodes byte-for-byte and reproduces the deterministic
//! operation that produced it:
//!
//! - `split_mask` — pixel eraser `Split` then `Mask` fragments (M5a-02);
//! - `restyle_style_extra` — `edit_restyle` with replaced `extra` and new
//!   bounds (M5a-03);
//! - `import_image_resource` — imported PNG resource plus `Image` object
//!   (M5a-04).
//!
//! Before a human bless the candidates live outside `golden/` in
//! `reports/rc/golden-candidates/documents/` and are selected with
//! `FASTFORM_GOLDEN_CANDIDATES=1`. Strict mode reads `golden/documents/` and
//! is fail-closed while that directory has no `.fastform` data. `xtask
//! golden-cross --suite documents` runs the `#[ignore]`d matrix on
//! `aarch64`/`x86_64`/`wasm32` and requires one digest per fixture across all
//! three targets.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use fastform_api::{
    ActorId, ActorRecord, Color, DecodedContainer, DocumentHeader, DocumentId, EraseMode,
    MediaType, ObjId, Op, PluginId, PluginRef, PrefixVersion, Rect, Sample, Sampling, StrokeStyle,
    decode_container, encode_container,
};
use fastform_compose::RegistryBrushResolver;
use fastform_core::tools::eraser::{EraserSession, plan_pixel_to_change_set};
use fastform_core::{Document, StrokeCommit, StrokeExtra, StrokeStyleUpdate};
use fastform_ffi::{FF_API_VERSION, ff_api_version};

/// Candidates stay outside `golden/` until a human bless.
const CANDIDATES_REL: &str = "reports/rc/golden-candidates/documents";

/// The human-blessed golden directory (read-only for the agent).
const BLESSED_REL: &str = "golden/documents";

/// Candidate manifest filename inside the candidate directory.
const MANIFEST_NAME: &str = "documents.blake3";

/// The three golden document fixtures, sorted by filename.
const FIXTURE_NAMES: [&str; 3] = ["import_image_resource", "restyle_style_extra", "split_mask"];

/// The built-in pencil brush id.
const PENCIL_ID: &str = "com.fastform.brush.pencil";

/// The operator-chosen golden document restored from a source directory.
struct MatrixLine {
    /// Fixture name (file stem).
    fixture: String,
    /// BLAKE3 hex of the canonical container bytes.
    digest: String,
}

/// `FASTFORM_GOLDEN_CANDIDATES=1` selects the candidates directory; every
/// other value (including unset) selects the strict blessed directory.
fn candidates_enabled(value: Option<&str>) -> bool {
    value == Some("1")
}

/// True when this process runs in candidate mode.
fn is_candidate_mode() -> bool {
    candidates_enabled(std::env::var("FASTFORM_GOLDEN_CANDIDATES").ok().as_deref())
}

/// Candidate directory on this target, if it exists.
fn candidates_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("FASTFORM_GOLDEN_CANDIDATES_DIR") {
        let dir = PathBuf::from(dir);
        if dir.is_dir() {
            return Some(dir);
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        // Native and x86_64: the checkout path compiled into the test.
        manifest.join("../..").join(CANDIDATES_REL),
        // Workspace-root and package-root relative fallbacks.
        PathBuf::from(CANDIDATES_REL),
        PathBuf::from("../..").join(CANDIDATES_REL),
        // `wasmtime --dir <host>::/candidates` preopens the candidates here.
        PathBuf::from("/candidates"),
    ]
    .into_iter()
    .find(|path| path.is_dir())
}

/// Blessed directory on this target, if it exists.
fn blessed_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("FASTFORM_DOCUMENTS_DIR") {
        let dir = PathBuf::from(dir);
        if dir.is_dir() {
            return Some(dir);
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        manifest.join("../..").join(BLESSED_REL),
        PathBuf::from(BLESSED_REL),
        PathBuf::from("../..").join(BLESSED_REL),
        // `wasmtime --dir <host>::/documents` preopens the golden data here.
        PathBuf::from("/documents"),
    ]
    .into_iter()
    .find(|path| path.is_dir())
}

/// Source directory selected by candidate or strict mode.
fn source_dir_for(candidate_mode: bool) -> Option<PathBuf> {
    if candidate_mode {
        candidates_dir()
    } else {
        blessed_dir()
    }
}

/// Repository root resolved from this crate.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Deterministic document header shared by all fixtures.
fn header() -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([7; 16]),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: actor(),
            name: None,
            color: None,
            next_counter: 1_000_000,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

/// The single fixed actor of the fixtures.
fn actor() -> ActorId {
    ActorId::new(1).expect("actor 1 is valid")
}

/// The built-in pencil plugin reference at plugin version 0.1.0.
fn pencil() -> PluginRef {
    PluginRef {
        id: PluginId::new(PENCIL_ID).expect("pencil plugin id is valid"),
        version: PrefixVersion::new(0, 1, 0),
    }
}

/// A fresh empty document with deterministic counters.
fn new_document() -> Document {
    Document::new(header(), actor(), 1, 2).expect("fixture document header is valid")
}

/// Builds a stroke style with a canonical CBOR `extra` map.
fn style(size: f32, opacity: f32, color: u32, extra: Vec<u8>) -> StrokeStyle {
    StrokeStyle {
        size,
        color: Color(color),
        opacity,
        extra,
    }
}

/// Samples along `y` from `x0` to `x1` inclusive, one every `step`.
fn samples_along(x0: f32, x1: f32, y: f32, step: f32) -> Vec<Sample> {
    let mut samples = Vec::new();
    let mut index = 0_u64;
    let mut x = x0;
    while x <= x1 {
        samples.push(Sample::new(x, y, 0.5, 0.0, 0.0, index * 1_000));
        index += 1;
        x += step;
    }
    samples
}

/// Local bounds covering every sample centre with stroke radius padding.
fn local_bounds(samples: &[Sample], size: f32) -> Rect {
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for sample in samples {
        left = left.min(sample.x);
        top = top.min(sample.y);
        right = right.max(sample.x);
        bottom = bottom.max(sample.y);
    }
    let pad = size * 0.5;
    Rect::new(
        left - pad,
        top - pad,
        (right - left) + size,
        (bottom - top) + size,
    )
}

/// Commits one deterministic stroke into `doc` and returns its object id.
fn add_stroke(doc: &mut Document, samples: &[Sample], stroke_style: &StrokeStyle) -> ObjId {
    let bounds = local_bounds(samples, stroke_style.size);
    let change = doc
        .build_stroke_change(&StrokeCommit {
            brush: pencil(),
            seed: 7,
            samples,
            style: stroke_style,
            bounds,
        })
        .expect("stroke change builds");
    let id = change
        .ops
        .iter()
        .find_map(|op| match op {
            Op::Add { object } => Some(object.id),
            _ => None,
        })
        .expect("stroke change adds one object");
    doc.apply(&change).expect("stroke change applies");
    id
}

/// Applies one pixel eraser gesture (`Split` or `Mask`) to `doc`.
fn erase_pixel(doc: &mut Document, mode: EraseMode, radius: f32, path: &[Sample]) {
    let mut session = EraserSession::new_pixel(mode, radius);
    session
        .update_pixel(doc, path, &RegistryBrushResolver)
        .expect("pixel hit test succeeds");
    let eraser: &dyn fastform_api::Eraser = &fastform_plugin_brush_eraser::Eraser;
    let plan = session
        .plan_pixel(eraser, doc)
        .expect("pixel plan succeeds");
    let change = plan_pixel_to_change_set(doc, &plan, mode, &RegistryBrushResolver)
        .expect("pixel change set builds");
    doc.apply(&change).expect("pixel change set applies");
}

/// D1: split and masked pixel eraser fragments.
fn split_mask_document() -> Document {
    let mut doc = new_document();
    let base_style = style(2.0, 1.0, 0xff1c_1815, Vec::new());

    // Stroke A: a vertical eraser trail crosses one interior segment, so the
    // split keeps the samples on both sides of x = 22.
    let samples_a = samples_along(0.0, 40.0, 0.0, 5.0);
    add_stroke(&mut doc, &samples_a, &base_style);
    let split_path = [
        Sample::new(22.0, -10.0, 0.5, 0.0, 0.0, 0),
        Sample::new(22.0, 10.0, 0.5, 0.0, 0.0, 1_000),
    ];
    erase_pixel(&mut doc, EraseMode::Split, 0.5, &split_path);

    // Stroke B: the masked trail covers samples at x = 15, 20 and 25 on
    // y = 30, removing the middle range.
    let samples_b = samples_along(0.0, 40.0, 30.0, 5.0);
    add_stroke(&mut doc, &samples_b, &base_style);
    let mask_path = [
        Sample::new(14.0, 30.0, 0.5, 0.0, 0.0, 2_000),
        Sample::new(26.0, 30.0, 0.5, 0.0, 0.0, 3_000),
    ];
    erase_pixel(&mut doc, EraseMode::Mask { strength: 1.0 }, 0.5, &mask_path);
    doc
}

/// D2: restyle with new style, replaced `extra` and replayed bounds.
fn restyle_style_extra_document() -> Document {
    let mut doc = new_document();
    let samples = samples_along(0.0, 30.0, 0.0, 5.0);
    // Canonical CBOR map `{"a": 1}`.
    let original_extra = vec![0xa1, 0x61, b'a', 0x01];
    let original = style(2.0, 0.5, 0x1122_3344, original_extra);
    let id = add_stroke(&mut doc, &samples, &original);
    let update = StrokeStyleUpdate {
        size: 6.0,
        opacity: 0.75,
        color: Color(0xff00_0000),
        extra: StrokeExtra::Replace(vec![0xa1, 0x61, b'b', 0x02]),
    };
    let mut replay_calls = 0_u32;
    let change = doc
        .edit_restyle(
            &[id],
            &update,
            &RegistryBrushResolver,
            &mut |_record, payload, new_style| {
                replay_calls += 1;
                Ok(local_bounds(&payload.samples, new_style.size))
            },
        )
        .expect("restyle change set builds");
    assert_eq!(replay_calls, 1, "one restyle target is replayed");
    doc.apply(&change).expect("restyle change set applies");
    doc
}

/// D3: imported PNG resource plus an `Image` object.
fn import_image_resource_document() -> Document {
    let mut doc = new_document();
    let png = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x01, 0x02, 0x03, 0x04,
    ];
    let resource = doc
        .add_resource(
            MediaType::new("image/png").expect("image/png is a valid media type"),
            png,
        )
        .expect("image resource adds");
    let (change, _object_id) = doc
        .edit_insert_image(
            resource,
            [64, 32],
            Rect::new(12.0, -4.0, 120.0, 60.0),
            Sampling::Mipmap,
        )
        .expect("image insert builds");
    doc.apply(&change).expect("image insert applies");
    doc
}

/// Encodes `doc` as its canonical `.fastform` container bytes.
fn encode_document_bytes(doc: &Document) -> Vec<u8> {
    let (decoded, resources) = doc.to_decoded();
    encode_container(&decoded, &resources).expect("document container encodes")
}

/// Reproduces the operation behind fixture `name` and returns its canonical
/// `.fastform` bytes, or `None` for an unknown fixture name.
fn generate_fixture(name: &str) -> Option<Vec<u8>> {
    let doc = match name {
        "split_mask" => split_mask_document(),
        "restyle_style_extra" => restyle_style_extra_document(),
        "import_image_resource" => import_image_resource_document(),
        _ => return None,
    };
    Some(encode_document_bytes(&doc))
}

/// Lowercase hexadecimal encoding of `bytes`.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// BLAKE3 hex digest of `bytes`.
fn digest_hex(bytes: &[u8]) -> String {
    hex(blake3::hash(bytes).as_bytes())
}

/// True for exactly 64 lowercase hexadecimal characters.
fn is_hex_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Parses the candidate `documents.blake3` manifest.
///
/// The manifest is sorted by fixture filename with one
/// `<blake3>  <filename>` line per candidate; `documents.blake3` itself is
/// never listed.
fn read_documents_manifest(dir: &Path) -> Result<Vec<(String, String)>, String> {
    let path = dir.join(MANIFEST_NAME);
    let text = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut entries: Vec<(String, String)> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let Some((hash, name)) = line.split_once("  ") else {
            return Err(format!(
                "{}: line {number}: expected `<blake3>  <filename>`",
                path.display()
            ));
        };
        if !is_hex_digest(hash) {
            return Err(format!(
                "{}: line {number}: `{hash}` is not 64 lowercase hex characters",
                path.display()
            ));
        }
        if !name.ends_with(".fastform") || name.contains('/') {
            return Err(format!(
                "{}: line {number}: `{name}` is not a direct `.fastform` fixture name",
                path.display()
            ));
        }
        if let Some((previous, _)) = entries.last()
            && previous.as_str() >= name
        {
            return Err(format!(
                "{}: line {number}: `{name}` is not sorted after `{previous}`",
                path.display()
            ));
        }
        entries.push((name.to_owned(), hash.to_owned()));
    }
    Ok(entries)
}

/// Checks that `dir` holds exactly the three candidate fixtures and that
/// `documents.blake3` carries their BLAKE3 digests in sorted order.
fn verify_candidates_manifest(dir: &Path) -> Result<(), String> {
    let entries = read_documents_manifest(dir)?;
    let mut expected_names: Vec<String> = FIXTURE_NAMES
        .iter()
        .map(|name| format!("{name}.fastform"))
        .collect();
    expected_names.sort();
    let names: Vec<String> = entries.iter().map(|(name, _)| name.clone()).collect();
    if names != expected_names {
        return Err(format!(
            "{}: fixtures {names:?} do not match the required {expected_names:?}",
            dir.display()
        ));
    }
    for (name, hash) in &entries {
        let path = dir.join(name);
        let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let actual = digest_hex(&bytes);
        if actual != *hash {
            return Err(format!(
                "{}: manifest digest {hash}, fixture digest {actual}",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Reads, decodes, re-encodes and reopens one canonical container, requiring
/// byte equality at every step.
fn verify_canonical_container(name: &str, bytes: &[u8]) -> Result<(), String> {
    let DecodedContainer {
        document,
        resources,
        ..
    } = decode_container(bytes)
        .map_err(|error| format!("fixture {name}: container decode failed: {error:?}"))?;
    let reencoded = encode_container(&document, &resources)
        .map_err(|error| format!("fixture {name}: container re-encode failed: {error:?}"))?;
    if reencoded != bytes {
        return Err(format!(
            "fixture {name}: decode/re-encode changed the canonical bytes"
        ));
    }
    let reopened = Document::from_decoded(document, resources)
        .map_err(|error| format!("fixture {name}: document reopen failed: {error:?}"))?;
    let (decoded, saved_resources) = reopened.to_decoded();
    let saved_again = encode_container(&decoded, &saved_resources)
        .map_err(|error| format!("fixture {name}: document save failed: {error:?}"))?;
    if saved_again != bytes {
        return Err(format!(
            "fixture {name}: reopen/save changed the canonical bytes"
        ));
    }
    Ok(())
}

/// Sorted `.fastform` files directly under `dir`.
fn list_fixtures(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("fastform"))
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

/// Builds the digest lines for one target from `dir`.
///
/// A missing/empty directory yields no lines so `xtask golden-cross` fails
/// closed with its "no fixtures" violation. An empty target, an unknown
/// fixture, a fixture that does not reproduce its operation, or a candidate
/// manifest mismatch is an error.
fn collect_matrix_lines(
    dir: Option<&Path>,
    target: &str,
    candidate_mode: bool,
) -> Result<Vec<MatrixLine>, String> {
    if target.trim().is_empty() || target.split_whitespace().count() != 1 {
        return Err(String::from(
            "golden_documents: missing or malformed FASTFORM_TARGET",
        ));
    }
    let Some(dir) = dir else {
        return Ok(Vec::new());
    };
    let paths = list_fixtures(dir);
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    if candidate_mode {
        verify_candidates_manifest(dir)?;
    }
    let mut lines = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
            return Err(format!(
                "{}: fixture file name is not UTF-8",
                path.display()
            ));
        };
        let Some(expected) = generate_fixture(name) else {
            return Err(format!(
                "fixture {name}: unknown golden document (no reproduced operation)"
            ));
        };
        let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        if bytes != expected {
            return Err(format!(
                "fixture {name}: bytes differ from the reproduced operation"
            ));
        }
        verify_canonical_container(name, &bytes)?;
        lines.push(MatrixLine {
            fixture: name.to_owned(),
            digest: digest_hex(&bytes),
        });
    }
    Ok(lines)
}

/// `#[ignore]`d writer: reproduces D1–D3 and writes candidate documents plus
/// `documents.blake3` into `reports/rc/golden-candidates/documents/`.
///
/// A human reviews the bytes, copies the approved files into
/// `golden/documents/`, runs `GOLDEN_BLESS=human cargo run -q -p xtask --
/// golden bless`, and records `reports/ios/golden-bless.json`.
#[test]
#[ignore = "writes candidate golden documents into reports/rc/golden-candidates/documents for a human to bless"]
fn write_golden_documents() {
    let root = workspace_root();
    let dir = root.join(CANDIDATES_REL);
    assert!(
        !dir.starts_with(root.join("golden")),
        "candidates must never be written inside golden/"
    );
    fs::create_dir_all(&dir).expect("create the candidate documents directory");
    let mut names: Vec<&str> = FIXTURE_NAMES.to_vec();
    names.sort_unstable();
    let mut manifest = String::new();
    for name in names {
        let bytes = generate_fixture(name).expect("known fixture name");
        verify_canonical_container(name, &bytes).expect("candidate container is canonical");
        let file_name = format!("{name}.fastform");
        let path = dir.join(&file_name);
        fs::write(&path, &bytes).expect("write a candidate document");
        {
            use std::fmt::Write as _;
            let _ = writeln!(manifest, "{}  {file_name}", digest_hex(&bytes));
        }
        println!("wrote {} ({} bytes)", path.display(), bytes.len());
    }
    fs::write(dir.join(MANIFEST_NAME), manifest).expect("write the candidate manifest");
    println!(
        "review the bytes, copy approved files into golden/documents/, run \
         `GOLDEN_BLESS=human cargo run -q -p xtask -- golden bless`"
    );
}

/// `#[ignore]`d matrix: reproduces and reports every source fixture on this
/// target. Candidate mode (`FASTFORM_GOLDEN_CANDIDATES=1`) reads the agent's
/// candidates; strict mode reads the human-blessed `golden/documents/`.
#[test]
#[ignore = "requires FASTFORM_GOLDEN_CANDIDATES=1 or a human golden bless of golden/documents"]
fn committed_fixtures_match_on_this_target() {
    let target = std::env::var("FASTFORM_TARGET").unwrap_or_else(|_| String::from("host"));
    let dir = source_dir_for(is_candidate_mode());
    let lines = collect_matrix_lines(dir.as_deref(), &target, is_candidate_mode())
        .unwrap_or_else(|error| panic!("{error}"));
    if lines.is_empty() {
        println!(
            "SKIP: no .fastform golden documents in {}; candidate mode is \
             FASTFORM_GOLDEN_CANDIDATES=1 (reports/rc/golden-candidates/documents), \
             strict mode waits for a human golden bless of golden/documents",
            dir.unwrap_or_else(|| PathBuf::from("<absent>")).display()
        );
        return;
    }
    for line in lines {
        println!(
            "DOCUMENT target={} fixture={} digest={}",
            target, line.fixture, line.digest
        );
    }
}

/// Recursively hashes the regular files under `root`, skipping the root
/// manifest and the root `README.md`, mirroring `xtask golden compare`.
fn hash_golden_tree(
    root: &Path,
    dir: &Path,
    manifest: &Path,
    entries: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let mut children: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| format!("{}: {error}", dir.display()))
        })
        .collect::<Result<_, _>>()?;
    children.sort();
    for path in children {
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        if metadata.is_dir() {
            hash_golden_tree(root, &path, manifest, entries)?;
        } else if metadata.is_file() {
            if path == manifest || path == root.join("README.md") {
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let parts = relative
                .components()
                .map(|component| {
                    component
                        .as_os_str()
                        .to_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("{}: non-UTF-8 path", path.display()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            entries.insert(parts.join("/"), digest_hex(&bytes));
        } else {
            return Err(format!(
                "{}: golden data must be regular files",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Checks the golden tree against `golden/manifest.blake3` byte-for-byte: a
/// changed, missing or extra file fails.
fn golden_tree_matches_manifest(root: &Path) -> Result<(), String> {
    let golden_root = root.join("golden");
    let manifest = golden_root.join("manifest.blake3");
    let text = fs::read_to_string(&manifest)
        .map_err(|error| format!("{}: {error}", manifest.display()))?;
    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let Some((hash, path)) = line.split_once("  ") else {
            return Err(format!("{}: line {number}: malformed", manifest.display()));
        };
        if !is_hex_digest(hash) || path.is_empty() {
            return Err(format!("{}: line {number}: malformed", manifest.display()));
        }
        if expected.insert(path.to_owned(), hash.to_owned()).is_some() {
            return Err(format!(
                "{}: line {number}: duplicate path",
                manifest.display()
            ));
        }
    }
    let mut current = BTreeMap::new();
    hash_golden_tree(&golden_root, &golden_root, &manifest, &mut current)?;
    if expected != current {
        return Err(format!(
            "golden mismatch: manifest has {} entries, tree has {}",
            expected.len(),
            current.len()
        ));
    }
    Ok(())
}

#[test]
fn golden_documents_match_across_targets() {
    assert_eq!(ff_api_version(), FF_API_VERSION);
    assert!(!candidates_enabled(None));
    assert!(!candidates_enabled(Some("0")));
    assert!(candidates_enabled(Some("1")));

    // Every fixture reproduces its operation deterministically, round-trips
    // its canonical container and has a distinct digest.
    let mut digests = Vec::new();
    for name in FIXTURE_NAMES {
        let bytes = generate_fixture(name).expect("known fixture name");
        assert_eq!(bytes, generate_fixture(name).expect("known fixture name"));
        verify_canonical_container(name, &bytes).expect("fixture is canonical");
        assert_ne!(bytes.len(), 0);
        let digest = digest_hex(&bytes);
        assert!(is_hex_digest(&digest));
        assert!(!digests.contains(&digest), "fixture digests are distinct");
        digests.push(digest);
    }
    assert!(generate_fixture("missing_fixture").is_none());
    assert_eq!(digests.len(), 3);

    // Candidate mode reads all three candidates and reproduces them.
    let candidates = candidates_dir().expect("committed candidates directory exists");
    assert!(candidates.join(MANIFEST_NAME).is_file());
    let lines = collect_matrix_lines(Some(&candidates), "aarch64-apple-darwin", true)
        .expect("candidates are valid");
    assert_eq!(lines.len(), FIXTURE_NAMES.len());
    for (line, name) in lines.iter().zip(FIXTURE_NAMES.iter()) {
        assert_eq!(line.fixture, *name);
        assert!(is_hex_digest(&line.digest));
    }
    let repeated = collect_matrix_lines(Some(&candidates), "aarch64-apple-darwin", true)
        .expect("candidates are valid");
    let first: Vec<(&str, &str)> = lines
        .iter()
        .map(|line| (line.fixture.as_str(), line.digest.as_str()))
        .collect();
    let second: Vec<(&str, &str)> = repeated
        .iter()
        .map(|line| (line.fixture.as_str(), line.digest.as_str()))
        .collect();
    assert_eq!(first, second);
    let manifest = read_documents_manifest(&candidates).expect("candidate manifest parses");
    let manifest_pairs: Vec<(&str, &str)> = manifest
        .iter()
        .map(|(name, hash)| (name.trim_end_matches(".fastform"), hash.as_str()))
        .collect();
    assert_eq!(first, manifest_pairs);

    // Fail-closed states: an empty directory yields no lines (not a fake
    // digest); a missing target, unknown fixture, tampered bytes or candidate
    // manifest mismatch is a violation.
    let empty = tempfile::tempdir().expect("temp dir");
    assert!(
        collect_matrix_lines(Some(empty.path()), "host", false)
            .expect("empty directory is not an error")
            .is_empty()
    );
    assert!(
        collect_matrix_lines(None, "host", false)
            .expect("absent directory")
            .is_empty()
    );
    assert!(collect_matrix_lines(Some(&candidates), "", true).is_err());
    assert!(collect_matrix_lines(Some(&candidates), "two words", true).is_err());
    fs::write(empty.path().join("unknown.fastform"), b"not a fixture").expect("write unknown");
    assert!(collect_matrix_lines(Some(empty.path()), "host", false).is_err());
    fs::remove_file(empty.path().join("unknown.fastform")).expect("remove unknown");

    let split = generate_fixture("split_mask").expect("split fixture");
    let mut tampered = split.clone();
    tampered[0] ^= 0xff;
    fs::write(empty.path().join("split_mask.fastform"), tampered).expect("write tampered");
    assert!(collect_matrix_lines(Some(empty.path()), "host", false).is_err());
    fs::write(empty.path().join("split_mask.fastform"), &split).expect("write valid fixture");
    assert!(
        collect_matrix_lines(Some(empty.path()), "host", true).is_err(),
        "candidate mode requires documents.blake3"
    );

    // Strict mode before bless yields no lines; after a human bless it must
    // match the candidate set and reproduce every fixture.
    if let Some(blessed) = blessed_dir() {
        let blessed_paths = list_fixtures(&blessed);
        if blessed_paths.is_empty() {
            let strict = collect_matrix_lines(Some(&blessed), "host", false)
                .expect("empty blessed tree is fail-closed");
            assert!(strict.is_empty());
        } else {
            let blessed_names: Vec<String> = blessed_paths
                .iter()
                .map(|path| {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .expect("fixture name is UTF-8")
                        .to_owned()
                })
                .collect();
            let mut expected_names: Vec<String> = FIXTURE_NAMES
                .iter()
                .map(|name| (*name).to_owned())
                .collect();
            expected_names.sort();
            assert_eq!(blessed_names, expected_names);
            let strict = collect_matrix_lines(Some(&blessed), "host", false)
                .expect("blessed documents reproduce");
            assert_eq!(strict.len(), FIXTURE_NAMES.len());
        }
    }
}

#[test]
fn golden_documents_candidates_are_outside_blessed_tree() {
    let root = workspace_root();
    let candidates = root.join(CANDIDATES_REL);
    let blessed = root.join(BLESSED_REL);
    assert!(
        !Path::new(CANDIDATES_REL).starts_with("golden"),
        "candidate path is outside golden/"
    );
    assert!(!candidates.starts_with(root.join("golden")));
    assert_eq!(
        candidates
            .strip_prefix(&root)
            .expect("candidates under root"),
        Path::new(CANDIDATES_REL)
    );
    assert!(candidates.is_dir());
    assert!(
        !root
            .join("golden")
            .join("documents")
            .join("documents.blake3")
            .exists(),
        "documents.blake3 is a candidate manifest, never golden data"
    );

    let names: Vec<String> = list_fixtures(&candidates)
        .iter()
        .map(|path| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .expect("fixture name is UTF-8")
                .to_owned()
        })
        .collect();
    let mut expected_names: Vec<String> = FIXTURE_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    expected_names.sort();
    assert_eq!(names, expected_names);
    for name in FIXTURE_NAMES {
        let path = candidates.join(format!("{name}.fastform"));
        assert!(path.is_file());
        assert_eq!(
            fs::read(&path).expect("read candidate"),
            generate_fixture(name).expect("known fixture")
        );
    }
    verify_candidates_manifest(&candidates).expect("candidate manifest matches");

    // Before bless `golden/documents/` has no `.fastform`; after a human bless
    // it has exactly the approved fixtures. Both states keep `golden compare`
    // green because the candidates never enter `golden/`.
    let blessed_paths = list_fixtures(&blessed);
    if blessed_paths.is_empty() {
        assert_eq!(
            fs::read_dir(&blessed)
                .expect("blessed directory exists")
                .filter_map(Result::ok)
                .filter(|entry| entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "fastform"))
                .count(),
            0
        );
    } else {
        let blessed_names: Vec<String> = blessed_paths
            .iter()
            .map(|path| {
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .expect("fixture name is UTF-8")
                    .to_owned()
            })
            .collect();
        assert_eq!(blessed_names, expected_names);
        for name in FIXTURE_NAMES {
            assert_eq!(
                fs::read(blessed.join(format!("{name}.fastform"))).expect("read blessed"),
                generate_fixture(name).expect("known fixture")
            );
        }
    }
    golden_tree_matches_manifest(&root).expect("golden compare is green");
    let manifest_text = fs::read_to_string(root.join("golden").join("manifest.blake3"))
        .expect("golden manifest reads");
    for line in manifest_text.lines() {
        assert!(
            !line.contains("golden-candidates"),
            "candidates are not golden data"
        );
        assert!(
            !line.contains("  reports/"),
            "golden manifest lists only golden/ paths"
        );
    }
}
