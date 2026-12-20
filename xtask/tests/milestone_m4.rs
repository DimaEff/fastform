//! M4 milestone package gates (`plan/59-m4-ui.md` Task 23).
//!
//! The milestone document is the acceptance artifact a human signs, so it is
//! checked like code: every task row resolves to a real `tasks/T-*.md`, every
//! measured number resolves to a committed artifact with a recomputed count,
//! the package never claims M3 signed, and the P7a gate is recorded as either
//! an accepted M3 or a pinned `BootReport` ADR/fixture.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;
use walkdir::WalkDir;

/// Repository root: the parent of the `xtask` package this test belongs to.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask is directly under the repository root")
        .to_path_buf()
}

/// A milestone document parsed into its machine-readable tables.
#[derive(Debug)]
struct Milestone {
    text: String,
}

/// One row of the milestone task table.
#[derive(Debug)]
struct TaskRow {
    index: usize,
    id: String,
    status: String,
}

/// One row of the milestone numbers table.
#[derive(Debug)]
struct NumberRow {
    text: String,
    fact: String,
    verdict: String,
    artifact: String,
    n: usize,
    measure: String,
    human_approved_reason: Option<String>,
}

impl Milestone {
    fn read(path: &str) -> Self {
        let text = std::fs::read_to_string(root().join(path))
            .unwrap_or_else(|error| panic!("read {path}: {error}"));
        Self { text }
    }

    /// The body of `heading`, up to the next level-two heading.
    fn section(&self, heading: &str) -> &str {
        let start = self
            .text
            .find(heading)
            .unwrap_or_else(|| panic!("{heading} is missing"))
            + heading.len();
        let body = &self.text[start..];
        let end = body.find("\n## ").unwrap_or(body.len());
        &body[..end]
    }

    /// Every task row, after checking its exact header.
    fn task_rows(&self) -> Vec<TaskRow> {
        let mut rows = table_rows(self.section("## Задачи")).into_iter();
        let header = rows.next().expect("the task table has a header");
        assert_eq!(
            header,
            ["#", "Задача", "ID", "Статус", "Коммиты"],
            "the task table header drifted"
        );
        rows.map(|cells| {
            assert_eq!(cells.len(), 5, "malformed task row: {cells:?}");
            let index = cells[0]
                .parse::<usize>()
                .unwrap_or_else(|_| panic!("task index is not a number: {cells:?}"));
            assert!(
                is_task_id(&cells[2]),
                "task row has no T-NNNN id: {cells:?}"
            );
            assert!(
                matches!(cells[3].as_str(), "done" | "review"),
                "task row status is not done/review: {cells:?}"
            );
            assert!(!cells[4].is_empty(), "task row has no commits: {cells:?}");
            TaskRow {
                index,
                id: cells[2].clone(),
                status: cells[3].clone(),
            }
        })
        .collect()
    }

    /// Every row of the numbers table, after checking its exact header.
    fn number_rows(&self) -> Vec<NumberRow> {
        let mut rows = table_rows(self.section("### Числа")).into_iter();
        let header = rows.next().expect("the numbers table has a header");
        assert_eq!(
            header,
            [
                "Порог",
                "Факт",
                "Вердикт",
                "Артефакт",
                "N",
                "Мера",
                "Подтверждение человека",
            ],
            "the numbers table header drifted"
        );

        rows.map(|cells| {
            assert_eq!(cells.len(), 7, "malformed numbers row: {cells:?}");
            let n = cells[4]
                .parse::<usize>()
                .unwrap_or_else(|_| panic!("N is not a number: {cells:?}"));
            let approval = cells[6].clone();
            NumberRow {
                text: format!("{}: {}", cells[0], cells[1]),
                fact: cells[1].clone(),
                verdict: cells[2].clone(),
                artifact: cells[3].clone(),
                n,
                measure: cells[5].clone(),
                human_approved_reason: (!approval.is_empty()).then_some(approval),
            }
        })
        .collect()
    }
}

/// Splits a markdown table body into rows of trimmed cells.
fn table_rows(section: &str) -> Vec<Vec<String>> {
    section
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('|'))
        .map(|line| {
            line.trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().to_owned())
                .collect::<Vec<_>>()
        })
        .filter(|cells| {
            // The `|---|---|` separator row is not data.
            !cells
                .iter()
                .all(|cell| cell.chars().all(|ch| ch == '-' || ch == ':' || ch == ' '))
        })
        .collect()
}

