//! `xtask release-check`: the local L4 release gate (`design/50 §12.4`).
//!
//! The gate is split in two layers:
//!
//! - [`check`] evaluates a repository root plus externally observed facts
//!   ([`External`]). Integration tests build throwaway fixture trees and call
//!   it directly; no device numbers are fabricated in the real repository.
//! - [`run`] is the CLI: it observes the machine gates and `codesign`, then
//!   calls [`check`]. It never signs, uploads, blesses, fills artifacts, runs
//!   W3 or lowers a pinned limit.
//!
//! `--ci-unsigned` is a `CODE_SIGNING_ALLOWED=NO` compile-check mode: it never
//! treats an unsigned build as signed, marks the signing/TestFlight gates
//! `UNSIGNED`, and always exits NO-GO.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};
use serde_json::Value;
use walkdir::WalkDir;

/// External gates whose commands the CLI runs and observes.
pub const EXTERNAL_GATE_IDS: &[&str] = &[
    "machine.verify_l2",
    "machine.nextest",
    "machine.doc_tests",
    "machine.codegen",
    "machine.test_manifest",
    "machine.agents",
    "machine.tasks",
    "abi.ffi_smoke",
    "abi.wit_contracts",
];

/// External commands behind [`EXTERNAL_GATE_IDS`]: `(id, program, args)`.
const EXTERNAL_COMMANDS: &[(&str, &str, &[&str])] = &[
    ("machine.verify_l2", "mise", &["run", "verify-l2"]),
    (
        "machine.nextest",
        "cargo",
        &["nextest", "run", "--workspace", "--locked"],
    ),
    (
        "machine.doc_tests",
        "cargo",
        &["test", "--workspace", "--doc"],
    ),
    (
        "machine.codegen",
        "cargo",
        &["run", "-q", "-p", "xtask", "--", "codegen", "--check"],
    ),
    (
        "machine.test_manifest",
        "cargo",
        &["run", "-q", "-p", "xtask", "--", "test-manifest", "check"],
    ),
    (
        "machine.agents",
        "cargo",
        &["run", "-q", "-p", "xtask", "--", "agents", "check"],
    ),
    (
        "machine.tasks",
        "cargo",
        &["run", "-q", "-p", "xtask", "--", "tasks", "check"],
    ),
    ("abi.ffi_smoke", "mise", &["run", "ffi-smoke"]),
    (
        "abi.wit_contracts",
        "cargo",
        &[
            "test",
            "--locked",
            "-p",
            "fastform-conformance",
            "--test",
            "wit_contract",
        ],
    ),
];

/// The honesty statement printed in every report (design/50 §12.4 item 10).
pub const HONESTY: &str = "release-check verifies presence, schema, signature and hashes; \
it cannot prove human authorship of artifacts. Textual claims without an artifact are not \
evidence. Go/no-go is signed by a human.";

const MIB: u64 = 1024 * 1024;
const METRICS_ARTIFACT: &str = "reports/ios/metrics.csv";
const PUSH_ARTIFACT: &str = "reports/ios/push.csv";
const RC_SIZE_ARTIFACT: &str = "reports/ios/rc-size.csv";

/// Arguments of `xtask release-check`.
#[derive(Debug, Clone, clap::Args)]
pub struct Args {
    /// Repository root to inspect.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub root: PathBuf,
    /// CI compile-check mode: does not run codesign and never counts unsigned
    /// as signed; the result is always NO-GO.
    #[arg(long)]
    pub ci_unsigned: bool,
}

/// Gate verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    NoGo,
    Unsigned,
}

impl Status {
    /// Textual label used in the report.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NoGo => "NO-GO",
            Self::Unsigned => "UNSIGNED",
        }
    }
}

/// One gate result.
#[derive(Debug, Clone)]
pub struct Gate {
    pub id: &'static str,
    pub status: Status,
    pub detail: String,
}

/// The release-check report.
#[derive(Debug, Clone)]
pub struct Report {
    pub gates: Vec<Gate>,
    pub unsigned: bool,
    pub honesty: String,
}

impl Report {
    /// Go only when every gate is `ok` and the run was not unsigned.
    #[must_use]
    pub fn is_go(&self) -> bool {
        !self.unsigned && self.gates.iter().all(|gate| gate.status == Status::Ok)
    }

    /// Looks up a gate by id.
    #[must_use]
    pub fn gate(&self, id: &str) -> Option<&Gate> {
        self.gates.iter().find(|gate| gate.id == id)
    }

    /// The id of the first failing gate, if any.
    #[must_use]
    pub fn first_failure(&self) -> Option<&Gate> {
        self.gates.iter().find(|gate| gate.status != Status::Ok)
    }

    /// Renders the human-readable report.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        for gate in &self.gates {
            let _ = writeln!(
                out,
                "{:<32} {:<8} {}",
                gate.id,
                gate.status.label(),
                gate.detail
            );
        }
        let _ = writeln!(out, "honesty: {}", self.honesty);
        let verdict = if self.is_go() { "GO" } else { "NO-GO" };
        let _ = writeln!(out, "release-check: {verdict}");
        out
    }
}

/// One observed external command gate.
#[derive(Debug, Clone)]
pub struct ExternalGate {
    pub id: &'static str,
    pub ok: bool,
    pub detail: String,
}

/// Observed codesign result for the archive/app bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signature {
    Signed {
        team_identifier: String,
        ad_hoc: bool,
    },
    Unsigned,
    Unavailable,
}

/// Facts the CLI observes by running external commands.
#[derive(Debug, Clone)]
pub struct External {
    pub gates: Vec<ExternalGate>,
    pub signature: Signature,
}

impl External {
    /// Fixture helper: every external command passed and the app is signed.
    #[must_use]
    pub fn all_ok() -> Self {
        Self {
            gates: EXTERNAL_GATE_IDS
                .iter()
                .map(|id| ExternalGate {
                    id,
                    ok: true,
                    detail: "ok (fixture)".to_owned(),
                })
                .collect(),
            signature: Signature::Signed {
                team_identifier: "A68XWF77X2".to_owned(),
                ad_hoc: false,
            },
        }
    }
}

type Outcome = Result<String, String>;

fn push_outcome(gates: &mut Vec<Gate>, id: &'static str, outcome: Outcome) {
    match outcome {
        Ok(detail) => gates.push(Gate {
            id,
            status: Status::Ok,
            detail,
        }),
        Err(detail) => gates.push(Gate {
            id,
            status: Status::NoGo,
            detail,
        }),
    }
}

fn read_bytes(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    std::fs::read(root.join(rel)).map_err(|error| format!("{rel}: {error}"))
}

fn read_text(root: &Path, rel: &str) -> Result<String, String> {
    let bytes = read_bytes(root, rel)?;
    String::from_utf8(bytes).map_err(|error| format!("{rel}: not UTF-8: {error}"))
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn file_sha256(root: &Path, rel: &str) -> Result<String, String> {
    Ok(sha256_hex(&read_bytes(root, rel)?))
}

fn is_hex_digest(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Debug, Clone)]
struct Csv {
    header: Vec<String>,
    rows: Vec<Vec<String>>,
}

fn parse_csv_text(rel: &str, text: &str) -> Result<Csv, String> {
    let mut lines = text.lines().map(|line| line.trim_end_matches('\r'));
    let header_line = lines
        .next()
        .ok_or_else(|| format!("{rel}: empty CSV (missing header)"))?;
    if header_line.trim().is_empty() {
        return Err(format!("{rel}: empty CSV header"));
    }
    let header = header_line
        .split(',')
        .map(|cell| cell.trim().to_owned())
        .collect::<Vec<_>>();
    let mut rows = Vec::new();
    for (index, line) in lines.enumerate() {
        let line_number = index + 2;
        if line.trim().is_empty() {
            continue;
        }
        let cells = line.split(',').map(str::to_owned).collect::<Vec<_>>();
        if cells.len() != header.len() {
            return Err(format!(
                "{rel}:{line_number}: expected {} columns, got {} (`{line}`)",
                header.len(),
                cells.len()
            ));
        }
        rows.push(cells);
    }
    Ok(Csv { header, rows })
}

fn parse_csv(root: &Path, rel: &str, expected_header: &[&str]) -> Result<Csv, String> {
    let text = read_text(root, rel)?;
    let csv = parse_csv_text(rel, &text)?;
    let expected = expected_header
        .iter()
        .map(|cell| (*cell).to_owned())
        .collect::<Vec<_>>();
    if csv.header != expected {
        return Err(format!(
            "{rel}: header drift: expected `{}`, got `{}`",
            expected_header.join(","),
            csv.header.join(",")
        ));
    }
    Ok(csv)
}

impl Csv {
    fn column(&self, name: &str) -> Option<usize> {
        self.header.iter().position(|cell| cell == name)
    }

    fn cell<'a>(&self, row: &'a [String], name: &str) -> Result<&'a str, String> {
        let index = self
            .column(name)
            .ok_or_else(|| format!("missing column `{name}`"))?;
        row.get(index)
            .map(String::as_str)
            .ok_or_else(|| format!("missing cell for column `{name}`"))
    }
}

fn parse_u64(value: &str, what: &str) -> Result<u64, String> {
    value
        .trim()
        .parse::<u64>()
        .map_err(|error| format!("{what}: not an unsigned integer `{value}` ({error})"))
}

fn percentile(values: &[u64], p: usize) -> Option<u64> {
    if values.is_empty() || p == 0 || p > 100 {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let rank = (p * sorted.len()).div_ceil(100);
    sorted.get(rank.saturating_sub(1)).copied()
}

fn section_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let start = text.find(marker)? + marker.len();
    let body = &text[start..];
    let end = body.find("\n## ").map_or(body.len(), |index| index + 1);
    Some(&body[..end])
}

fn parse_table_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return None;
    }
    let cells = trimmed
        .trim_matches('|')
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect::<Vec<_>>();
    if cells
        .iter()
        .all(|cell| cell.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
    {
        return None;
    }
    Some(cells)
}

fn table_rows(section: &str) -> Vec<Vec<String>> {
    section.lines().filter_map(parse_table_row).collect()
}

fn first_backtick_path(cell: &str) -> Option<&str> {
    let start = cell.find('`')?;
    let rest = &cell[start + 1..];
    let end = rest.find('`')?;
    Some(rest[..end].trim())
}

fn trim_backticks(cell: &str) -> &str {
    cell.trim().trim_matches('`').trim()
}

fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit())
    {
        return false;
    }
    let month = value[5..7].parse::<u32>().unwrap_or(0);
    let day = value[8..10].parse::<u32>().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn check_external(external: &External) -> Vec<Gate> {
    let mut gates = Vec::new();
    for id in EXTERNAL_GATE_IDS {
        let outcome = match external.gates.iter().find(|gate| gate.id == *id) {
            Some(gate) if gate.ok => Ok(gate.detail.clone()),
            Some(gate) => Err(format!("external gate `{id}` failed: {}", gate.detail)),
            None => Err(format!("external gate `{id}` was not observed")),
        };
        push_outcome(&mut gates, id, outcome);
    }
    gates
}

