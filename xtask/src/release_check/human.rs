use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use walkdir::WalkDir;

use super::support::{
    blake3_hex, file_sha256, first_backtick_path, is_hex_digest, is_iso_date, parse_table_row,
    read_bytes, read_text, sha256_hex, trim_backticks, validate_relative_path,
};
use super::{Gate, Outcome, push_outcome};

const CHECKLIST: &str = "reports/ios/device-checklist.md";
const CANVAS_GOLDEN: &str = "apps/ios/Tests/Conformance/canvas-golden-ios.json";
const GOLDEN_BLESS: &str = "reports/ios/golden-bless.json";

/// Only status/checkbox cells block GO: unchecked Markdown checkboxes and the
/// last (status) cell of a table row. Static prose may mention the word.
fn has_unchecked_item(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with("- [ ]") || trimmed.starts_with("* [ ]") || trimmed.starts_with("+ [ ]")
    {
        return true;
    }
    let Some(cells) = parse_table_row(line) else {
        return false;
    };
    cells.last().is_some_and(|status| {
        let status = status.trim();
        status.contains("[ ]") || status.to_lowercase().contains("pending")
    })
}

fn check_human_checklist(root: &Path) -> Outcome {
    let text = read_text(root, CHECKLIST)?;
    if let Some(line) = text.lines().find(|line| has_unchecked_item(line)) {
        return Err(format!(
            "{CHECKLIST}: checklist still contains an unchecked/pending item (`{}`); every item must be checked by a human",
            line.trim()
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

fn reports_ios_canonical(root: &Path) -> Result<PathBuf, String> {
    let root_canonical =
        std::fs::canonicalize(root).map_err(|error| format!("{}: {error}", root.display()))?;
    let reports = root.join("reports/ios");
    let metadata =
        std::fs::symlink_metadata(&reports).map_err(|error| format!("reports/ios: {error}"))?;
    if !metadata.file_type().is_dir() {
        return Err(
            "reports/ios must be a real directory; symlink or non-directory is rejected".to_owned(),
        );
    }
    let canonical =
        std::fs::canonicalize(&reports).map_err(|error| format!("reports/ios: {error}"))?;
    if canonical == root_canonical || !canonical.starts_with(&root_canonical) {
        return Err("reports/ios escapes the repository root".to_owned());
    }
    Ok(canonical)
}

fn ensure_under_reports_ios(
    reports_canonical: &Path,
    target: &Path,
    label: &str,
) -> Result<(), String> {
    let canonical = std::fs::canonicalize(target).map_err(|error| format!("{label}: {error}"))?;
    if !canonical.starts_with(reports_canonical) {
        return Err(format!(
            "{CHECKLIST}: `{label}` escapes reports/ios (symlink or path traversal rejected)"
        ));
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "checklist path, glob and symlink containment checks stay together for auditability"
)]
fn check_human_artifact_sha(root: &Path) -> Outcome {
    let text = read_text(root, CHECKLIST)?;
    let reports_canonical = reports_ios_canonical(root)?;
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
        validate_relative_path(path).map_err(|error| format!("{CHECKLIST}: {error}"))?;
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
            if suffix.contains('*') {
                return Err(format!(
                    "{CHECKLIST}: only leading `*` globs are supported (`{path}`)"
                ));
            }
            let dir = root.join(dir_name);
            let dir_metadata = std::fs::symlink_metadata(&dir)
                .map_err(|error| format!("{CHECKLIST}: directory `{dir_name}`: {error}"))?;
            if dir_metadata.file_type().is_symlink() || !dir_metadata.file_type().is_dir() {
                return Err(format!(
                    "{CHECKLIST}: directory `{dir_name}` must be a real directory (symlink rejected)"
                ));
            }
            ensure_under_reports_ios(&reports_canonical, &dir, dir_name)?;
            let mut matched = Vec::new();
            for entry in WalkDir::new(&dir).max_depth(1) {
                let entry = entry.map_err(|error| format!("{dir_name}: {error}"))?;
                let name = entry.file_name().to_string_lossy();
                if entry.file_type().is_symlink() && name.ends_with(suffix) {
                    return Err(format!(
                        "{CHECKLIST}: symlink `{dir_name}/{name}` matches `{path}`; symlinks are rejected"
                    ));
                }
                if !entry.file_type().is_file() {
                    continue;
                }
                if name.ends_with(suffix) {
                    let rel = format!("{dir_name}/{name}");
                    ensure_under_reports_ios(&reports_canonical, entry.path(), &rel)?;
                    matched.push(rel);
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
            let full = root.join(path);
            let metadata = std::fs::symlink_metadata(&full).map_err(|error| {
                format!("{CHECKLIST}: artifact `{path}` does not exist: {error}")
            })?;
            if metadata.file_type().is_symlink() {
                return Err(format!(
                    "{CHECKLIST}: artifact `{path}` is a symlink; symlinks are rejected"
                ));
            }
            if !metadata.file_type().is_file() {
                return Err(format!("{CHECKLIST}: artifact `{path}` does not exist"));
            }
            ensure_under_reports_ios(&reports_canonical, &full, path)?;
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
        if recorded_documents
            .insert(normalized.to_owned(), hash.to_owned())
            .is_some()
        {
            return Err(format!(
                "{GOLDEN_BLESS}: duplicate normalized documents key `{normalized}`"
            ));
        }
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

pub(super) fn check_human(root: &Path, gates: &mut Vec<Gate>) {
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
