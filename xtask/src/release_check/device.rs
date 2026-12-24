use std::collections::BTreeMap;
use std::path::Path;

use walkdir::WalkDir;

use super::support::{
    file_sha256, is_hex_digest, parse_csv, parse_u64, percentile, sha256_hex,
    validate_relative_path,
};
use super::{METRICS_ARTIFACT, MIB, Outcome, PUSH_ARTIFACT, RC_SIZE_ARTIFACT};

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
        | "doc.open" | "canvas.frame" | "scene.build" | "export" => scope == "strokes=10000",
        "doc.save" => matches!(scope, "strokes=1000" | "strokes=10000"),
        "edit.restyle" => scope == "samples=5000",
        "stroke.preview_replay" => scope == "samples=2000",
        "import.resource.finish" => scope == "import",
        _ => false,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "device metrics gate validates schema, scope, thresholds and details in one pass"
)]
pub(super) fn check_device_metrics(root: &Path) -> Outcome {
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

pub(super) fn check_device_push(root: &Path) -> Outcome {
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

fn tree_digest_and_size(path: &Path) -> Result<(String, u64), String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(path) {
        let entry = entry.map_err(|error| format!("{}: {error}", path.display()))?;
        if entry.file_type().is_symlink() {
            return Err(format!(
                "{}: archive tree contains symlink `{}`; symlinks are rejected",
                path.display(),
                entry.path().display()
            ));
        }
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
    let mut size = 0u64;
    for (relative, file) in files {
        bytes.extend_from_slice(relative.as_bytes());
        bytes.push(0);
        let content =
            std::fs::read(&file).map_err(|error| format!("{}: {error}", file.display()))?;
        size = size
            .checked_add(content.len() as u64)
            .ok_or_else(|| format!("{}: tree size overflow", path.display()))?;
        bytes.extend_from_slice(&content);
        bytes.push(0);
    }
    Ok((sha256_hex(&bytes), size))
}

#[expect(
    clippy::too_many_lines,
    reason = "RC size gate validates footprint rows, archive sha256 and provenance in one pass"
)]
pub(super) fn check_device_rc_size(root: &Path) -> Outcome {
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
                            "{RC_SIZE_ARTIFACT}:{line}: footprint provenance must be `instruments:import:<trace/name>` for import or `instruments:<trace/name>` for general footprint, got `{provenance}`"
                        )
                    })?;
                if trace.trim().is_empty() {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: footprint provenance is missing the trace name"
                    ));
                }
                let is_import = if let Some(import_trace) = trace.strip_prefix("import:") {
                    if import_trace.trim().is_empty() {
                        return Err(format!(
                            "{RC_SIZE_ARTIFACT}:{line}: import footprint provenance must be `instruments:import:<trace/name>` with a non-empty name, got `{provenance}`"
                        ));
                    }
                    import_rows += 1;
                    true
                } else {
                    if trace.to_ascii_lowercase().contains("import") {
                        return Err(format!(
                            "{RC_SIZE_ARTIFACT}:{line}: ambiguous footprint provenance `{provenance}`; import footprint must use `instruments:import:<trace/name>`, general footprint must not contain `import`"
                        ));
                    }
                    false
                };
                let general_limit = 250 * MIB;
                if value > general_limit {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: physical footprint {value} bytes exceeds 250 MiB ({general_limit})"
                    ));
                }
                if is_import {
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
                if let Err(error) = validate_relative_path(path) {
                    return Err(format!("{RC_SIZE_ARTIFACT}:{line}: archive {error}"));
                }
                if !(path.starts_with("target/") || path.starts_with("reports/ios/archive/")) {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive provenance path `{path}` must live under `target/` or `reports/ios/archive/`"
                    ));
                }
                let archive_extension = Path::new(path)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        extension.eq_ignore_ascii_case("app")
                            || extension.eq_ignore_ascii_case("ipa")
                            || extension.eq_ignore_ascii_case("xcarchive")
                    });
                if !archive_extension {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive provenance path `{path}` must end with `.app`, `.ipa` or `.xcarchive`"
                    ));
                }
                // Reject symlinks before any metadata/hashing call follows them.
                let mut current = root.to_path_buf();
                for component in path.split('/') {
                    current.push(component);
                    let metadata = std::fs::symlink_metadata(&current).map_err(|error| {
                        format!(
                            "{RC_SIZE_ARTIFACT}:{line}: archive provenance path `{path}` does not exist: {error}"
                        )
                    })?;
                    if metadata.file_type().is_symlink() {
                        return Err(format!(
                            "{RC_SIZE_ARTIFACT}:{line}: archive provenance path `{path}` contains symlink component `{component}`; symlinks are rejected"
                        ));
                    }
                }
                let full = root.join(path);
                let metadata = std::fs::symlink_metadata(&full).map_err(|error| {
                    format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive provenance path `{path}` does not exist: {error}"
                    )
                })?;
                let (actual, actual_size) = if metadata.file_type().is_file() {
                    (file_sha256(root, path)?, metadata.len())
                } else if metadata.file_type().is_dir() {
                    tree_digest_and_size(&full)?
                } else {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive provenance path `{path}` is neither a regular file nor a directory"
                    ));
                };
                if actual != digest {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive sha256 mismatch for `{path}`: recorded {digest}, actual {actual}"
                    ));
                }
                if value != actual_size {
                    return Err(format!(
                        "{RC_SIZE_ARTIFACT}:{line}: archive size mismatch for `{path}`: recorded {value}, actual {actual_size}"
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
            "{RC_SIZE_ARTIFACT}: no incremental import footprint row (kind=footprint with provenance `instruments:import:<trace/name>`)"
        ));
    }
    if archive_count == 0 {
        return Err(format!("{RC_SIZE_ARTIFACT}: no kind=archive rows"));
    }
    Ok(format!(
        "footprint[target=device]: threshold <=250MiB, import<=96MiB; fact max={footprint_max}bytes; verdict ok; N={footprint_count}; artifact {RC_SIZE_ARTIFACT}; sha256={sha} | archive[target=archive|ios]: threshold <=50MB; fact max={archive_max}bytes; verdict ok; N={archive_count}; artifact {RC_SIZE_ARTIFACT}; sha256={sha}"
    ))
}