#[expect(
    clippy::too_many_lines,
    reason = "ABI/version gate checks six contract assertions in order"
)]
fn check_abi(root: &Path, gates: &mut Vec<Gate>) {
    // Assert 2: FF_API_VERSION == 3 and the C header matches.
    push_outcome(
        gates,
        "abi.ff_api_version",
        (|| {
            let source = read_text(root, "crates/fastform-ffi/src/lib.rs")?;
            let version = source
                .lines()
                .find_map(|line| {
                    let trimmed = line.trim();
                    let rest = trimmed.strip_prefix("pub const FF_API_VERSION: u32 = ")?;
                    rest.strip_suffix(';')
                })
                .ok_or_else(|| {
                    "crates/fastform-ffi/src/lib.rs: `pub const FF_API_VERSION: u32 = ...;` not found"
                        .to_owned()
                })?;
            if version.trim() != "3" {
                return Err(format!("FF_API_VERSION is `{version}`, expected `3`"));
            }
            let header = read_text(root, "contracts/ffi/fastform.h")?;
            if !header.contains("ff_api_version") {
                return Err("contracts/ffi/fastform.h does not declare ff_api_version".to_owned());
            }
            Ok(
                "FF_API_VERSION=3; header declares ff_api_version; artifact crates/fastform-ffi/src/lib.rs"
                    .to_owned(),
            )
        })(),
    );

    // Assert 2: the five design/49 ABI static_asserts are present.
    push_outcome(
        gates,
        "abi.static_asserts",
        (|| {
            let header = read_text(root, "contracts/ffi/fastform.h")?;
            let expected = [
                ("FfSample", 32),
                ("FfVertex", 24),
                ("FfObjId", 16),
                ("FfBrushParams", 16),
                ("FfDrawBatch", 16),
            ];
            let mut missing = Vec::new();
            for (name, size) in expected {
                let needle = format!("_Static_assert(sizeof({name}) == {size},");
                if !header.contains(&needle) {
                    missing.push(format!("{name} == {size}"));
                }
            }
            if !missing.is_empty() {
                return Err(format!(
                    "contracts/ffi/fastform.h missing design/49 static asserts: {}",
                    missing.join(", ")
                ));
            }
            Ok(format!(
                "5 design/49 static asserts present; artifact contracts/ffi/fastform.h sha256={}",
                file_sha256(root, "contracts/ffi/fastform.h")?
            ))
        })(),
    );

    // Assert 2: WIT parses and the package version is 1.1.0.
    push_outcome(
        gates,
        "abi.wit_package",
        (|| {
            let violations = crate::checks::wit::check(root);
            if !violations.is_empty() {
                let rendered = violations
                    .iter()
                    .map(|violation| {
                        format!(
                            "{}:{}: {}",
                            violation.path.display(),
                            violation.line,
                            violation.rule
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(format!("WIT package validation failed: {rendered}"));
            }
            let dir = root.join(crate::checks::wit::CONTRACTS_DIR);
            let mut files = Vec::new();
            if dir.is_dir() {
                for entry in WalkDir::new(&dir).max_depth(1) {
                    let entry = entry.map_err(|error| format!("contracts/wit: {error}"))?;
                    if entry.file_type().is_file()
                        && entry.path().extension().is_some_and(|ext| ext == "wit")
                    {
                        files.push(entry.path().to_path_buf());
                    }
                }
            }
            if files.is_empty() {
                return Err("contracts/wit contains no .wit package".to_owned());
            }
            files.sort();
            for file in &files {
                let text = std::fs::read_to_string(file)
                    .map_err(|error| format!("{}: {error}", file.display()))?;
                if !text.contains("package fastform:api@1.1.0;") {
                    return Err(format!(
                        "{}: expected `package fastform:api@1.1.0;`",
                        file.display()
                    ));
                }
            }
            Ok(format!(
                "WIT validates; package fastform:api@1.1.0; files={}",
                files.len()
            ))
        })(),
    );

    // Assert 2: selection contract exists and uses the shared tool-error type.
    push_outcome(
        gates,
        "abi.wit_selection",
        (|| {
            let path = "contracts/wit/selection.wit";
            let text = read_text(root, path)?;
            if !text.contains("interface selection") {
                return Err(format!("{path}: selection interface missing"));
            }
            if !text.contains("tool-error") || text.contains("variant tool-error") {
                return Err(format!(
                    "{path}: must use the shared types tool-error, not redeclare it"
                ));
            }
            Ok(format!(
                "{path}: selection interface uses shared tool-error; sha256={}",
                file_sha256(root, path)?
            ))
        })(),
    );

    // Assert 2: crash.json matches the generated Rust schema.
    push_outcome(
        gates,
        "abi.crash_schema",
        (|| {
            let committed = read_text(root, "contracts/schema/crash.json")?;
            let generated = fastform_diagnostics::crash_schema();
            if committed.trim() != generated.trim() {
                return Err("contracts/schema/crash.json drifted from codegen".to_owned());
            }
            Ok(format!(
                "contracts/schema/crash.json matches codegen; sha256={}",
                file_sha256(root, "contracts/schema/crash.json")?
            ))
        })(),
    );

    // Assert 2: format_version and container_version unchanged (v1).
    push_outcome(
        gates,
        "abi.format_version",
        (|| {
            let decode = read_text(root, "crates/fastform-api/src/cbor/decode.rs")?;
            if !decode.contains("format_version > 1") || !decode.contains("format_version != 1") {
                return Err(
                    "crates/fastform-api/src/cbor/decode.rs: format_version v1 pins not found"
                        .to_owned(),
                );
            }
            Ok(format!(
                "format_version remains v1; artifact crates/fastform-api/src/cbor/decode.rs sha256={}",
                file_sha256(root, "crates/fastform-api/src/cbor/decode.rs")?
            ))
        })(),
    );
    push_outcome(
        gates,
        "abi.container_version",
        (|| {
            let container = read_text(root, "crates/fastform-api/src/cbor/container.rs")?;
            if !container.contains("const CONTAINER_VERSION: u16 = 1;") {
                return Err(
                    "crates/fastform-api/src/cbor/container.rs: CONTAINER_VERSION must remain 1"
                        .to_owned(),
                );
            }
            Ok(format!(
                "CONTAINER_VERSION=1; artifact crates/fastform-api/src/cbor/container.rs sha256={}",
                file_sha256(root, "crates/fastform-api/src/cbor/container.rs")?
            ))
        })(),
    );
}

fn measure_csv(csv: &Csv, spec: &str) -> Result<usize, String> {
    if spec == "rows" {
        return Ok(csv.rows.len());
    }
    if spec == "mismatches" {
        let outcome = csv
            .column("outcome")
            .ok_or_else(|| "measure mismatches requires column `outcome`".to_owned())?;
        let expected = csv
            .column("expected")
            .ok_or_else(|| "measure mismatches requires column `expected`".to_owned())?;
        return Ok(csv
            .rows
            .iter()
            .filter(|row| row[outcome] != row[expected])
            .count());
    }
    if let Some(name) = spec.strip_prefix("distinct:") {
        let index = csv
            .column(name)
            .ok_or_else(|| format!("measure `{spec}`: column `{name}` missing"))?;
        let values = csv
            .rows
            .iter()
            .map(|row| row[index].as_str())
            .collect::<BTreeSet<_>>();
        return Ok(values.len());
    }
    if let Some(name) = spec.strip_prefix("column:") {
        if csv.rows.len() != 1 {
            return Err(format!(
                "measure `{spec}` needs exactly one data row, got {}",
                csv.rows.len()
            ));
        }
        return csv
            .cell(&csv.rows[0], name)?
            .trim()
            .parse::<usize>()
            .map_err(|error| {
                format!("measure `{spec}`: column `{name}` is not a number: {error}")
            });
    }
    if let Some(name) = spec.strip_prefix("sum:") {
        let index = csv
            .column(name)
            .ok_or_else(|| format!("measure `{spec}`: column `{name}` missing"))?;
        let mut sum = 0usize;
        for row in &csv.rows {
            let value = row[index].trim().parse::<usize>().map_err(|error| {
                format!(
                    "measure `{spec}`: `{}` is not a number: {error}",
                    row[index]
                )
            })?;
            sum = sum
                .checked_add(value)
                .ok_or_else(|| format!("measure `{spec}`: sum overflow"))?;
        }
        return Ok(sum);
    }
    if let Some(rest) = spec.strip_prefix("percentile:") {
        let (name, percentile_text) = rest
            .rsplit_once(':')
            .ok_or_else(|| format!("measure `{spec}` is not percentile:<column>:<p>"))?;
        let p = percentile_text
            .parse::<usize>()
            .map_err(|error| format!("measure `{spec}`: bad percentile: {error}"))?;
        if !(1..=100).contains(&p) {
            return Err(format!("measure `{spec}`: percentile {p} out of range"));
        }
        let index = csv
            .column(name)
            .ok_or_else(|| format!("measure `{spec}`: column `{name}` missing"))?;
        let mut values = Vec::with_capacity(csv.rows.len());
        for row in &csv.rows {
            values.push(row[index].trim().parse::<u64>().map_err(|error| {
                format!(
                    "measure `{spec}`: `{}` is not a number: {error}",
                    row[index]
                )
            })?);
        }
        let value =
            percentile(&values, p).ok_or_else(|| format!("measure `{spec}` needs data rows"))?;
        return usize::try_from(value).map_err(|error| format!("measure `{spec}`: {error}"));
    }
    Err(format!("unknown CSV measure `{spec}`"))
}

fn measure_artifact(root: &Path, artifact: &str, spec: &str) -> Result<usize, String> {
    let path = root.join(artifact);
    if spec == "files" {
        if !path.is_dir() {
            return Err(format!(
                "measure `files` needs a directory: `{artifact}` is not a directory"
            ));
        }
        let count = WalkDir::new(&path)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .count();
        return Ok(count);
    }
    let text = read_text(root, artifact)?;
    let extension = path.extension().and_then(|value| value.to_str());
    match extension {
        Some("csv") => {
            let csv = parse_csv_text(artifact, &text)?;
            measure_csv(&csv, spec)
        }
        Some("json") => {
            let pointer = spec
                .strip_prefix("json-len:")
                .ok_or_else(|| format!("unknown JSON measure `{spec}` for `{artifact}`"))?;
            let value: Value = serde_json::from_str(&text)
                .map_err(|error| format!("{artifact}: parse JSON: {error}"))?;
            let target = value
                .pointer(pointer)
                .ok_or_else(|| format!("{artifact}: pointer `{pointer}` is missing"))?;
            match target {
                Value::Array(items) => Ok(items.len()),
                Value::Object(map) => Ok(map.len()),
                other => Err(format!(
                    "{artifact}: pointer `{pointer}` is not an array/object: {other}"
                )),
            }
        }
        Some("toml") => {
            let key = spec
                .strip_prefix("toml-array:")
                .ok_or_else(|| format!("unknown TOML measure `{spec}` for `{artifact}`"))?;
            let value: toml::Value = toml::from_str(&text)
                .map_err(|error| format!("{artifact}: parse TOML: {error}"))?;
            value
                .get(key)
                .and_then(toml::Value::as_array)
                .map(Vec::len)
                .ok_or_else(|| format!("{artifact}: `{key}` is not an array"))
        }
        _ => Err(format!(
            "unsupported artifact `{artifact}` for measure `{spec}`"
        )),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "milestone gate checks status, cited numbers and golden candidates together"
)]
fn check_milestone(root: &Path, gates: &mut Vec<Gate>) {
    let milestone_path = "plan/milestones/M5.md";
    let text = match read_text(root, milestone_path) {
        Ok(text) => text,
        Err(error) => {
            for id in [
                "milestone.m5_status",
                "milestone.numbers",
                "milestone.golden_candidates",
            ] {
                push_outcome(gates, id, Err(error.clone()));
            }
            return;
        }
    };

    // Assert 3: M5 header status is review or signed; `accepted` is rejected.
    push_outcome(gates, "milestone.m5_status", {
        let first = text.lines().next().unwrap_or("").trim();
        match first {
            "status: review" | "status: signed" => Ok(format!("{milestone_path}: {first}")),
            "status: accepted" => Err(format!(
                "{milestone_path}: status: accepted is not a signature; canonical statuses are review -> signed"
            )),
            other => Err(format!(
                "{milestone_path}: unrecognized status line `{other}`; expected `status: review` or `status: signed`"
            )),
        }
    });

    // Assert 3: every cited M5 number resolves to an existing committed artifact.
    push_outcome(
        gates,
        "milestone.numbers",
        (|| {
            if !text.contains("Гейт: plan_m5_numbers_cite_existing_artifacts") {
                return Err(format!(
                    "{milestone_path}: missing `Гейт: plan_m5_numbers_cite_existing_artifacts`"
                ));
            }
            if text.contains("plan_m4_numbers_cite_existing_artifacts") {
                return Err(format!(
                    "{milestone_path}: must not reuse `plan_m4_numbers_cite_existing_artifacts`"
                ));
            }
            let section = section_after(&text, "### Числа")
                .ok_or_else(|| format!("{milestone_path}: `### Числа` section missing"))?;
            let mut rows = table_rows(section).into_iter();
            let header = rows
                .next()
                .ok_or_else(|| format!("{milestone_path}: numbers table missing"))?;
            let expected = [
                "Порог",
                "Факт",
                "Вердикт",
                "Артефакт",
                "N",
                "Мера",
                "Подтверждение человека",
            ];
            if header != expected {
                return Err(format!(
                    "{milestone_path}: numbers table header drifted: {header:?}"
                ));
            }
            let mut checked = 0usize;
            for cells in rows {
                if cells.len() != expected.len() {
                    return Err(format!(
                        "{milestone_path}: malformed numbers row: {cells:?}"
                    ));
                }
                let text_row = format!("{}: {}", cells[0], cells[1]);
                let fact = &cells[1];
                let verdict = &cells[2];
                let artifact = &cells[3];
                let n = cells[4].trim().parse::<usize>().map_err(|error| {
                    format!("{milestone_path}: `{text_row}`: N is not a number: {error}")
                })?;
                if verdict.is_empty() {
                    return Err(format!("{milestone_path}: `{text_row}`: empty verdict"));
                }
                let lower_verdict = verdict.to_ascii_lowercase();
                if lower_verdict.contains("pending") || verdict.trim() == "not measured" {
                    return Err(format!(
                        "{milestone_path}: `{text_row}`: human-pending/unmeasured row in numbers table"
                    ));
                }
                if !cells[6].trim().is_empty() {
                    return Err(format!(
                        "{milestone_path}: `{text_row}`: measured row must not carry an approval"
                    ));
                }
                if n == 0 {
                    return Err(format!(
                        "{milestone_path}: `{text_row}`: N must be positive"
                    ));
                }
                if artifact.starts_with('/')
                    || artifact.contains("..")
                    || artifact.starts_with("target/")
                    || artifact.starts_with(".superpowers/")
                {
                    return Err(format!(
                        "{milestone_path}: `{text_row}`: artifact must be committed repository-relative evidence: `{artifact}`"
                    ));
                }
                if !fact.contains(&n.to_string()) {
                    return Err(format!(
                        "{milestone_path}: `{text_row}`: fact `{fact}` does not state N={n}"
                    ));
                }
                if !root.join(artifact).exists() {
                    return Err(format!(
                        "{milestone_path}: `{text_row}`: artifact `{artifact}` does not exist"
                    ));
                }
                let recomputed = measure_artifact(root, artifact, &cells[5])
                    .map_err(|error| format!("{milestone_path}: `{text_row}`: {error}"))?;
                if recomputed != n {
                    return Err(format!(
                        "{milestone_path}: `{text_row}`: N={n} disagrees with `{artifact}` ({recomputed})"
                    ));
                }
                checked += 1;
            }
            if checked == 0 {
                return Err(format!("{milestone_path}: numbers table has no rows"));
            }
            Ok(format!(
                "{checked} number row(s) cite existing measured artifacts; gate: plan_m5_numbers_cite_existing_artifacts; artifact {milestone_path} sha256={}",
                file_sha256(root, milestone_path)?
            ))
        })(),
    );

    // Assert 3: golden candidates outside golden/ match the manifest; golden/
    // documents require a bless record.
    push_outcome(
        gates,
        "milestone.golden_candidates",
        (|| {
            let golden_root = root.join("golden");
            let manifest = golden_root.join("manifest.blake3");
            crate::golden::compare(&golden_root, &manifest).map_err(|error| {
                format!("golden/ does not match golden/manifest.blake3: {error}")
            })?;
            let doc_dir = golden_root.join("documents");
            let has_documents = doc_dir.is_dir()
                && WalkDir::new(&doc_dir)
                    .max_depth(1)
                    .into_iter()
                    .filter_map(Result::ok)
                    .any(|entry| {
                        entry.file_type().is_file()
                            && entry
                                .path()
                                .extension()
                                .is_some_and(|ext| ext == "fastform")
                    });
            if has_documents && !root.join("reports/ios/golden-bless.json").is_file() {
                return Err(
                "golden/documents contains documents but reports/ios/golden-bless.json is missing: candidates cannot live in golden/ without a human bless record"
                    .to_owned(),
            );
            }
            Ok(format!(
                "golden/ matches manifest; documents_in_golden={has_documents}; manifest sha256={}",
                file_sha256(root, "golden/manifest.blake3")?
            ))
        })(),
    );
}

const ALLOWED_METRICS: &[&str] = &[
    "w1a.latency",
    "w8.cold_start",
    "w8.activation",
    "w8.first_stroke",
    "canvas.frame",
    "scene.build",
    "scene.rebuild",
    "edit.incremental",
    "selection.preview",
    "hit_test",
    "tool.update",
    "doc.save",
    "doc.open",
    "edit.restyle",
    "stroke.preview_replay",
    "import.resource.finish",
    "export",
];

const ALLOWED_SCOPES: &[&str] = &[
    "strokes=10000",
    "strokes=1000",
    "samples=2000",
    "samples=5000",
    "import",
    "w1a.cold",
    "w1a.warm",
    "w8.cold_start",
    "w8.activation",
    "w8.first_stroke",
];

/// A metric/scope probe with pinned M5-D8 percentiles, or presence-only when
/// no numeric threshold is pinned (`w8.activation`).
struct MetricProbe {
    metric: &'static str,
    scope: &'static str,
    percentiles: &'static [(usize, u64)],
    label: &'static str,
}

const METRIC_PROBES: &[MetricProbe] = &[
    MetricProbe {
        metric: "w1a.latency",
        scope: "w1a.cold",
        percentiles: &[(95, 55_000_000), (99, 60_000_000)],
        label: "p95<=55ms, p99<=60ms",
    },
    MetricProbe {
        metric: "w1a.latency",
        scope: "w1a.warm",
        percentiles: &[(95, 55_000_000), (99, 60_000_000)],
        label: "p95<=55ms, p99<=60ms",
    },
    MetricProbe {
        metric: "w8.cold_start",
        scope: "w8.cold_start",
        percentiles: &[(100, 400_000_000)],
        label: "p100<=400ms",
    },
    MetricProbe {
        metric: "w8.activation",
        scope: "w8.activation",
        percentiles: &[],
        label: "present (no pinned numeric threshold)",
    },
    MetricProbe {
        metric: "w8.first_stroke",
        scope: "w8.first_stroke",
        percentiles: &[(100, 500_000_000)],
        label: "p100<=500ms",
    },
    MetricProbe {
        metric: "scene.rebuild",
        scope: "strokes=10000",
        percentiles: &[(95, 16_700_000)],
        label: "p95<=16.7ms",
    },
    MetricProbe {
        metric: "edit.incremental",
        scope: "strokes=10000",
        percentiles: &[(95, 16_700_000)],
        label: "p95<=16.7ms",
    },
    MetricProbe {
        metric: "selection.preview",
        scope: "strokes=10000",
        percentiles: &[(95, 16_700_000)],
        label: "p95<=16.7ms",
    },
    MetricProbe {
        metric: "hit_test",
        scope: "strokes=10000",
        percentiles: &[(95, 1_000_000)],
        label: "p95<=1ms",
    },
    MetricProbe {
        metric: "tool.update",
        scope: "strokes=10000",
        percentiles: &[(95, 2_000_000)],
        label: "p95<=2ms",
    },
    MetricProbe {
        metric: "doc.save",
        scope: "strokes=1000",
        percentiles: &[(95, 16_700_000)],
        label: "p95<=16.7ms",
    },
    MetricProbe {
        metric: "doc.save",
        scope: "strokes=10000",
        percentiles: &[(95, 100_000_000)],
        label: "p95<=100ms",
    },
    MetricProbe {
        metric: "doc.open",
        scope: "strokes=10000",
        percentiles: &[(95, 100_000_000)],
        label: "p95<=100ms",
    },
    MetricProbe {
        metric: "edit.restyle",
        scope: "samples=5000",
        percentiles: &[(95, 16_700_000)],
        label: "p95<=16.7ms",
    },
    MetricProbe {
        metric: "stroke.preview_replay",
        scope: "samples=2000",
        percentiles: &[(95, 4_000_000)],
        label: "p95<=4ms",
    },
    MetricProbe {
        metric: "import.resource.finish",
        scope: "import",
        percentiles: &[(95, 16_700_000)],
        label: "p95<=16.7ms",
    },
];

fn scope_allowed_for_metric(metric: &str, scope: &str) -> bool {
    match metric {
        "w1a.latency" => matches!(scope, "w1a.cold" | "w1a.warm"),
        "w8.cold_start" | "w8.activation" | "w8.first_stroke" => scope == metric,
        "scene.rebuild" | "edit.incremental" | "selection.preview" | "hit_test" | "tool.update"
        | "doc.open" => scope == "strokes=10000",
        "doc.save" => matches!(scope, "strokes=1000" | "strokes=10000"),
        "edit.restyle" => scope == "samples=5000",
        "stroke.preview_replay" => scope == "samples=2000",
        "import.resource.finish" => scope == "import",
        "canvas.frame" | "scene.build" | "export" => ALLOWED_SCOPES.contains(&scope),
        _ => false,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "device metrics gate validates schema, scope, thresholds and details in one pass"
)]
fn check_device_metrics(root: &Path) -> Outcome {
    let csv = parse_csv(
        root,
        METRICS_ARTIFACT,
        &["run", "target", "metric", "scope", "sample", "duration_ns"],
    )?;
    let sha = file_sha256(root, METRICS_ARTIFACT)?;
    if csv.rows.is_empty() {
        return Err(format!("{METRICS_ARTIFACT}: no data rows"));
    }
    let mut by_probe: BTreeMap<(&str, &str), Vec<u64>> = BTreeMap::new();
    for (index, row) in csv.rows.iter().enumerate() {
        let line = index + 2;
        let run = csv.cell(row, "run")?;
        let target = csv.cell(row, "target")?;
        let metric = csv.cell(row, "metric")?;
        let scope = csv.cell(row, "scope")?;
        let sample = csv.cell(row, "sample")?;
        let duration = csv.cell(row, "duration_ns")?;
        if run.trim().is_empty() {
            return Err(format!("{METRICS_ARTIFACT}:{line}: empty run"));
        }
        if target != "device" {
            return Err(format!(
                "{METRICS_ARTIFACT}:{line}: rejected target `{target}` for a device gate (must be `device`)"
            ));
        }
        if !ALLOWED_METRICS.contains(&metric) {
            return Err(format!(
                "{METRICS_ARTIFACT}:{line}: unknown metric `{metric}`"
            ));
        }
        if !ALLOWED_SCOPES.contains(&scope) {
            return Err(format!(
                "{METRICS_ARTIFACT}:{line}: unknown scope `{scope}`"
            ));
        }
        if !scope_allowed_for_metric(metric, scope) {
            return Err(format!(
                "{METRICS_ARTIFACT}:{line}: metric `{metric}` does not use scope `{scope}`"
            ));
        }
        parse_u64(sample, &format!("{METRICS_ARTIFACT}:{line}: sample"))?;
        let value = parse_u64(duration, &format!("{METRICS_ARTIFACT}:{line}: duration_ns"))?;
        by_probe.entry((metric, scope)).or_default().push(value);
    }

    let mut lines = Vec::new();
    let mut failures = Vec::new();
    for probe in METRIC_PROBES {
        let values = by_probe
            .get(&(probe.metric, probe.scope))
            .cloned()
            .unwrap_or_default();
        let n = values.len();
        if n == 0 {
            let line = format!(
                "{}[scope={}]: threshold {}; fact missing; verdict FAIL; N=0; artifact {METRICS_ARTIFACT}; sha256={sha}",
                probe.metric, probe.scope, probe.label
            );
            failures.push(line.clone());
            lines.push(line);
            continue;
        }
        if probe.percentiles.is_empty() {
            let max = values.iter().copied().max().unwrap_or(0);
            let line = format!(
                "{}[scope={}]: threshold {}; fact max={max}ns; verdict ok; N={n}; artifact {METRICS_ARTIFACT}; sha256={sha}",
                probe.metric, probe.scope, probe.label
            );
            lines.push(line);
            continue;
        }
        let mut facts = Vec::new();
        let mut ok = true;
        for (p, threshold) in probe.percentiles {
            let Some(fact) = percentile(&values, *p) else {
                ok = false;
                continue;
            };
            let verdict = fact <= *threshold;
            ok &= verdict;
            facts.push(format!(
                "p{p}={fact}ns {} {threshold}ns ({})",
                if verdict { "<=" } else { ">" },
                if verdict { "ok" } else { "FAIL" }
            ));
        }
        let line = format!(
            "{}[scope={}]: threshold {}; fact {}; verdict {}; N={n}; artifact {METRICS_ARTIFACT}; sha256={sha}",
            probe.metric,
            probe.scope,
            probe.label,
            facts.join(", "),
            if ok { "ok" } else { "FAIL" }
        );
        if !ok {
            failures.push(line.clone());
        }
        lines.push(line);
    }
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    Ok(lines.join(" | "))
}

fn check_device_push(root: &Path) -> Outcome {
    let csv = parse_csv(
        root,
        PUSH_ARTIFACT,
        &["run", "target", "stroke", "push", "samples", "duration_ns"],
    )?;
    let sha = file_sha256(root, PUSH_ARTIFACT)?;
    let mut durations = Vec::new();
    for (index, row) in csv.rows.iter().enumerate() {
        let line = index + 2;
        let run = csv.cell(row, "run")?;
        let target = csv.cell(row, "target")?;
        let stroke = csv.cell(row, "stroke")?;
        let push = csv.cell(row, "push")?;
        let samples = csv.cell(row, "samples")?;
        let duration = csv.cell(row, "duration_ns")?;
        if run.trim().is_empty() {
            return Err(format!("{PUSH_ARTIFACT}:{line}: empty run"));
        }
        if target != "device" {
            return Err(format!(
                "{PUSH_ARTIFACT}:{line}: rejected target `{target}` for a device gate (must be `device`)"
            ));
        }
        parse_u64(stroke, &format!("{PUSH_ARTIFACT}:{line}: stroke"))?;
        parse_u64(push, &format!("{PUSH_ARTIFACT}:{line}: push"))?;
        let samples = parse_u64(samples, &format!("{PUSH_ARTIFACT}:{line}: samples"))?;
        if samples != 480 {
            return Err(format!(
                "{PUSH_ARTIFACT}:{line}: gate rows require samples=480, got {samples}"
            ));
        }
        durations.push(parse_u64(
            duration,
            &format!("{PUSH_ARTIFACT}:{line}: duration_ns"),
        )?);
    }
    if durations.is_empty() {
        return Err(format!("{PUSH_ARTIFACT}: no data rows"));
    }
    let n = durations.len();
    let p99 = percentile(&durations, 99).unwrap_or(u64::MAX);
    let threshold = 800_000;
    let ok = p99 <= threshold;
    let line = format!(
        "push[scope=samples=480]: threshold p99<=0.8ms (800000ns); fact p99={p99}ns; verdict {}; N={n}; artifact {PUSH_ARTIFACT}; sha256={sha}",
        if ok { "ok" } else { "FAIL" }
    );
    if !ok {
        return Err(line);
    }
    Ok(line)
}

fn hash_tree(path: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(path) {
        let entry = entry.map_err(|error| format!("{}: {error}", path.display()))?;
        if entry.file_type().is_file() {
            let relative = entry
                .path()
                .strip_prefix(path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            files.push((
                relative.to_string_lossy().replace('\\', "/"),
                entry.path().to_path_buf(),
            ));
        }
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    if files.is_empty() {
        return Err(format!("{}: empty directory", path.display()));
    }
    let mut bytes = Vec::new();
    for (relative, file) in files {
        bytes.extend_from_slice(relative.as_bytes());
        bytes.push(0);
        let content =
            std::fs::read(&file).map_err(|error| format!("{}: {error}", file.display()))?;
        bytes.extend_from_slice(&content);
        bytes.push(0);
    }
    Ok(sha256_hex(&bytes))
}

#[expect(
    clippy::too_many_lines,
    reason = "RC size gate validates footprint rows, archive sha256 and provenance in one pass"
)]
fn check_device_rc_size(root: &Path) -> Outcome {
    let csv = parse_csv(
        root,
        RC_SIZE_ARTIFACT,
        &[
            "run",
            "kind",
            "target",
            "metric",
            "value",
            "unit",
            "provenance",
        ],
    )?;
    let sha = file_sha256(root, RC_SIZE_ARTIFACT)?;
    let mut footprint_count = 0usize;
    let mut archive_count = 0usize;
    let mut footprint_max = 0u64;
    let mut import_rows = 0usize;
    let mut archive_max = 0u64;
    for (index, row) in csv.rows.iter().enumerate() {
        let line = index + 2;
        let run = csv.cell(row, "run")?;
        let kind = csv.cell(row, "kind")?;
        let target = csv.cell(row, "target")?;
        let metric = csv.cell(row, "metric")?;
        let value_text = csv.cell(row, "value")?;
        let unit = csv.cell(row, "unit")?;
        let provenance = csv.cell(row, "provenance")?;
        if run.trim().is_empty() {
            return Err(format!("{RC_SIZE_ARTIFACT}:{line}: empty run"));
        }
        let value = parse_u64(value_text, &format!("{RC_SIZE_ARTIFACT}:{line}: value"))?;
        match kind {
            "footprint" => {
                if target != "device" {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: rejected target `{target}` for footprint (must be `device`)"
                    ));
                }
                if metric != "phys_footprint" {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: kind=footprint requires metric=phys_footprint, got `{metric}`"
                    ));
                }
                if unit != "bytes" {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: kind=footprint requires unit=bytes, got `{unit}`"
                    ));
                }
                let trace = provenance
                    .strip_prefix("instruments:")
                    .ok_or_else(|| {
                        format!(
                            "{RC_SIZE_ARTIFACT}:{line}: footprint provenance must be `instruments:<trace/name>`, got `{provenance}`"
                        )
                    })?;
                if trace.trim().is_empty() {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: footprint provenance is missing the trace name"
                    ));
                }
                let limit = 250 * MIB;
                if value > limit {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: physical footprint {value} bytes exceeds 250 MiB ({limit})"
                    ));
                }
                if provenance.to_ascii_lowercase().contains("import") {
                    import_rows += 1;
                    let cap = 96 * MIB;
                    if value > cap {
                        return Err(format!(
                            "{RC_SIZE_ARTIFACT}:{line}: incremental import footprint {value} bytes exceeds 96 MiB ({cap}); stop and escalate, do not lower the cap"
                        ));
                    }
                }
                footprint_count += 1;
                footprint_max = footprint_max.max(value);
            }
            "archive" => {
                if !matches!(target, "archive" | "ios") {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: rejected target `{target}` for archive (must be `archive` or `ios`)"
                    ));
                }
                if !matches!(metric, "app_bytes" | "ipa_bytes") {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: kind=archive requires metric=app_bytes|ipa_bytes, got `{metric}`"
                    ));
                }
                if unit != "bytes" {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: kind=archive requires unit=bytes, got `{unit}`"
                    ));
                }
                let rest = provenance
                    .strip_prefix("sha256:")
                    .ok_or_else(|| {
                        format!(
                            "{RC_SIZE_ARTIFACT}:{line}: archive provenance must start with `sha256:`, got `{provenance}`"
                        )
                    })?;
                let (digest, path_part) = rest.split_once(';').ok_or_else(|| {
                    format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive provenance must be `sha256:<64hex>;path=<repo-relative>`"
                    )
                })?;
                if !is_hex_digest(digest, 64)
                    || digest.bytes().any(|byte| byte.is_ascii_uppercase())
                {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive sha256 `{digest}` is not 64 lowercase hex chars"
                    ));
                }
                let path = path_part.strip_prefix("path=").ok_or_else(|| {
                    format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive provenance missing `path=` (`{path_part}`)"
                    )
                })?;
                if path.is_empty()
                    || path.starts_with('/')
                    || path.contains('\\')
                    || path.split('/').any(|part| part == "..")
                {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive path must be repository-relative: `{path}`"
                    ));
                }
                let full = root.join(path);
                let actual = if full.is_file() {
                    file_sha256(root, path)?
                } else if full.is_dir() {
                    hash_tree(&full)?
                } else {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive provenance path `{path}` does not exist"
                    ));
                };
                if actual != digest {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive sha256 mismatch for `{path}`: recorded {digest}, actual {actual}"
                    ));
                }
                let limit = 50 * MIB;
                if value > limit {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive size {value} bytes exceeds 50 MB ({limit})"
                    ));
                }
                archive_count += 1;
                archive_max = archive_max.max(value);
            }
            other => {
                return Err(format!(
                    "{RC_SIZE_ARTIFACT}:{line}: unknown kind `{other}` (expected footprint or archive)"
                ));
            }
        }
    }
    if footprint_count == 0 {
        return Err(format!("{RC_SIZE_ARTIFACT}: no kind=footprint rows"));
    }
    if import_rows == 0 {
        return Err(format!(
            "{RC_SIZE_ARTIFACT}: no incremental import footprint row (kind=footprint with provenance instruments:<import trace>)"
        ));
    }
    if archive_count == 0 {
        return Err(format!("{RC_SIZE_ARTIFACT}: no kind=archive rows"));
    }
    Ok(format!(
        "footprint[target=device]: threshold <=250MiB, import<=96MiB; fact max={footprint_max}bytes; verdict ok; N={footprint_count}; artifact {RC_SIZE_ARTIFACT}; sha256={sha} | archive[target=archive|ios]: threshold <=50MB; fact max={archive_max}bytes; verdict ok; N={archive_count}; artifact {RC_SIZE_ARTIFACT}; sha256={sha}"
    ))
}

