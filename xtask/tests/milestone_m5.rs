//! M5 milestone package gates (`design/50 §12`, WP M5b-04).
//!
//! The package is the artifact a human signs, so review-phase claims are
//! checked like code: every link and cited number resolves to a committed
//! artifact, the agent does not claim M3/M4 signed, scope defaults stay
//! explicitly unconfirmed, P7b/`DocumentQueue` are excluded, and W3 stays open
//! for M6 separately from the T0 host benches.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;
use walkdir::WalkDir;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask is directly under the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|error| panic!("read {rel}: {error}"))
}

struct Milestone {
    text: String,
}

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
        Self { text: read(path) }
    }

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

    /// Go/no-go rows keyed by the first cell.
    fn go_no_go_rows(&self) -> Vec<Vec<String>> {
        table_rows(self.section("## Go/no-go"))
    }

    fn go_no_go_row(&self, gate: &str) -> Vec<String> {
        self.go_no_go_rows()
            .into_iter()
            .find(|cells| cells.first().is_some_and(|cell| cell == gate))
            .unwrap_or_else(|| panic!("go/no-go row `{gate}` is missing"))
    }
}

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
            !cells
                .iter()
                .all(|cell| cell.chars().all(|ch| ch == '-' || ch == ':' || ch == ' '))
        })
        .collect()
}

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
        return csv.column(name).into_iter().collect::<BTreeSet<_>>().len();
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

/// Markdown link targets in the document (not anchors or external URLs).
fn markdown_links(text: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut cursor = text;
    while let Some(start) = cursor.find("](") {
        let rest = &cursor[start + 2..];
        let Some(end) = rest.find(')') else {
            break;
        };
        let target = rest[..end].trim();
        if !target.is_empty()
            && !target.starts_with('#')
            && !target.starts_with("http://")
            && !target.starts_with("https://")
            && !target.starts_with("mailto:")
        {
            links.push(target.split('#').next().unwrap_or(target).to_owned());
        }
        cursor = &rest[end + 1..];
    }
    links
}

