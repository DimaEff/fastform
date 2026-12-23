use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;
use walkdir::WalkDir;

use super::support::{
    Csv, file_sha256, parse_csv_text, percentile, read_text, section_after, table_rows,
};
use super::{Gate, push_outcome};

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

/// Recomputes a milestone artifact measure for a repository-relative path.
///
/// Supports `rows`, `mismatches`, `distinct:<col>`, `column:<col>`,
/// `sum:<col>`, `percentile:<col>:<p>`, `files`, `json-len:<pointer>` and
/// `toml-array:<key>`.
///
/// # Errors
///
/// Returns an error when the artifact is missing, malformed, or the measure
/// cannot be evaluated.
pub fn measure_artifact(root: &Path, artifact: &str, spec: &str) -> Result<usize, String> {
    let path = root.join(artifact);
    if spec == "files" {
        if !path.is_dir() {
            return Err(format!(
                "measure `files` needs a directory: `{artifact}` is not a directory"
            ));
        }
        let mut count = 0usize;
        for entry in WalkDir::new(&path) {
            let entry = entry.map_err(|error| format!("{artifact}: {error}"))?;
            if entry.file_type().is_file() {
                count += 1;
            }
        }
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
pub(super) fn check_milestone(root: &Path, gates: &mut Vec<Gate>) {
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
            let mut has_documents = false;
            if doc_dir.is_dir() {
                for entry in WalkDir::new(&doc_dir).max_depth(1) {
                    let entry = entry.map_err(|error| format!("golden/documents: {error}"))?;
                    if entry.file_type().is_file()
                        && entry
                            .path()
                            .extension()
                            .is_some_and(|ext| ext == "fastform")
                    {
                        has_documents = true;
                    }
                }
            }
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