fn host_detail(
    name: &str,
    threshold: &str,
    fact: &str,
    ok: bool,
    n: usize,
    artifact: &str,
    sha: &str,
) -> String {
    format!(
        "{name}: threshold {threshold}; fact {fact}; verdict {}; N={n}; artifact {artifact}; sha256={sha}",
        if ok { "ok" } else { "FAIL" }
    )
}

fn check_host_w2(root: &Path) -> Outcome {
    let artifact = "reports/rc/w2.csv";
    let csv = parse_csv(
        root,
        artifact,
        &["run", "metric", "scope", "sample", "duration_ns"],
    )?;
    let sha = file_sha256(root, artifact)?;
    let mut values = Vec::new();
    for (index, row) in csv.rows.iter().enumerate() {
        let line = index + 2;
        if csv.cell(row, "run")?.trim().is_empty() {
            return Err(format!("{artifact}:{line}: empty run"));
        }
        if csv.cell(row, "metric")?.trim().is_empty() {
            return Err(format!("{artifact}:{line}: empty metric"));
        }
        let scope = csv.cell(row, "scope")?;
        if scope != "proxy" {
            return Err(format!(
                "{artifact}:{line}: host artifact must be scoped `proxy`; got `{scope}` (do not mix proxy and device)"
            ));
        }
        parse_u64(
            csv.cell(row, "sample")?,
            &format!("{artifact}:{line}: sample"),
        )?;
        values.push(parse_u64(
            csv.cell(row, "duration_ns")?,
            &format!("{artifact}:{line}: duration_ns"),
        )?);
    }
    if values.is_empty() {
        return Err(format!("{artifact}: no data rows"));
    }
    let n = values.len();
    let p99 = percentile(&values, 99).unwrap_or(u64::MAX);
    let ok = p99 <= 1000;
    let detail = host_detail(
        "w2[scope=proxy]",
        "p99<=1us (1000ns)",
        &format!("p99={p99}ns"),
        ok,
        n,
        artifact,
        &sha,
    );
    if ok { Ok(detail) } else { Err(detail) }
}