/// Backticked repository paths inside a table cell.
fn backtick_paths(cell: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut cursor = cell;
    while let Some(start) = cursor.find('`') {
        let rest = &cursor[start + 1..];
        let Some(end) = rest.find('`') else {
            break;
        };
        let value = &rest[..end];
        if !value.is_empty() && !value.contains(' ') && !value.contains('*') {
            paths.push(value.to_owned());
        }
        cursor = &rest[end + 1..];
    }
    paths
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "milestone package gate reads the work-package, task and link tables end to end"
)]
fn m5_milestone_lists_tasks_and_links() {
    let milestone = Milestone::read("plan/milestones/M5.md");

    // Work packages: M5a-01..M5a-09, M5b-01..M5b-04, M5b-H.
    let mut rows = table_rows(milestone.section("## Work packages")).into_iter();
    let header = rows.next().expect("work packages table has a header");
    assert_eq!(
        header,
        ["WP", "Объём", "Статус", "Ссылка/артефакт"],
        "work packages table header drifted"
    );
    let expected = [
        "M5a-01", "M5a-02", "M5a-03", "M5a-04", "M5a-05", "M5a-06", "M5a-07", "M5a-08", "M5a-09",
        "M5b-01", "M5b-02", "M5b-03", "M5b-04", "M5b-H",
    ];
    let mut seen = BTreeSet::new();
    for cells in rows {
        assert_eq!(cells.len(), 4, "malformed work package row: {cells:?}");
        assert!(
            seen.insert(cells[0].clone()),
            "duplicate work package {}",
            cells[0]
        );
        assert!(
            !cells[2].is_empty(),
            "work package {} has no status",
            cells[0]
        );
        for path in backtick_paths(&cells[3]) {
            assert!(
                root().join(&path).exists(),
                "{}: artifact path `{path}` does not exist",
                cells[0]
            );
        }
    }
    assert_eq!(
        seen,
        expected.iter().map(|wp| (*wp).to_owned()).collect(),
        "M5 work packages drifted"
    );
    for link in &seen {
        assert!(
            milestone.text.contains(link),
            "M5.md does not mention work package {link}"
        );
    }

    // Every relative markdown link resolves from plan/milestones/.
    let base = root().join("plan/milestones");
    let links = markdown_links(&milestone.text);
    assert!(
        links.len() >= 10,
        "M5.md must carry its specification links, found {}",
        links.len()
    );
    for link in links {
        assert!(
            base.join(&link).exists(),
            "M5.md link `{link}` does not resolve from plan/milestones/"
        );
    }

    // Any T-NNNN references that exist must resolve; the dedicated task table
    // is added by Task 14 and checked when present.
    let mut cursor = milestone.text.as_str();
    let mut task_refs = 0usize;
    while let Some(start) = cursor.find("tasks/T-") {
        let candidate = &cursor[start..];
        let Some(end) = candidate.find(".md") else {
            break;
        };
        let link = &candidate[..end + 3];
        if link.len() == "tasks/T-0000.md".len()
            && link["tasks/T-".len().."tasks/T-".len() + 4]
                .bytes()
                .all(|byte| byte.is_ascii_digit())
        {
            assert!(
                root().join(link).is_file(),
                "M5.md task link {link} does not resolve"
            );
            task_refs += 1;
        }
        cursor = &candidate[end + 3..];
    }
    if milestone.text.contains("## Задачи") {
        let mut task_rows = table_rows(milestone.section("## Задачи")).into_iter();
        let header = task_rows.next().expect("task table header");
        assert_eq!(header, ["#", "Задача", "ID", "Статус", "Коммиты"]);
        let mut tasks = 0usize;
        for cells in task_rows {
            assert_eq!(cells.len(), 5, "malformed task row: {cells:?}");
            let id = &cells[2];
            assert!(
                id.strip_prefix("T-").is_some_and(|digits| {
                    digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit())
                }),
                "task row has no T-NNNN id: {cells:?}"
            );
            assert!(
                matches!(cells[3].as_str(), "done" | "review"),
                "task row status is not done/review: {cells:?}"
            );
            assert!(
                root().join(format!("tasks/{id}.md")).is_file(),
                "task card tasks/{id}.md does not exist"
            );
            tasks += 1;
        }
        assert!(tasks > 0, "task table exists but has no rows");
        assert!(task_refs > 0, "task table exists but no task links found");
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "milestone package gate verifies every cited number and disabled scope row"
)]
fn plan_m5_numbers_cite_existing_artifacts() {
    let milestone = Milestone::read("plan/milestones/M5.md");
    let numbers = milestone.number_rows();
    assert!(
        numbers.len() >= 8,
        "the numbers table is suspiciously short: {} rows",
        numbers.len()
    );

    let mut cites_report = false;
    let mut cites_csv = false;
    let mut cites_candidates = false;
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
        if number.artifact.contains("golden-candidates") {
            cites_candidates = true;
        }
    }
    assert!(cites_report, "no number cites committed reports/ evidence");
    assert!(cites_csv, "no number cites a committed CSV artifact");
    assert!(
        cites_candidates,
        "the golden candidates outside golden/ must be cited"
    );

    // The UI gate name is M5-specific, not the M4 gate reused.
    assert!(
        milestone
            .text
            .contains("Гейт: plan_m5_numbers_cite_existing_artifacts"),
        "M5.md must record the M5 numbers gate name"
    );
    assert!(
        !milestone
            .text
            .contains("plan_m4_numbers_cite_existing_artifacts"),
        "M5.md must not reuse the M4 numbers gate name"
    );

    // Proxy numbers are labelled proxy, and device gates are pending.
    let text = milestone.text.to_lowercase();
    assert_ne!(text, "");
    assert!(
        text.contains("proxy"),
        "proxy measurements must be labelled"
    );
    assert!(
        text.contains("pending")
            || text.contains("ожидает человека")
            || text.contains("не подтверждено"),
        "human-pending gates must be stated explicitly"
    );
    assert!(
        text.contains("device") || text.contains("устройств"),
        "device acceptance must be stated explicitly"
    );
    assert!(
        !milestone.text.contains("status: signed"),
        "the review-phase package must not claim a signature"
    );
}