/// `T-` and four digits, exactly.
fn is_task_id(cell: &str) -> bool {
    let Some(digits) = cell.strip_prefix("T-") else {
        return false;
    };
    digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// A parsed CSV table with a named-header lookup.
#[derive(Debug)]
struct Csv {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Csv {
    fn parse(path: &Path) -> Self {
        let text =
            std::fs::read_to_string(path).unwrap_or_else(|_| panic!("read {}", path.display()));
        let mut lines = text.lines().filter(|line| !line.is_empty());
        let header = lines.next().expect("a CSV has a header");
        let columns = header.split(',').map(str::to_owned).collect::<Vec<_>>();
        let mut rows = Vec::new();
        for line in lines {
            let cells = line.split(',').map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(
                cells.len(),
                columns.len(),
                "{}: malformed row {line}",
                path.display()
            );
            rows.push(cells);
        }
        Self { columns, rows }
    }

    fn index(&self, name: &str) -> usize {
        self.columns
            .iter()
            .position(|column| column == name)
            .unwrap_or_else(|| panic!("CSV has no column {name}: {:?}", self.columns))
    }

    fn cell(&self, row: usize, name: &str) -> &str {
        &self.rows[row][self.index(name)]
    }

    fn column(&self, name: &str) -> Vec<&str> {
        let index = self.index(name);
        self.rows.iter().map(|row| row[index].as_str()).collect()
    }
}

/// Recomputes a measure on a CSV artifact.
fn csv_measure(csv: &Csv, spec: &str) -> usize {
    if spec == "rows" {
        return csv.rows.len();
    }
    if spec == "mismatches" {
        return (0..csv.rows.len())
            .filter(|row| csv.cell(*row, "outcome") != csv.cell(*row, "expected"))
            .count();
    }
    if let Some(name) = spec.strip_prefix("distinct:") {
        let values = csv.column(name).into_iter().collect::<BTreeSet<_>>();
        return values.len();
    }
    if let Some(name) = spec.strip_prefix("column:") {
        assert_eq!(
            csv.rows.len(),
            1,
            "`{spec}` needs exactly one data row, got {}",
            csv.rows.len()
        );
        return csv
            .cell(0, name)
            .parse()
            .unwrap_or_else(|_| panic!("{name} is not a number"));
    }
    if let Some(name) = spec.strip_prefix("sum:") {
        return csv
            .column(name)
            .into_iter()
            .map(|value| {
                value
                    .parse::<usize>()
                    .unwrap_or_else(|_| panic!("{name} is not a number: {value}"))
            })
            .sum();
    }
    if let Some(rest) = spec.strip_prefix("percentile:") {
        let (name, percentile) = rest
            .rsplit_once(':')
            .unwrap_or_else(|| panic!("`{spec}` is not percentile:<column>:<p>"));
        let percentile = percentile
            .parse::<usize>()
            .unwrap_or_else(|_| panic!("`{percentile}` is not a percentile"));
        assert!(
            (1..=100).contains(&percentile),
            "percentile {percentile} is out of range"
        );
        let mut values = csv
            .column(name)
            .into_iter()
            .map(|value| {
                value
                    .parse::<usize>()
                    .unwrap_or_else(|_| panic!("{name} is not a number: {value}"))
            })
            .collect::<Vec<_>>();
        assert!(!values.is_empty(), "`{spec}` needs data rows");
        values.sort_unstable();
        let rank = (percentile * values.len()).div_ceil(100).max(1);
        return values[rank - 1];
    }
    panic!("unknown CSV measure `{spec}`");
}

/// Recomputes the number a table row claims from its artifact.
fn measure(artifact_path: &Path, measure: &str) -> usize {
    if measure == "files" {
        assert!(
            artifact_path.is_dir(),
            "`files` needs a directory: {}",
            artifact_path.display()
        );
        return WalkDir::new(artifact_path)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .count();
    }
    let text = std::fs::read_to_string(artifact_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", artifact_path.display()));

    if artifact_path.extension().is_some_and(|ext| ext == "csv") {
        return csv_measure(&Csv::parse(artifact_path), measure);
    }
    if artifact_path.extension().is_some_and(|ext| ext == "json") {
        let Some(pointer) = measure.strip_prefix("json-len:") else {
            panic!("unknown JSON measure `{measure}`");
        };
        let value: Value = serde_json::from_str(&text)
            .unwrap_or_else(|error| panic!("parse {}: {error}", artifact_path.display()));
        let target = value
            .pointer(pointer)
            .unwrap_or_else(|| panic!("{}: pointer {pointer} is missing", artifact_path.display()));
        return match target {
            Value::Array(items) => items.len(),
            Value::Object(map) => map.len(),
            other => panic!(
                "{}: pointer {pointer} is not an array/object: {other}",
                artifact_path.display()
            ),
        };
    }
    if artifact_path.extension().is_some_and(|ext| ext == "toml") {
        let Some(key) = measure.strip_prefix("toml-array:") else {
            panic!("unknown TOML measure `{measure}`");
        };
        let value: toml::Value = toml::from_str(&text)
            .unwrap_or_else(|error| panic!("parse {}: {error}", artifact_path.display()));
        return value
            .get(key)
            .and_then(toml::Value::as_array)
            .unwrap_or_else(|| panic!("{}: `{key}` is not an array", artifact_path.display()))
            .len();
    }
    panic!("unsupported artifact `{}`", artifact_path.display());
}

#[test]
fn m4_milestone_lists_every_task_and_every_link_resolves() {
    let milestone = Milestone::read("plan/milestones/M4.md");
    let rows = milestone.task_rows();

    assert_eq!(rows.len(), 24, "M4 must list all 24 tasks");
    let mut seen = BTreeSet::new();
    for (position, row) in rows.iter().enumerate() {
        assert!(seen.insert(row.id.clone()), "duplicate task {}", row.id);
        assert_eq!(row.index, position, "task indices must be 0..24 in order");
        let link = format!("tasks/{}.md", row.id);
        assert!(
            root().join(&link).is_file(),
            "{}: {link} does not exist",
            row.id
        );
        assert!(
            milestone.text.contains(&link),
            "M4.md does not link {link} for {}",
            row.id
        );
        let task = std::fs::read_to_string(root().join(&link))
            .unwrap_or_else(|error| panic!("read {link}: {error}"));
        assert!(
            task.contains(&format!("id: {}", row.id)),
            "{link}: wrong id"
        );
        assert!(task.contains("milestone: M4"), "{link}: wrong milestone");
        if row.id == "T-0061" {
            assert_eq!(row.status, "review", "the package task stays in review");
        } else {
            assert_eq!(row.status, "done", "{} must be done", row.id);
        }
    }
    assert_eq!(
        seen,
        (38..=61)
            .map(|number| format!("T-{number:04}"))
            .collect::<BTreeSet<_>>(),
        "M4 tasks are exactly T-0038..T-0061"
    );

    // Every `tasks/T-00xx.md` reference in the package resolves.
    let mut cursor = milestone.text.as_str();
    let mut links = 0usize;
    while let Some(start) = cursor.find("tasks/T-") {
        let candidate = &cursor[start..];
        if let Some(end) = candidate.find(".md") {
            let link = &candidate[..end + 3];
            if link.starts_with("tasks/T-")
                && link.len() == "tasks/T-0000.md".len()
                && link["tasks/T-".len().."tasks/T-".len() + 4]
                    .bytes()
                    .all(|byte| byte.is_ascii_digit())
            {
                assert!(
                    root().join(link).is_file(),
                    "package link {link} does not resolve"
                );
                links += 1;
            }
            cursor = &candidate[end + 3..];
        } else {
            break;
        }
    }
    assert!(
        links >= 24,
        "M4.md must link every task file, found {links}"
    );
}

#[test]
fn plan_m4_numbers_cite_existing_artifacts() {
    let milestone = Milestone::read("plan/milestones/M4.md");
    let numbers = milestone.number_rows();
    assert!(
        numbers.len() >= 8,
        "the numbers table is suspiciously short: {} rows",
        numbers.len()
    );

    let mut cites_report = false;
    let mut cites_csv = false;
    for number in &numbers {
        assert!(!number.verdict.is_empty(), "{}: empty verdict", number.text);
        assert!(
            !number.verdict.to_ascii_lowercase().contains("pending"),
            "{}: human-pending work does not belong in the measured numbers table",
            number.text
        );
        assert!(
            number.verdict != "not measured",
            "{}: every cited number must be measured",
            number.text
        );
        assert!(
            number.human_approved_reason.is_none(),
            "{}: a measured number must not carry an approval",
            number.text
        );
        assert!(
            number.n > 0,
            "{}: N must be positive to prove the artifact carries data",
            number.text
        );
        assert!(
            !number.artifact.starts_with('/') && !number.artifact.contains(".."),
            "{}: artifact must be repository-relative: {}",
            number.text,
            number.artifact
        );
        assert!(
            !number.artifact.starts_with("target/"),
            "{}: target/ is not committed evidence",
            number.text
        );
        assert!(
            number.fact.contains(&number.n.to_string()),
            "{}: fact `{}` does not state N={}",
            number.text,
            number.fact,
            number.n
        );

        let path = root().join(&number.artifact);
        assert!(
            path.exists(),
            "{}: {} is missing",
            number.text,
            number.artifact
        );
        let recomputed = measure(&path, &number.measure);
        assert_eq!(
            recomputed, number.n,
            "{}: {} disagrees with {}",
            number.text, number.n, number.artifact
        );
        if number.artifact.starts_with("reports/") {
            cites_report = true;
        }
        if Path::new(&number.artifact)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
        {
            cites_csv = true;
        }
    }
    assert!(cites_report, "no number cites committed reports/ evidence");
    assert!(cites_csv, "no number cites a committed CSV artifact");

    // Device-only acceptance is explicitly pending and proxy numbers are
    // labelled proxy, never device numbers.
    let text = milestone.text.to_lowercase();
    assert!(
        text.contains("proxy"),
        "proxy measurements must be labelled"
    );
    assert!(
        text.contains("pending") || text.contains("ожидает человека"),
        "human-pending gates must be stated explicitly"
    );
    assert!(
        text.contains("device") || text.contains("устройств"),
        "device acceptance must be stated explicitly"
    );
}

#[test]
fn m4_does_not_claim_m3_signed() {
    let milestone = Milestone::read("plan/milestones/M4.md");
    assert_eq!(
        milestone.text.lines().next(),
        Some("status: review"),
        "the M4 package header must stay `status: review`"
    );
    assert!(
        !milestone.text.contains("status: signed"),
        "the M4 package must not claim a signature"
    );

    let lower = milestone.text.to_lowercase();
    for forbidden in [
        "m3 signed",
        "m3 is signed",
        "m3 status: signed",
        "m3 подписан",
    ] {
        assert!(
            !lower.contains(forbidden),
            "M4.md claims M3 is signed via `{forbidden}`"
        );
    }
    assert!(
        milestone.text.contains("M3") && milestone.text.contains("status: review"),
        "M4.md must state M3 stays `status: review`"
    );
    assert!(
        milestone.text.contains("V2 ACCEPT"),
        "M4.md must state M3 V2 ACCEPT"
    );

    // The M3 package itself is still in review, not signed.
    let m3 = Milestone::read("plan/milestones/M3.md");
    assert_eq!(
        m3.text.lines().next(),
        Some("status: review"),
        "plan/milestones/M3.md must remain `status: review`"
    );
}

#[test]
fn p7a_gate_recorded_as_accepted_or_pinned() {
    let milestone = Milestone::read("plan/milestones/M4.md");
    let lower = milestone.text.to_lowercase();
    let pinned_recorded = milestone.text.contains("ADR-0003")
        && milestone
            .text
            .contains("contracts/fixtures/boot_report_v1.json")
        && lower.contains("pinned");
    let accepted_recorded =
        lower.contains("m3 `status: accepted`") || lower.contains("m3 status: accepted");
    assert!(
        pinned_recorded || accepted_recorded,
        "P7a gate must be recorded as M3 accepted or as ADR-0003 + pinned BootReport fixture"
    );

    if pinned_recorded {
        let adr = std::fs::read_to_string(root().join("design/adr/0003-boot-report-shape.md"))
            .expect("read design/adr/0003-boot-report-shape.md");
        assert!(
            adr.contains("boot_report_v1.json"),
            "ADR-0003 must name the pinned fixture"
        );
        assert!(
            adr.to_lowercase().contains("pinned"),
            "ADR-0003 must record the pinned fixture"
        );
        assert!(
            adr.contains("fastform.boot-report/1"),
            "ADR-0003 must pin the BootReport schema"
        );

        let fixture =
            std::fs::read_to_string(root().join("contracts/fixtures/boot_report_v1.json"))
                .expect("read contracts/fixtures/boot_report_v1.json");
        let value: Value = serde_json::from_str(&fixture).expect("pinned fixture is JSON");
        assert_eq!(
            value["schema"], "fastform.boot-report/1",
            "pinned fixture schema drifted"
        );
        assert_eq!(
            value["outcome"], "safe_mode",
            "pinned fixture outcome drifted"
        );
    }
}