fn check_host_t0_batch(root: &Path) -> Outcome {
    let artifact = "reports/rc/t0_batch.csv";
    let csv = parse_csv(
        root,
        artifact,
        &["run", "brush", "samples", "push", "duration_ns"],
    )?;
    let sha = file_sha256(root, artifact)?;
    let mut values = Vec::new();
    for (index, row) in csv.rows.iter().enumerate() {
        let line = index + 2;
        if csv.cell(row, "run")?.trim().is_empty() {
            return Err(format!("{artifact}:{line}: empty run"));
        }
        if csv.cell(row, "brush")?.trim().is_empty() {
            return Err(format!("{artifact}:{line}: empty brush"));
        }
        let samples = parse_u64(
            csv.cell(row, "samples")?,
            &format!("{artifact}:{line}: samples"),
        )?;
        if samples != 480 {
            return Err(format!(
                "{artifact}:{line}: T0 batch gate requires samples=480, got {samples}"
            ));
        }
        parse_u64(csv.cell(row, "push")?, &format!("{artifact}:{line}: push"))?;
        values.push(parse_u64(
            csv.cell(row, "duration_ns")?,
            &format!("{artifact}:{line}: duration_ns"),
        )?);
    }
    if values.is_empty() {
        return Err(format!("{artifact}: no data rows"));
    }
    let n = values.len();
    let p99 = percentile(&values, 99).unwrap_or(u64::MAX);
    let ok = p99 <= 800_000;
    let detail = host_detail(
        "t0_batch[samples=480]",
        "p99<=0.8ms (800000ns)",
        &format!("p99={p99}ns"),
        ok,
        n,
        artifact,
        &sha,
    );
    if ok { Ok(detail) } else { Err(detail) }
}

