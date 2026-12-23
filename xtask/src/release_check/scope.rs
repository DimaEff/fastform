use std::collections::BTreeMap;
use std::path::Path;

use super::support::{is_iso_date, read_text, section_after, table_rows};
use super::{Gate, push_outcome};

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
    let mut lines = Vec::new();
    let mut indented = false;
    for line in text.lines() {
        if line.starts_with("M5-D15-CONFIRMED") {
            lines.push(line);
        } else if line.trim_start().starts_with("M5-D15-CONFIRMED") {
            indented = true;
        }
    }
    if indented {
        return Err("M5-D15-CONFIRMED must start at column 0 without indentation".to_owned());
    }
    if lines.is_empty() {
        return Ok(None);
    }
    if lines.len() > 1 {
        return Err("multiple M5-D15-CONFIRMED lines in tracked plan/milestones/M5.md".to_owned());
    }
    let rest = lines[0]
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
pub(super) fn check_scope(root: &Path, gates: &mut Vec<Gate>) {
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
            let expected = format!("confirmed {}", confirmation.date);
            if status != expected {
                return Err(format!(
                    "go/no-go Scope M5-D15 row must read exactly `{expected}`, got `{status}`"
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
            let work_packages = section_after(&text, "## Work packages").ok_or_else(|| {
                format!(
                    "`## Work packages` section is missing; cannot verify P7b/{queue} exclusion"
                )
            })?;
            if work_packages.contains("P7b") || work_packages.contains(&queue) {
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
            if status != "inherited" {
                return Err(format!(
                    "W1-AΔ row status must be exactly `inherited` (not closed by M5 proxy/device), got `{status}`"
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
            let accepted_date = status
                .strip_prefix("accepted (")
                .and_then(|rest| rest.strip_suffix(')'));
            match accepted_date {
                Some(date) if is_iso_date(date) => Ok(format!(
                    "TestFlight accepted build under confirmed D7=a ({}); row `{status}`",
                    confirmation.date
                )),
                Some(date) => Err(format!(
                    "D7=a TestFlight status `{status}` has invalid acceptance date `{date}`; expected `accepted (YYYY-MM-DD)`"
                )),
                None => Err(format!(
                    "D7=a requires an accepted TestFlight build with status exactly `accepted (YYYY-MM-DD)`; status `{status}` is not accepted"
                )),
            }
        })(),
    );
}
