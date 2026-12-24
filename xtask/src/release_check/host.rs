use std::collections::BTreeSet;
use std::path::Path;

use super::support::{file_sha256, parse_csv, parse_u64, percentile};
use super::{Gate, MIB, Outcome, push_outcome};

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
        // `baseline` is the process baseline before the incremental phase;
        // it is required and parsed, but excluded from the incremental cap.
        if phase != "baseline" {
            max_peak = max_peak.max(peak);
        }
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
        "incremental peak<=96MiB (100663296 bytes; baseline excluded)",
        &format!("max={max_peak}bytes"),
        ok,
        n,
        artifact,
        &sha,
    );
    if ok { Ok(detail) } else { Err(detail) }
}

pub(super) fn check_host(root: &Path, gates: &mut Vec<Gate>) {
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