fn check_host_samples(
    root: &Path,
    artifact: &str,
    name: &str,
    required_samples: u64,
    threshold: u64,
    threshold_label: &str,
) -> Outcome {
    let csv = parse_csv(
        root,
        artifact,
        &["run", "samples", "scope", "sample", "duration_ns"],
    )?;
    let sha = file_sha256(root, artifact)?;
    let mut values = Vec::new();
    for (index, row) in csv.rows.iter().enumerate() {
        let line = index + 2;
        if csv.cell(row, "run")?.trim().is_empty() {
            return Err(format!("{artifact}:{line}: empty run"));
        }
        let samples = parse_u64(
            csv.cell(row, "samples")?,
            &format!("{artifact}:{line}: samples"),
        )?;
        if samples != required_samples {
            return Err(format!(
                "{artifact}:{line}: {name} requires samples={required_samples}, got {samples}"
            ));
        }
        let scope = csv.cell(row, "scope")?;
        if scope != "proxy" {
            return Err(format!(
                "{artifact}:{line}: host artifact must be scoped `proxy`; got `{scope}` (do not mix proxy and device)"
            ));
        }
        parse_u64(
            csv.cell(row, "sample")?,
            &format!("{artifact}:{line}: sample"),
        )?;
        values.push(parse_u64(
            csv.cell(row, "duration_ns")?,
            &format!("{artifact}:{line}: duration_ns"),
        )?);
    }
    if values.is_empty() {
        return Err(format!("{artifact}: no data rows"));
    }
    let n = values.len();
    let p95 = percentile(&values, 95).unwrap_or(u64::MAX);
    let ok = p95 <= threshold;
    let detail = host_detail(
        &format!("{name}[samples={required_samples},scope=proxy]"),
        threshold_label,
        &format!("p95={p95}ns"),
        ok,
        n,
        artifact,
        &sha,
    );
    if ok { Ok(detail) } else { Err(detail) }
}

fn check_host_import(root: &Path) -> Outcome {
    let artifact = "reports/rc/import_finish.csv";
    let csv = parse_csv(
        root,
        artifact,
        &["run", "png_bytes", "scope", "sample", "duration_ns"],
    )?;
    let sha = file_sha256(root, artifact)?;
    let mut values = Vec::new();
    for (index, row) in csv.rows.iter().enumerate() {
        let line = index + 2;
        if csv.cell(row, "run")?.trim().is_empty() {
            return Err(format!("{artifact}:{line}: empty run"));
        }
        let png_bytes = parse_u64(
            csv.cell(row, "png_bytes")?,
            &format!("{artifact}:{line}: png_bytes"),
        )?;
        if png_bytes == 0 {
            return Err(format!("{artifact}:{line}: png_bytes must be positive"));
        }
        let scope = csv.cell(row, "scope")?;
        if scope != "proxy" {
            return Err(format!(
                "{artifact}:{line}: host artifact must be scoped `proxy`; got `{scope}` (do not mix proxy and device)"
            ));
        }
        parse_u64(
            csv.cell(row, "sample")?,
            &format!("{artifact}:{line}: sample"),
        )?;
        values.push(parse_u64(
            csv.cell(row, "duration_ns")?,
            &format!("{artifact}:{line}: duration_ns"),
        )?);
    }
    if values.is_empty() {
        return Err(format!("{artifact}: no data rows"));
    }
    let n = values.len();
    let p95 = percentile(&values, 95).unwrap_or(u64::MAX);
    let ok = p95 <= 16_700_000;
    let detail = host_detail(
        "import_finish[scope=proxy]",
        "p95<=16.7ms (16700000ns)",
        &format!("p95={p95}ns"),
        ok,
        n,
        artifact,
        &sha,
    );
    if ok { Ok(detail) } else { Err(detail) }
}

fn check_host_memory(root: &Path) -> Outcome {
    let artifact = "reports/rc/memory_host.csv";
    let csv = parse_csv(root, artifact, &["run", "phase", "peak_bytes", "scope"])?;
    let sha = file_sha256(root, artifact)?;
    let expected_phases = ["off_main", "owner", "finish", "baseline"];
    let mut seen = BTreeSet::new();
    let mut max_peak = 0u64;
    for (index, row) in csv.rows.iter().enumerate() {
        let line = index + 2;
        if csv.cell(row, "run")?.trim().is_empty() {
            return Err(format!("{artifact}:{line}: empty run"));
        }
        let phase = csv.cell(row, "phase")?;
        if !expected_phases.contains(&phase) {
            return Err(format!(
                "{artifact}:{line}: unknown memory phase `{phase}` (expected off_main|owner|finish|baseline)"
            ));
        }
        seen.insert(phase.to_owned());
        let scope = csv.cell(row, "scope")?;
        if scope != "proxy" {
            return Err(format!(
                "{artifact}:{line}: host artifact must be scoped `proxy`; got `{scope}` (do not mix proxy and device)"
            ));
        }
        let peak = parse_u64(
            csv.cell(row, "peak_bytes")?,
            &format!("{artifact}:{line}: peak_bytes"),
        )?;
        max_peak = max_peak.max(peak);
    }
    let expected: BTreeSet<String> = expected_phases
        .iter()
        .map(|phase| (*phase).to_owned())
        .collect();
    if seen != expected {
        return Err(format!(
            "{artifact}: memory accounting phases incomplete: missing {:?}",
            expected.difference(&seen).collect::<Vec<_>>()
        ));
    }
    let n = csv.rows.len();
    let ok = max_peak <= 96 * MIB;
    let detail = host_detail(
        "memory_host[scope=proxy]",
        "peak<=96MiB (100663296 bytes)",
        &format!("max={max_peak}bytes"),
        ok,
        n,
        artifact,
        &sha,
    );
    if ok { Ok(detail) } else { Err(detail) }
}

fn check_host(root: &Path, gates: &mut Vec<Gate>) {
    push_outcome(gates, "host.w2", check_host_w2(root));
    push_outcome(gates, "host.t0_batch", check_host_t0_batch(root));
    push_outcome(
        gates,
        "host.restyle_replay",
        check_host_samples(
            root,
            "reports/rc/restyle_replay.csv",
            "restyle_replay",
            5000,
            16_700_000,
            "p95<=16.7ms (16700000ns)",
        ),
    );
    push_outcome(
        gates,
        "host.preview_replay",
        check_host_samples(
            root,
            "reports/rc/preview_replay.csv",
            "preview_replay",
            2000,
            4_000_000,
            "p95<=4ms (4000000ns)",
        ),
    );
    push_outcome(gates, "host.import_finish", check_host_import(root));
    push_outcome(gates, "host.memory_host", check_host_memory(root));
}

const CHECKLIST: &str = "reports/ios/device-checklist.md";
const CANVAS_GOLDEN: &str = "apps/ios/Tests/Conformance/canvas-golden-ios.json";
const GOLDEN_BLESS: &str = "reports/ios/golden-bless.json";

fn check_human_checklist(root: &Path) -> Outcome {
    let text = read_text(root, CHECKLIST)?;
    if text.to_lowercase().contains("pending") {
        return Err(format!(
            "{CHECKLIST}: checklist still contains `pending`; every item must be checked by a human"
        ));
    }
    let signature_line = text
        .lines()
        .find(|line| {
            let lower = line.to_lowercase();
            lower.contains("подпись человека") || lower.contains("human signature")
        })
        .ok_or_else(|| format!("{CHECKLIST}: no `Подпись человека` line found"))?;
    let tail = signature_line
        .split_once(':')
        .map_or(signature_line, |(_, tail)| tail);
    let signature = tail.trim().trim_matches('*').trim();
    let signature_lower = signature.to_lowercase();
    if signature.is_empty()
        || signature.contains("____")
        || signature
            .chars()
            .all(|ch| matches!(ch, '_' | '-' | '*' | ' ' | '.' | '/' | '\\'))
        || signature_lower.contains("pending")
        || signature_lower.contains("ожидает")
        || signature_lower.contains("placeholder")
    {
        return Err(format!(
            "{CHECKLIST}: human signature is missing or a placeholder (`{signature}`)"
        ));
    }
    Ok(format!(
        "{CHECKLIST}: no pending items; human signature present (`{signature}`); sha256={}",
        file_sha256(root, CHECKLIST)?
    ))
}

fn check_human_artifact_sha(root: &Path) -> Outcome {
    let text = read_text(root, CHECKLIST)?;
    let mut verified = BTreeSet::new();
    let mut verified_count = 0usize;
    for line in text.lines() {
        let Some(cells) = parse_table_row(line) else {
            continue;
        };
        if cells.len() < 2 {
            continue;
        }
        let path = first_backtick_path(&cells[0]).unwrap_or_else(|| trim_backticks(&cells[0]));
        if !path.starts_with("reports/ios/") {
            continue;
        }
        let recorded = cells[1].trim();
        if recorded.is_empty()
            || recorded
                .chars()
                .all(|ch| matches!(ch, '_' | '-' | ' ' | '.'))
        {
            return Err(format!(
                "{CHECKLIST}: SHA-256 placeholder for `{path}`; human must record the hash"
            ));
        }
        if path.contains('*') {
            let (dir_name, file_pattern) = path
                .rsplit_once('/')
                .ok_or_else(|| format!("{CHECKLIST}: malformed glob path `{path}`"))?;
            let suffix = file_pattern.strip_prefix('*').ok_or_else(|| {
                format!("{CHECKLIST}: only leading `*` globs are supported (`{path}`)")
            })?;
            let dir = root.join(dir_name);
            if !dir.is_dir() {
                return Err(format!(
                    "{CHECKLIST}: directory `{dir_name}` for `{path}` does not exist"
                ));
            }
            let mut matched = Vec::new();
            for entry in WalkDir::new(&dir).max_depth(1) {
                let entry = entry.map_err(|error| format!("{dir_name}: {error}"))?;
                if !entry.file_type().is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy();
                if name.ends_with(suffix) {
                    matched.push(format!("{dir_name}/{name}"));
                }
            }
            matched.sort();
            if matched.is_empty() {
                return Err(format!("{CHECKLIST}: pattern `{path}` matches no files"));
            }
            let recorded_lower = recorded.to_lowercase();
            for rel in matched {
                let sha = file_sha256(root, &rel)?;
                if !recorded_lower.contains(&sha) {
                    return Err(format!(
                        "{CHECKLIST}: sha256 mismatch for `{rel}` (recorded `{recorded}`, actual `{sha}`)"
                    ));
                }
                verified.insert(rel);
                verified_count += 1;
            }
        } else {
            if path.starts_with('/') || path.split('/').any(|part| part == "..") {
                return Err(format!(
                    "{CHECKLIST}: artifact path must be repository-relative: `{path}`"
                ));
            }
            let full = root.join(path);
            if !full.is_file() {
                return Err(format!("{CHECKLIST}: artifact `{path}` does not exist"));
            }
            let sha = file_sha256(root, path)?;
            if !recorded.eq_ignore_ascii_case(&sha) {
                return Err(format!(
                    "{CHECKLIST}: sha256 mismatch for `{path}` (recorded `{recorded}`, actual `{sha}`)"
                ));
            }
            verified.insert(path.to_owned());
            verified_count += 1;
        }
    }
    for required in [
        "reports/ios/metrics.csv",
        "reports/ios/push.csv",
        "reports/ios/rc-size.csv",
        "reports/ios/golden-bless.json",
    ] {
        if !verified.contains(required) {
            return Err(format!(
                "{CHECKLIST}: SHA-256 table does not verify required artifact `{required}`"
            ));
        }
    }
    Ok(format!(
        "{verified_count} checklist SHA-256 row(s) verified against reports/ios/*; checklist sha256={}",
        file_sha256(root, CHECKLIST)?
    ))
}

fn check_human_canvas_golden(root: &Path) -> Outcome {
    let text = read_text(root, CANVAS_GOLDEN)?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("{CANVAS_GOLDEN}: invalid JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| format!("{CANVAS_GOLDEN}: expected a JSON object"))?;
    let schema = object
        .get("schema")
        .and_then(Value::as_str)
        .unwrap_or("<missing>");
    if schema != "fastform.canvas.golden/1" {
        return Err(format!(
            "{CANVAS_GOLDEN}: schema `{schema}` is not `fastform.canvas.golden/1`"
        ));
    }
    let bless = object
        .get("human_bless")
        .and_then(Value::as_str)
        .unwrap_or("<missing>");
    if bless != "blessed" {
        return Err(format!(
            "{CANVAS_GOLDEN}: human_bless is `{bless}`, expected `blessed`"
        ));
    }
    Ok(format!(
        "{CANVAS_GOLDEN}: human_bless=blessed; sha256={}",
        file_sha256(root, CANVAS_GOLDEN)?
    ))
}

fn manifest_entries(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut entries = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            return Err(format!("manifest line {} is empty", index + 1));
        }
        let (hash, path) = line
            .split_once("  ")
            .ok_or_else(|| format!("manifest line {} is not `<hash>  <path>`", index + 1))?;
        if !is_hex_digest(hash, 64) || hash.bytes().any(|byte| byte.is_ascii_uppercase()) {
            return Err(format!(
                "manifest line {}: `{hash}` is not 64 lowercase hex chars",
                index + 1
            ));
        }
        if path.is_empty() || path.starts_with('/') || path.split('/').any(|part| part == "..") {
            return Err(format!(
                "manifest line {}: path must be relative: `{path}`",
                index + 1
            ));
        }
        if entries.insert(path.to_owned(), hash.to_owned()).is_some() {
            return Err(format!(
                "manifest line {}: duplicate path `{path}`",
                index + 1
            ));
        }
    }
    Ok(entries)
}

