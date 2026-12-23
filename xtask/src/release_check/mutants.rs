use std::path::Path;

use serde_json::Value;

use super::Outcome;
use super::support::{read_text, sha256_hex};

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

pub(super) fn check_mutants(root: &Path) -> Outcome {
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