#[test]
fn m5_does_not_claim_m3_or_m4_signed() {
    let milestone = Milestone::read("plan/milestones/M5.md");
    assert_eq!(
        milestone.text.lines().next(),
        Some("status: review"),
        "the M5 package header must stay `status: review`"
    );
    assert!(
        !milestone.text.contains("status: signed"),
        "the M5 package must not claim a signature"
    );

    let lower = milestone.text.to_lowercase();
    for forbidden in [
        "m3 signed",
        "m3 is signed",
        "m4 signed",
        "m4 is signed",
        "m3 подписан",
        "m4 подписан",
        "m3 status: signed",
        "m4 status: signed",
    ] {
        assert!(
            !lower.contains(forbidden),
            "M5.md claims M3/M4 signed via `{forbidden}`"
        );
    }
    assert!(
        milestone.text.contains("M3") && milestone.text.contains("M4"),
        "M5.md must discuss the M3/M4 signatures"
    );
    assert!(
        milestone.text.contains("status: review"),
        "M5.md must state that M3/M4 stay in review"
    );

    // The start go-ahead is not a signature.
    assert!(
        milestone.text.contains("2026-12-20"),
        "M5.md must cite the tracked 2026-12-20 addendum"
    );
    assert!(
        lower.contains("не подпись") || lower.contains("not a signature"),
        "M5.md must state that the start go-ahead is not a signature"
    );

    // The M3/M4 packages themselves are still in review.
    let m3 = read("plan/milestones/M3.md");
    assert_eq!(
        m3.lines().next(),
        Some("status: review"),
        "plan/milestones/M3.md must remain `status: review`"
    );
    let m4 = read("plan/milestones/M4.md");
    assert_eq!(
        m4.lines().next(),
        Some("status: review"),
        "plan/milestones/M4.md must remain `status: review`"
    );

    // M5b-H `test-change` is the follow-up that updates expectations once a
    // human signs; the review phase records that obligation.
    assert!(
        milestone.text.contains("M5b-H"),
        "M5.md must name the M5b-H human-gate follow-up"
    );
    assert!(
        milestone.text.contains("test-change"),
        "M5.md must record the M5b-H test-change follow-up"
    );
    assert!(
        milestone.text.contains("signed"),
        "M5.md must describe the signature state it is waiting for"
    );
}

#[test]
fn m5_does_not_include_p7b_or_document_queue() {
    let milestone = Milestone::read("plan/milestones/M5.md");
    let work_packages = milestone.section("## Work packages");
    assert!(
        !work_packages.contains("P7b") && !work_packages.contains("DocumentQueue"),
        "P7b/DocumentQueue must not be a work package in M5"
    );
    assert!(
        milestone.text.contains("P7b") && milestone.text.contains("DocumentQueue"),
        "M5.md must explicitly record that P7b/DocumentQueue are excluded"
    );
    let lower = milestone.text.to_lowercase();
    assert!(
        lower.contains("excluded") || lower.contains("исключен"),
        "M5.md must state that P7b/DocumentQueue are excluded"
    );

    // No implementation or Swift test carries P7b/DocumentQueue in M5.
    let mut findings = Vec::new();
    for dir in [
        "crates",
        "plugins",
        "contracts",
        "apps/ios/Sources",
        "apps/ios/Tests",
        "xtask/src",
    ] {
        let base = root().join(dir);
        if !base.exists() {
            continue;
        }
        for entry in WalkDir::new(&base).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let ext = path.extension().and_then(|value| value.to_str());
            if !matches!(
                ext,
                Some("rs" | "swift" | "wit" | "h" | "c" | "toml" | "json")
            ) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            let scrubbed = text.replace("P7b_DocumentQueue", "P7b_excluded");
            for needle in ["DocumentQueue", "ff_store_action"] {
                if scrubbed.contains(needle) {
                    findings.push(format!("{}: {needle}", path.display()));
                }
            }
        }
    }
    assert!(
        findings.is_empty(),
        "P7b/DocumentQueue leaked into M5 code/tests: {findings:?}"
    );

    // The confirmed exclusion is explicitly recorded in the tracked package.
    assert!(
        milestone.text.contains("P7b/`DocumentQueue` excluded")
            || milestone.text.contains("P7b/`DocumentQueue` **исключены**"),
        "M5.md must record the P7b/DocumentQueue exclusion decision"
    );
}