fn check_human_golden_bless(root: &Path) -> Outcome {
    let record_text = read_text(root, GOLDEN_BLESS)?;
    let record: Value = serde_json::from_str(&record_text)
        .map_err(|error| format!("{GOLDEN_BLESS}: invalid JSON: {error}"))?;
    let object = record
        .as_object()
        .ok_or_else(|| format!("{GOLDEN_BLESS}: expected a JSON object"))?;
    let field = |key: &str| -> Result<&str, String> {
        object
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{GOLDEN_BLESS}: missing string field `{key}`"))
    };
    let schema = field("schema")?;
    if schema != "fastform.golden-bless/1" {
        return Err(format!(
            "{GOLDEN_BLESS}: schema `{schema}` is not `fastform.golden-bless/1`"
        ));
    }
    let blessed_by = field("blessed_by")?;
    if blessed_by != "human" {
        return Err(format!(
            "{GOLDEN_BLESS}: blessed_by is `{blessed_by}`, expected `human`"
        ));
    }
    let blessed_at = field("blessed_at")?;
    if !is_iso_date(blessed_at) {
        return Err(format!(
            "{GOLDEN_BLESS}: blessed_at `{blessed_at}` is not an ISO date YYYY-MM-DD"
        ));
    }

    let manifest_bytes = read_bytes(root, "golden/manifest.blake3")?;
    let manifest = String::from_utf8(manifest_bytes.clone())
        .map_err(|error| format!("golden/manifest.blake3: not UTF-8: {error}"))?;
    let manifest_hash = blake3_hex(&manifest_bytes);
    let recorded_manifest = field("manifest_blake3")?;
    if recorded_manifest != manifest_hash {
        return Err(format!(
            "{GOLDEN_BLESS}: manifest_blake3 mismatch (recorded {recorded_manifest}, actual {manifest_hash})"
        ));
    }

    let entries = manifest_entries(&manifest)?;
    let expected_documents: BTreeMap<String, String> = entries
        .iter()
        .filter(|(path, _)| path.starts_with("documents/") && path.ends_with(".fastform"))
        .map(|(path, hash)| (path.clone(), hash.clone()))
        .collect();
    if expected_documents.is_empty() {
        return Err(
            "golden/manifest.blake3 has no golden/documents/*.fastform entries to bless".to_owned(),
        );
    }
    let documents = object
        .get("documents")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{GOLDEN_BLESS}: missing `documents` object"))?;
    let mut recorded_documents = BTreeMap::new();
    for (key, value) in documents {
        let hash = value
            .as_str()
            .ok_or_else(|| format!("{GOLDEN_BLESS}: documents[`{key}`] is not a hash string"))?;
        let normalized = key.strip_prefix("golden/").unwrap_or(key);
        if normalized.starts_with('/')
            || normalized.split('/').any(|part| part == "..")
            || !normalized.starts_with("documents/")
        {
            return Err(format!(
                "{GOLDEN_BLESS}: documents key `{key}` is not under golden/documents/"
            ));
        }
        recorded_documents.insert(normalized.to_owned(), hash.to_owned());
    }
    if recorded_documents != expected_documents {
        return Err(format!(
            "{GOLDEN_BLESS}: documents map differs from golden/manifest.blake3 (expected {} entries, recorded {})",
            expected_documents.len(),
            recorded_documents.len()
        ));
    }

    let canvas_bless = field("canvas_human_bless")?;
    if canvas_bless != "blessed" {
        return Err(format!(
            "{GOLDEN_BLESS}: canvas_human_bless is `{canvas_bless}`, expected `blessed`"
        ));
    }
    let canvas_hash = file_sha256(root, CANVAS_GOLDEN)?;
    let recorded_canvas = field("canvas_golden_sha256")?;
    if recorded_canvas != canvas_hash {
        return Err(format!(
            "{GOLDEN_BLESS}: canvas_golden_sha256 mismatch (recorded {recorded_canvas}, actual {canvas_hash})"
        ));
    }
    Ok(format!(
        "{GOLDEN_BLESS}: schema=fastform.golden-bless/1; blessed_by=human; blessed_at={blessed_at}; manifest_blake3={manifest_hash}; documents={}; canvas_golden_sha256={canvas_hash}; sha256={}",
        recorded_documents.len(),
        sha256_hex(record_text.as_bytes())
    ))
}

fn check_human_golden_documents(root: &Path) -> Outcome {
    let manifest_bytes = read_bytes(root, "golden/manifest.blake3")?;
    let manifest = String::from_utf8(manifest_bytes)
        .map_err(|error| format!("golden/manifest.blake3: not UTF-8: {error}"))?;
    let entries = manifest_entries(&manifest)?;
    let documents: Vec<&String> = entries
        .keys()
        .filter(|path| path.starts_with("documents/") && path.ends_with(".fastform"))
        .collect();
    if documents.is_empty() {
        return Err("golden/manifest.blake3 has no documents/*.fastform entries".to_owned());
    }
    for document in &documents {
        let full = root.join("golden").join(document);
        if !full.is_file() {
            return Err(format!("golden/{document}: golden document missing"));
        }
    }
    let golden_root = root.join("golden");
    let manifest_path = golden_root.join("manifest.blake3");
    crate::golden::compare(&golden_root, &manifest_path)
        .map_err(|error| format!("golden/ does not match manifest: {error}"))?;
    Ok(format!(
        "golden/ matches manifest with {} document(s); manifest sha256={}",
        documents.len(),
        sha256_hex(manifest.as_bytes())
    ))
}

fn check_milestone_signed(root: &Path, rel: &str) -> Outcome {
    let text = read_text(root, rel)?;
    let first = text.lines().next().unwrap_or("").trim();
    match first {
        "status: signed" => Ok(format!("{rel}: status: signed")),
        "status: accepted" => Err(format!(
            "{rel}: status: accepted is not a signature; canonical statuses are review -> signed"
        )),
        "status: review" => Err(format!(
            "{rel}: status: review; human signature `status: signed` required"
        )),
        other => Err(format!(
            "{rel}: unrecognized status line `{other}`; expected `status: signed`"
        )),
    }
}

fn check_human(root: &Path, gates: &mut Vec<Gate>) {
    push_outcome(gates, "human.checklist", check_human_checklist(root));
    push_outcome(gates, "human.artifact_sha", check_human_artifact_sha(root));
    push_outcome(
        gates,
        "human.canvas_golden",
        check_human_canvas_golden(root),
    );
    push_outcome(gates, "human.golden_bless", check_human_golden_bless(root));
    push_outcome(
        gates,
        "human.golden_documents",
        check_human_golden_documents(root),
    );
    push_outcome(
        gates,
        "human.m3_signed",
        check_milestone_signed(root, "plan/milestones/M3.md"),
    );
    push_outcome(
        gates,
        "human.m4_signed",
        check_milestone_signed(root, "plan/milestones/M4.md"),
    );
}

#[derive(Debug, Clone)]
struct Confirmation {
    date: String,
    d7: char,
    testflight: char,
}

fn document_queue_word() -> String {
    ["Document", "Queue"].concat()
}

fn parse_confirmation(text: &str) -> Result<Option<Confirmation>, String> {
    let lines = text
        .lines()
        .filter(|line| line.trim_start().starts_with("M5-D15-CONFIRMED"))
        .collect::<Vec<_>>();
    if lines.is_empty() {
        return Ok(None);
    }
    if lines.len() > 1 {
        return Err("multiple M5-D15-CONFIRMED lines in tracked plan/milestones/M5.md".to_owned());
    }
    let rest = lines[0]
        .trim_start()
        .strip_prefix("M5-D15-CONFIRMED")
        .unwrap_or("")
        .trim();
    let mut fields = BTreeMap::new();
    for token in rest.split_whitespace() {
        let (key, value) = token
            .split_once('=')
            .ok_or_else(|| format!("malformed M5-D15-CONFIRMED field `{token}`"))?;
        if fields.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("duplicate M5-D15-CONFIRMED field `{key}`"));
        }
    }
    for key in fields.keys() {
        if !["date", "W3", "P7b_DocumentQueue", "TestFlight", "D7"].contains(&key.as_str()) {
            return Err(format!("unknown M5-D15-CONFIRMED field `{key}`"));
        }
    }
    let date = fields
        .get("date")
        .ok_or_else(|| "M5-D15-CONFIRMED missing `date=YYYY-MM-DD`".to_owned())?
        .clone();
    if !is_iso_date(&date) {
        return Err(format!(
            "M5-D15-CONFIRMED `date={date}` is not a valid ISO date YYYY-MM-DD"
        ));
    }
    let w3 = fields
        .get("W3")
        .ok_or_else(|| "M5-D15-CONFIRMED missing `W3=M6`".to_owned())?;
    if w3 != "M6" {
        return Err(format!(
            "M5-D15-CONFIRMED `W3={w3}` is invalid; the only confirmed value is `W3=M6`"
        ));
    }
    let p7b = fields
        .get("P7b_DocumentQueue")
        .ok_or_else(|| "M5-D15-CONFIRMED missing `P7b_DocumentQueue=excluded`".to_owned())?;
    if p7b != "excluded" {
        return Err(format!(
            "M5-D15-CONFIRMED `P7b_DocumentQueue={p7b}` is invalid; expected `excluded`"
        ));
    }
    let testflight = fields
        .get("TestFlight")
        .ok_or_else(|| "M5-D15-CONFIRMED missing `TestFlight=a|b`".to_owned())?
        .clone();
    let d7 = fields
        .get("D7")
        .ok_or_else(|| "M5-D15-CONFIRMED missing `D7=a|b`".to_owned())?
        .clone();
    if !matches!(testflight.as_str(), "a" | "b") || !matches!(d7.as_str(), "a" | "b") {
        return Err(format!(
            "M5-D15-CONFIRMED invalid TestFlight={testflight} D7={d7}; expected a or b"
        ));
    }
    if testflight != d7 {
        return Err(format!(
            "M5-D15-CONFIRMED TestFlight={testflight} disagrees with D7={d7}"
        ));
    }
    Ok(Some(Confirmation {
        date,
        d7: d7.chars().next().unwrap_or('b'),
        testflight: testflight.chars().next().unwrap_or('b'),
    }))
}

fn go_no_go_rows(text: &str) -> Result<Vec<Vec<String>>, String> {
    let section = section_after(text, "## Go/no-go")
        .ok_or_else(|| "`## Go/no-go` section missing".to_owned())?;
    let rows = table_rows(section);
    if rows.len() < 2 {
        return Err("`## Go/no-go` table has no data rows".to_owned());
    }
    Ok(rows)
}

fn find_go_no_go_row<'a>(rows: &'a [Vec<String>], gate: &str) -> Result<&'a Vec<String>, String> {
    let row = rows
        .iter()
        .find(|cells| cells.first().is_some_and(|cell| cell == gate))
        .ok_or_else(|| format!("go/no-go row `{gate}` is missing"))?;
    if row.len() < 6 {
        return Err(format!(
            "go/no-go row `{gate}` is malformed ({} cells; expected 6)",
            row.len()
        ));
    }
    Ok(row)
}

fn row_status(row: &[String]) -> &str {
    row.last().map_or("", String::as_str).trim()
}

#[expect(
    clippy::too_many_lines,
    reason = "scope gate checks D15 confirmation, W3, W1-AΔ and TestFlight rows together"
)]
fn check_scope(root: &Path, gates: &mut Vec<Gate>) {
    let text = match read_text(root, "plan/milestones/M5.md") {
        Ok(text) => text,
        Err(error) => {
            for id in [
                "scope.d15",
                "scope.p7b",
                "scope.w3",
                "scope.w1ad",
                "scope.testflight",
            ] {
                push_outcome(gates, id, Err(error.clone()));
            }
            return;
        }
    };
    let parsed = parse_confirmation(&text);
    let confirmation_error = match &parsed {
        Ok(Some(_)) => None,
        Ok(None) => Some(
            "explicit dated M5-D15 confirmation missing in tracked plan/milestones/M5.md (expected line start `M5-D15-CONFIRMED date=YYYY-MM-DD W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b`); .superpowers is not tracked evidence"
                .to_owned(),
        ),
        Err(error) => Some(format!("invalid M5-D15 confirmation: {error}")),
    };
    let confirmation = parsed.as_ref().ok().and_then(Clone::clone);
    let rows = go_no_go_rows(&text);

    // scope.d15: explicit confirmation + active Scope M5-D15 row.
    push_outcome(
        gates,
        "scope.d15",
        (|| {
            let confirmation = confirmation
                .clone()
                .ok_or_else(|| confirmation_error.clone().unwrap_or_default())?;
            let rows = rows.clone()?;
            let row = find_go_no_go_row(&rows, "Scope M5-D15")?;
            let status = row_status(row);
            let lower = status.to_lowercase();
            if lower.contains("no-go")
                || lower.contains("не подтверждено")
                || lower.contains("pending")
            {
                return Err(format!(
                    "go/no-go Scope M5-D15 row is not active: `{status}`"
                ));
            }
            if !lower.contains("confirmed") || !status.contains(&confirmation.date) {
                return Err(format!(
                    "go/no-go Scope M5-D15 row must read `confirmed {}`, got `{status}`",
                    confirmation.date
                ));
            }
            Ok(format!(
                "M5-D15 confirmed {}: W3=M6, P7b/{} excluded, TestFlight={}, D7={}; row `{status}`",
                confirmation.date,
                document_queue_word(),
                confirmation.testflight,
                confirmation.d7
            ))
        })(),
    );

    // scope.p7b: confirmed exclusion and no P7b/P7b_DocumentQueue work package.
    push_outcome(
        gates,
        "scope.p7b",
        (|| {
            let confirmation = confirmation
                .clone()
                .ok_or_else(|| confirmation_error.clone().unwrap_or_default())?;
            let queue = document_queue_word();
            if let Some(work_packages) = section_after(&text, "## Work packages")
                && (work_packages.contains("P7b") || work_packages.contains(&queue))
            {
                return Err(format!(
                    "P7b/{queue} leaked into M5 work packages despite confirmed exclusion"
                ));
            }
            Ok(format!(
                "P7b/{queue} excluded from M5 and confirmed in M5-D15 ({})",
                confirmation.date
            ))
        })(),
    );

    // scope.w3: W3 stays open (M6) only under confirmed D15, never closed by M5 evidence.
    push_outcome(
        gates,
        "scope.w3",
        (|| {
            let confirmation = confirmation.clone().ok_or_else(|| {
                format!(
                    "W3 open (M6) requires confirmed M5-D15; {}",
                    confirmation_error.clone().unwrap_or_default()
                )
            })?;
            let rows = rows.clone()?;
            let row = find_go_no_go_row(&rows, "W3")?;
            let row_text = row.join(" | ").to_lowercase();
            for forbidden in [
                "reports/rc/",
                "reports/ios/",
                "t0_batch",
                "push.csv",
                "proxy",
                "w1a.latency",
            ] {
                if row_text.contains(forbidden) {
                    return Err(format!(
                        "W3 row uses M5 host/proxy evidence (`{forbidden}`); W3 is not measured or closed in M5: {}",
                        row.join(" | ")
                    ));
                }
            }
            let status = row_status(row);
            if status != "open (M6)" {
                return Err(format!(
                    "W3 row status must be `open (M6)` under confirmed D15, got `{status}`"
                ));
            }
            Ok(format!(
                "W3 open (M6) under confirmed M5-D15 ({}); not closed by T0 proxy/device; artifact `{}`",
                confirmation.date,
                row.get(3).map_or("", String::as_str)
            ))
        })(),
    );

    // scope.w1ad: W1-AΔ stays inherited, never closed by proxy/device evidence.
    push_outcome(
        gates,
        "scope.w1ad",
        (|| {
            let rows = rows.clone()?;
            let row = find_go_no_go_row(&rows, "W1-AΔ")?;
            let row_text = row.join(" | ").to_lowercase();
            for forbidden in [
                "reports/rc/",
                "reports/ios/",
                "t0_batch",
                "push.csv",
                "proxy",
            ] {
                if row_text.contains(forbidden) {
                    return Err(format!(
                        "W1-AΔ row uses M5 host/proxy/device evidence (`{forbidden}`); it remains inherited spike evidence: {}",
                        row.join(" | ")
                    ));
                }
            }
            let status = row_status(row);
            if !status.eq_ignore_ascii_case("inherited") {
                return Err(format!(
                    "W1-AΔ row status must be `inherited` (not closed by M5 proxy/device), got `{status}`"
                ));
            }
            Ok(format!(
                "W1-AΔ remains inherited (not closed by M5 proxy/device); artifact `{}`",
                row.get(3).map_or("", String::as_str)
            ))
        })(),
    );

    // scope.testflight: deferred only with explicit confirmed D7=b; D7=a needs an accepted build.
    push_outcome(
        gates,
        "scope.testflight",
        (|| {
            let confirmation = confirmation
            .clone()
            .ok_or_else(|| {
                format!(
                    "TestFlight deferral requires explicit confirmed D7=b (M5-D15 not confirmed): {}",
                    confirmation_error.clone().unwrap_or_default()
                )
            })?;
            let rows = rows.clone()?;
            let row = find_go_no_go_row(&rows, "TestFlight")?;
            let status = row_status(row);
            if confirmation.d7 == 'b' {
                let expected = format!("deferred (D7=b, confirmed {})", confirmation.date);
                if status == expected {
                    return Ok(format!(
                        "TestFlight deferred under confirmed D7=b ({}); row `{status}`",
                        confirmation.date
                    ));
                }
                let lower = status.to_lowercase();
                if lower.contains("deferred") && !status.contains("confirmed") {
                    return Err(format!(
                        "silent TestFlight deferral `{status}`: requires `{expected}` (explicit D7=b confirmation with date)"
                    ));
                }
                return Err(format!(
                    "TestFlight status `{status}` does not match confirmed D7=b form `{expected}`"
                ));
            }
            let lower = status.to_lowercase();
            let accepted = lower.contains("accepted") || lower.contains("принята");
            let blocked = lower.contains("pending")
                || lower.contains("deferred")
                || lower.contains("no-go")
                || lower.contains("не подтверждено");
            if accepted && !blocked {
                Ok(format!(
                    "TestFlight accepted build under confirmed D7=a ({}); row `{status}`",
                    confirmation.date
                ))
            } else {
                Err(format!(
                    "D7=a requires an accepted TestFlight build; status `{status}` is not accepted"
                ))
            }
        })(),
    );
}

const APP_BUNDLE_CANDIDATES: &[&str] = &[
    "target/FastFormDemo.xcarchive/Products/Applications/FastFormDemo.app",
    "apps/ios/build/Build/Products/Release-iphoneos/FastFormDemo.app",
];

fn find_app_bundle(root: &Path) -> Option<PathBuf> {
    APP_BUNDLE_CANDIDATES
        .iter()
        .map(|rel| root.join(rel))
        .find(|path| path.is_dir())
}

fn app_rel(root: &Path, app: &Path) -> String {
    app.strip_prefix(root)
        .unwrap_or(app)
        .to_string_lossy()
        .replace('\\', "/")
}

#[derive(Debug, Clone)]
enum PlistValue {
    String(String),
    Bool(bool),
    Other,
}

fn plist_value(xml: &str, key: &str) -> Option<PlistValue> {
    let needle = format!("<key>{key}</key>");
    let start = xml.find(&needle)? + needle.len();
    let rest = xml[start..].trim_start();
    if let Some(inner) = rest.strip_prefix("<string>") {
        let end = inner.find("</string>")?;
        return Some(PlistValue::String(inner[..end].to_owned()));
    }
    if let Some(inner) = rest.strip_prefix("<integer>") {
        let end = inner.find("</integer>")?;
        return Some(PlistValue::String(inner[..end].trim().to_owned()));
    }
    if rest.starts_with("<true/>") {
        return Some(PlistValue::Bool(true));
    }
    if rest.starts_with("<false/>") {
        return Some(PlistValue::Bool(false));
    }
    Some(PlistValue::Other)
}

fn is_version_0xy(value: &str) -> bool {
    let parts = value.split('.').collect::<Vec<_>>();
    parts.len() == 3
        && parts[0] == "0"
        && parts[1..]
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn plist_string(xml: &str, key: &str) -> Result<String, String> {
    match plist_value(xml, key) {
        Some(PlistValue::String(value)) => Ok(value),
        Some(PlistValue::Bool(_)) => Err(format!("{key} is a boolean, expected a string")),
        Some(PlistValue::Other) => Err(format!("{key} has an unsupported plist type")),
        None => Err(format!("{key} is missing")),
    }
}

fn check_build_ffi(root: &Path) -> Outcome {
    let paths = [
        "target/aarch64-apple-ios/release/libfastform_ffi.a",
        "apps/ios/Vendor/libfastform_ffi.a",
    ];
    let mut details = Vec::new();
    for rel in paths {
        let bytes = read_bytes(root, rel)?;
        if bytes.is_empty() {
            return Err(format!("{rel}: empty static library"));
        }
        if !bytes.starts_with(b"!<arch>\n") {
            return Err(format!(
                "{rel}: not an ar archive (`libfastform_ffi.a` for aarch64-apple-ios release)"
            ));
        }
        details.push(format!(
            "{rel} ({} bytes, sha256={})",
            bytes.len(),
            sha256_hex(&bytes)
        ));
    }
    Ok(format!(
        "release aarch64-apple-ios libfastform_ffi.a present: {}",
        details.join(", ")
    ))
}

fn check_build_archive(root: &Path) -> Outcome {
    let app = find_app_bundle(root).ok_or_else(|| {
        format!(
            "no .xcarchive/.app release bundle found (looked at {})",
            APP_BUNDLE_CANDIDATES.join(", ")
        )
    })?;
    let rel = app_rel(root, &app);
    let has_archive = app.join("Info.plist").is_file();
    if !has_archive {
        return Err(format!("{rel}: Info.plist missing from app bundle"));
    }
    Ok(format!(
        "release app bundle present: {rel} (inside .xcarchive: {})",
        rel.contains(".xcarchive")
    ))
}

fn check_build_signing(root: &Path, ci_unsigned: bool, external: &External) -> (Status, String) {
    if ci_unsigned {
        return (
            Status::Unsigned,
            "UNSIGNED: --ci-unsigned is a CODE_SIGNING_ALLOWED=NO compile-check; the app is not signed and cannot satisfy TestFlight; NO-GO"
                .to_owned(),
        );
    }
    let Some(app) = find_app_bundle(root) else {
        return (
            Status::NoGo,
            "no .xcarchive/.app release bundle to verify signature".to_owned(),
        );
    };
    let rel = app_rel(root, &app);
    match &external.signature {
        Signature::Signed {
            team_identifier,
            ad_hoc: false,
        } if !team_identifier.trim().is_empty() => (
            Status::Ok,
            format!(
                "{rel}: codesign --verify --deep --strict ok; TeamIdentifier={team_identifier}; not ad-hoc"
            ),
        ),
        Signature::Signed { ad_hoc: true, .. } => (
            Status::NoGo,
            format!("{rel}: ad-hoc signature is not a release signature"),
        ),
        Signature::Signed {
            team_identifier, ..
        } => (
            Status::NoGo,
            format!("{rel}: TeamIdentifier missing or `not set` (`{team_identifier}`)"),
        ),
        Signature::Unsigned => (
            Status::NoGo,
            format!(
                "{rel}: unsigned or invalid signature (codesign --verify --deep --strict failed); strict release-check requires a signed archive"
            ),
        ),
        Signature::Unavailable => (
            Status::NoGo,
            format!("{rel}: codesign result unavailable; failing closed"),
        ),
    }
}

fn check_build_info_plist(root: &Path) -> Outcome {
    let app = find_app_bundle(root)
        .ok_or_else(|| "no .xcarchive/.app release bundle found".to_owned())?;
    let rel = app_rel(root, &app);
    let plist_rel = format!("{rel}/Info.plist");
    let xml = read_text(root, &plist_rel)?;
    let version = plist_string(&xml, "CFBundleShortVersionString")
        .map_err(|error| format!("{plist_rel}: {error}"))?;
    if !is_version_0xy(&version) {
        return Err(format!(
            "{plist_rel}: CFBundleShortVersionString `{version}` must be 0.x.y (e.g. 0.5.0)"
        ));
    }
    let build =
        plist_string(&xml, "CFBundleVersion").map_err(|error| format!("{plist_rel}: {error}"))?;
    if build.is_empty() || !build.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "{plist_rel}: CFBundleVersion `{build}` must be numeric"
        ));
    }
    match plist_value(&xml, "ITSAppUsesNonExemptEncryption") {
        Some(PlistValue::Bool(_)) => {}
        Some(PlistValue::String(value)) => {
            if !matches!(value.as_str(), "false" | "true" | "NO" | "YES") {
                return Err(format!(
                    "{plist_rel}: ITSAppUsesNonExemptEncryption `{value}` is not a boolean"
                ));
            }
        }
        _ => {
            return Err(format!(
                "{plist_rel}: ITSAppUsesNonExemptEncryption is missing"
            ));
        }
    }
    Ok(format!(
        "{plist_rel}: CFBundleShortVersionString={version}; CFBundleVersion={build}; ITSAppUsesNonExemptEncryption set; sha256={}",
        file_sha256(root, &plist_rel)?
    ))
}