#[test]
fn m5_w3_remains_open_and_separate() {
    let milestone = Milestone::read("plan/milestones/M5.md");
    assert!(
        milestone.text.contains("W3") && milestone.text.contains("M6"),
        "M5.md must state W3 is deferred to M6"
    );
    assert!(
        milestone.text.contains("W3→M6"),
        "M5.md must keep the W3→M6 decision explicit"
    );
    let lower = milestone.text.to_lowercase();
    assert!(
        lower.contains("не w3") || lower.contains("not w3"),
        "M5.md must state that T0 native benches are not W3"
    );
    assert!(
        lower.contains("t0 native batch"),
        "M5.md must label the T0 batch separately from W3"
    );

    // T0 rows in Числа are labelled `не W3`; W3 is not a measured row.
    let numbers = milestone.section("### Числа");
    let mut saw_t0 = false;
    for row in table_rows(numbers).into_iter().skip(1) {
        let line = row.join(" | ");
        if line.contains("t0_batch.csv") {
            saw_t0 = true;
            assert!(
                line.contains("не W3") || line.to_lowercase().contains("not w3"),
                "T0 numbers row must state it is not W3: {line}"
            );
        }
        let without_marker = line.replace("не W3", "").replace("not W3", "");
        assert!(
            !without_marker.contains("W3"),
            "W3 must not be closed as a measured numbers row: {line}"
        );
    }
    assert!(saw_t0, "Числа must cite the T0 batch proxy artifact");

    // The go/no-go W3 row stays open (M6)/NO-GO, never ok.
    let w3 = milestone.go_no_go_row("W3");
    assert!(w3.len() >= 6, "malformed W3 row: {w3:?}");
    assert!(
        w3.iter().any(|cell| cell.contains("open (M6)")),
        "W3 row must describe open (M6): {w3:?}"
    );
    let w3_status = &w3[w3.len() - 1];
    assert!(
        !matches!(w3_status.as_str(), "ok" | "proxy-ok" | "closed" | "done"),
        "W3 must not be closed by a host/proxy/device row: {w3:?}"
    );

    // W1-AΔ is inherited evidence, not a new closed gate.
    let w1ad = milestone.go_no_go_row("W1-AΔ");
    let w1ad_status = &w1ad[w1ad.len() - 1];
    assert_eq!(
        w1ad_status, "inherited",
        "W1-AΔ must remain inherited evidence"
    );
    assert!(
        milestone.text.contains("spike/reports/latency-r5m.csv"),
        "W1-AΔ must cite the inherited spike artifact"
    );
}

#[test]
fn m5_scope_override_recorded_without_claiming_signature() {
    let milestone = Milestone::read("plan/milestones/M5.md");
    assert!(
        milestone.text.contains("M4.md"),
        "M5.md must cite the tracked M4 addendum"
    );
    assert!(
        milestone.text.contains("2026-12-20"),
        "M5.md must cite the tracked addendum date 2026-12-20"
    );
    assert!(
        milestone.text.contains("addendum") || milestone.text.contains("Addendum"),
        "M5.md must name the M4 addendum"
    );
    assert!(
        milestone.text.contains("agent-proposed"),
        "scope defaults must be recorded as agent-proposed"
    );
    assert!(
        milestone.text.contains("НЕ ПОДТВЕРЖДЕНО"),
        "scope confirmation status must say it is not confirmed"
    );
    assert!(
        milestone.text.contains(".superpowers"),
        "M5.md must state that .superpowers is not tracked evidence"
    );
    assert!(
        milestone.text.to_lowercase().contains("не подписан")
            || milestone.text.to_lowercase().contains("not signed")
            || milestone.text.contains("не является подписанным"),
        "M5.md must not claim the package is signed"
    );
    assert_eq!(
        milestone.text.lines().next(),
        Some("status: review"),
        "the package stays in review until a human signs"
    );
    assert!(
        !milestone
            .text
            .lines()
            .any(|line| line.starts_with("M5-D15-CONFIRMED")),
        "the tracked scope confirmation must remain unconfirmed in the review phase"
    );
    assert!(
        milestone.text.contains("plan/milestones/M5.md") || milestone.text.contains("этом файле"),
        "the confirmation must be recorded in tracked M5.md, not .superpowers"
    );
}