fn check_build_privacy(root: &Path) -> Outcome {
    let app = find_app_bundle(root)
        .ok_or_else(|| "no .xcarchive/.app release bundle found".to_owned())?;
    let rel = app_rel(root, &app);
    let privacy_rel = format!("{rel}/PrivacyInfo.xcprivacy");
    let xml = read_text(root, &privacy_rel)?;
    match plist_value(&xml, "NSPrivacyTracking") {
        Some(PlistValue::Bool(false)) => {}
        Some(PlistValue::Bool(true)) => {
            return Err(format!("{privacy_rel}: NSPrivacyTracking is true"));
        }
        Some(PlistValue::String(value)) if value == "false" => {}
        Some(_) => {
            return Err(format!(
                "{privacy_rel}: NSPrivacyTracking is not set to false"
            ));
        }
        None => {
            return Err(format!("{privacy_rel}: NSPrivacyTracking is missing"));
        }
    }
    Ok(format!(
        "{privacy_rel}: NSPrivacyTracking=false; sha256={}",
        file_sha256(root, &privacy_rel)?
    ))
}

fn check_build_changelog(root: &Path) -> Outcome {
    let app = find_app_bundle(root)
        .ok_or_else(|| "no .xcarchive/.app release bundle found".to_owned())?;
    let rel = app_rel(root, &app);
    let plist_rel = format!("{rel}/Info.plist");
    let xml = read_text(root, &plist_rel)?;
    let version = plist_string(&xml, "CFBundleShortVersionString")
        .map_err(|error| format!("{plist_rel}: {error}"))?;
    let build =
        plist_string(&xml, "CFBundleVersion").map_err(|error| format!("{plist_rel}: {error}"))?;
    let changelog = read_text(root, "CHANGELOG.md")?;
    let mut found = None;
    for line in changelog.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("## ") else {
            continue;
        };
        let Some(build_start) = rest.find("(build ") else {
            continue;
        };
        let tail = &rest[build_start + "(build ".len()..];
        let Some(build_end) = tail.find(')') else {
            continue;
        };
        let changelog_build = tail[..build_end].trim();
        let changelog_version = rest.split_whitespace().next().unwrap_or("");
        found = Some((changelog_version.to_owned(), changelog_build.to_owned()));
        break;
    }
    let Some((changelog_version, changelog_build)) = found else {
        return Err("CHANGELOG.md has no `## <version> ... (build <n>)` heading".to_owned());
    };
    if changelog_version != version || changelog_build != build {
        return Err(format!(
            "CHANGELOG.md heading `{changelog_version} (build {changelog_build})` does not match Info.plist `{version} (build {build})`"
        ));
    }
    Ok(format!(
        "CHANGELOG.md matches bundle version {version} (build {build}); sha256={}",
        file_sha256(root, "CHANGELOG.md")?
    ))
}

fn check_build(root: &Path, ci_unsigned: bool, external: &External, gates: &mut Vec<Gate>) {
    push_outcome(gates, "build.ffi_lib", check_build_ffi(root));
    push_outcome(gates, "build.archive", check_build_archive(root));
    let (status, detail) = check_build_signing(root, ci_unsigned, external);
    gates.push(Gate {
        id: "build.signing",
        status,
        detail,
    });
    push_outcome(gates, "build.info_plist", check_build_info_plist(root));
    push_outcome(gates, "build.privacy", check_build_privacy(root));
    push_outcome(gates, "build.changelog", check_build_changelog(root));
}

fn format_violations(violations: &[crate::checks::Violation]) -> String {
    violations
        .iter()
        .map(|violation| {
            format!(
                "{}:{}: {}",
                violation.path.display(),
                violation.line,
                violation.rule
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn check_mutants(root: &Path) -> Outcome {
    let report_path = root.join(crate::mutants::REPORT_PATH);
    let review_path = root.join(crate::mutants::REVIEW_PATH);
    let violations = crate::mutants::check(&report_path, &review_path);
    if !violations.is_empty() {
        return Err(format!(
            "mutants-gate failed: {}",
            format_violations(&violations)
        ));
    }

    let report_text = read_text(root, crate::mutants::REPORT_PATH)?;
    let report: Value = serde_json::from_str(&report_text)
        .map_err(|error| format!("{}: invalid JSON: {error}", crate::mutants::REPORT_PATH))?;
    let review_entries: Vec<Value> = if review_path.is_file() {
        let review_text = read_text(root, crate::mutants::REVIEW_PATH)?;
        serde_json::from_str::<Value>(&review_text)
            .map_err(|error| format!("{}: invalid JSON: {error}", crate::mutants::REVIEW_PATH))?
            .as_array()
            .cloned()
            .ok_or_else(|| format!("{}: expected a JSON array", crate::mutants::REVIEW_PATH))?
    } else {
        Vec::new()
    };
    let outcomes = report
        .get("outcomes")
        .and_then(Value::as_array)
        .ok_or_else(|| "mutants report has no `outcomes` array".to_owned())?;
    let mut processed = 0usize;
    let mut xtask_approved = 0usize;
    let mut findings = Vec::new();
    for outcome in outcomes {
        let Some(mutant) = outcome
            .get("scenario")
            .and_then(|scenario| scenario.get("Mutant"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        processed += 1;
        if mutant.get("package").and_then(Value::as_str) != Some("xtask") {
            continue;
        }
        let name = mutant
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("<unnamed>");
        let summary = outcome
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("<missing>");
        match summary {
            "MissedMutant" => {
                let approved = review_entries.iter().any(|entry| {
                    entry.get("mutant").and_then(Value::as_str) == Some(name)
                        && entry
                            .get("reason")
                            .and_then(Value::as_str)
                            .is_some_and(|reason| !reason.trim().is_empty())
                        && entry
                            .get("approved_by")
                            .and_then(Value::as_str)
                            .is_some_and(|approver| !approver.trim().is_empty())
                });
                if approved {
                    xtask_approved += 1;
                } else {
                    findings.push(format!(
                        "xtask missed mutant untriaged: {name} (requires mutants/review.json reason + approved_by)"
                    ));
                }
            }
            "Timeout" => {
                findings.push(format!("xtask mutant timed out: {name}"));
            }
            "Failure" => {
                findings.push(format!("xtask mutant failed to run: {name}"));
            }
            _ => {}
        }
    }
    if !findings.is_empty() {
        return Err(findings.join("; "));
    }
    Ok(format!(
        "mutants-gate ok: report {} ({processed} mutant outcome(s), xtask triaged approvals={xtask_approved}); review {}; sha256={}",
        crate::mutants::REPORT_PATH,
        crate::mutants::REVIEW_PATH,
        sha256_hex(report_text.as_bytes())
    ))
}

/// Pure artifact gate evaluation (fixture entry point).
///
/// Never signs, uploads, blesses, fills artifacts, runs W3 or lowers a pinned
/// limit: it only reads the tree under `root` and the externally observed
/// facts in `external`.
#[must_use]
pub fn check(root: &Path, ci_unsigned: bool, external: &External) -> Report {
    let mut gates = check_external(external);
    check_abi(root, &mut gates);
    check_milestone(root, &mut gates);
    push_outcome(&mut gates, "device.metrics", check_device_metrics(root));
    push_outcome(&mut gates, "device.push", check_device_push(root));
    push_outcome(&mut gates, "device.rc_size", check_device_rc_size(root));
    check_host(root, &mut gates);
    check_human(root, &mut gates);
    check_scope(root, &mut gates);
    check_build(root, ci_unsigned, external, &mut gates);
    push_outcome(&mut gates, "mutants.l3", check_mutants(root));

    if ci_unsigned && let Some(gate) = gates.iter_mut().find(|gate| gate.id == "scope.testflight") {
        gate.status = Status::Unsigned;
        gate.detail = format!(
            "UNSIGNED: TestFlight requires a signed archive; --ci-unsigned is a CODE_SIGNING_ALLOWED=NO compile-check only; {}",
            gate.detail
        );
    }

    Report {
        gates,
        unsigned: ci_unsigned,
        honesty: HONESTY.to_owned(),
    }
}

fn compact_tail(text: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars = compact.chars().collect::<Vec<_>>();
    if chars.len() <= 600 {
        compact
    } else {
        chars[chars.len() - 600..].iter().collect()
    }
}

fn run_external_command(
    root: &Path,
    id: &'static str,
    program: &str,
    args: &[&str],
) -> ExternalGate {
    match Command::new(program).args(args).current_dir(root).output() {
        Ok(output) => {
            if output.status.success() {
                ExternalGate {
                    id,
                    ok: true,
                    detail: format!("ok: {program} {}", args.join(" ")),
                }
            } else {
                let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
                combined.push('\n');
                combined.push_str(&String::from_utf8_lossy(&output.stderr));
                let code = output
                    .status
                    .code()
                    .map_or_else(|| "signal".to_owned(), |code| code.to_string());
                ExternalGate {
                    id,
                    ok: false,
                    detail: format!(
                        "failed (exit {code}): {program} {} — {}",
                        args.join(" "),
                        compact_tail(&combined)
                    ),
                }
            }
        }
        Err(error) => ExternalGate {
            id,
            ok: false,
            detail: format!("failed to run `{program}`: {error}"),
        },
    }
}

fn observe_external(root: &Path, ci_unsigned: bool) -> External {
    let gates = EXTERNAL_COMMANDS
        .iter()
        .map(|(id, program, args)| run_external_command(root, id, program, args))
        .collect();
    External {
        gates,
        signature: observe_signature(root, ci_unsigned),
    }
}

fn observe_signature(root: &Path, ci_unsigned: bool) -> Signature {
    if ci_unsigned {
        return Signature::Unsigned;
    }
    let Some(app) = find_app_bundle(root) else {
        return Signature::Unavailable;
    };
    let verify = Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&app)
        .output();
    match verify {
        Err(_) => return Signature::Unavailable,
        Ok(output) if !output.status.success() => return Signature::Unsigned,
        Ok(_) => {}
    }
    let info = Command::new("codesign")
        .args(["-dv", "--verbose=4"])
        .arg(&app)
        .output();
    let Ok(info) = info else {
        return Signature::Unavailable;
    };
    if !info.status.success() {
        return Signature::Unavailable;
    }
    let mut combined = String::from_utf8_lossy(&info.stdout).into_owned();
    combined.push('\n');
    combined.push_str(&String::from_utf8_lossy(&info.stderr));
    let mut team_identifier = String::new();
    for line in combined.lines() {
        if let Some(rest) = line.trim().strip_prefix("TeamIdentifier=") {
            let value = rest.trim();
            if value != "not set" {
                value.clone_into(&mut team_identifier);
            }
        }
    }
    let lower = combined.to_lowercase();
    let ad_hoc = lower.contains("signature=adhoc") || lower.contains("adhoc");
    Signature::Signed {
        team_identifier,
        ad_hoc,
    }
}

/// CLI entry point.
///
/// Observes the machine gates and `codesign`, evaluates [`check`], prints the
/// report, and fails (non-zero exit) on NO-GO or `--ci-unsigned`.
///
/// # Errors
///
/// Returns an error (non-zero exit) on NO-GO.
pub fn run(args: &Args) -> Result<()> {
    let root = &args.root;
    let external = observe_external(root, args.ci_unsigned);
    let report = check(root, args.ci_unsigned, &external);
    print!("{}", report.render());
    if report.is_go() {
        Ok(())
    } else {
        let failed = report
            .gates
            .iter()
            .filter(|gate| gate.status != Status::Ok)
            .count();
        bail!("release-check: NO-GO ({failed} gate(s) not ok)")
    }
}
