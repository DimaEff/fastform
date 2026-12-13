//! M3 milestone package gates (`design/47-store-generations.md` §13).
//!
//! The milestone document is the acceptance artifact a human signs, so it is
//! checked like code: every task row must resolve to a real `tasks/T-*.md`,
//! and every number in the "Числа" table must be recomputed from the CSV it
//! cites. A number that drifts from its evidence fails the gate instead of
//! being copied into prose twice.

use std::path::{Path, PathBuf};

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
    id: String,
}

/// One row of the milestone numbers table.
#[derive(Debug)]
struct NumberRow {
    text: String,
    verdict: String,
    csv_path: String,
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

    /// Every task row: a table row carrying exactly one `T-NNNN` id.
    fn task_rows(&self) -> Vec<TaskRow> {
        table_rows(self.section("## Задачи"))
            .into_iter()
            .filter_map(|cells| {
                let ids = cells
                    .iter()
                    .filter(|cell| is_task_id(cell))
                    .collect::<Vec<_>>();
                match ids.as_slice() {
                    [id] => Some(TaskRow { id: (*id).clone() }),
                    [] => None,
                    _ => panic!("row names more than one task: {cells:?}"),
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
                "CSV",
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
                verdict: cells[2].clone(),
                csv_path: cells[3].clone(),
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

/// Recomputes the number a table row claims from its CSV.
fn measure(csv: &Csv, spec: &str) -> usize {
    if spec == "rows" {
        return csv.rows.len();
    }
    if spec == "mismatches" {
        return (0..csv.rows.len())
            .filter(|row| csv.cell(*row, "outcome") != csv.cell(*row, "expected"))
            .count();
    }
    if let Some(name) = spec.strip_prefix("distinct:") {
        let values = csv
            .column(name)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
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
    panic!("unknown measure `{spec}`");
}

#[test]
fn m3_milestone_lists_every_task_and_every_link_resolves() {
    let milestone = Milestone::read("plan/milestones/M3.md");
    let rows = milestone.task_rows();

    assert_eq!(rows.len(), 18, "M3 must list 18 tasks");
    let mut seen = std::collections::BTreeSet::new();
    for row in &rows {
        assert!(seen.insert(row.id.clone()), "duplicate task {}", row.id);
        assert!(
            root().join(format!("tasks/{}.md", row.id)).is_file(),
            "{}: tasks/{}.md does not exist",
            row.id,
            row.id
        );
    }
    assert_eq!(
        seen,
        (20..=37)
            .map(|number| format!("T-{number:04}"))
            .collect::<std::collections::BTreeSet<_>>(),
        "M3 tasks are exactly T-0020..T-0037"
    );
}

#[test]
fn plan_m3_numbers_cite_existing_csv() {
    let milestone = Milestone::read("plan/milestones/M3.md");
    let numbers = milestone.number_rows();
    assert!(
        numbers.len() >= 10,
        "the numbers table is suspiciously short"
    );

    let mut cited = std::collections::BTreeSet::new();
    for number in &numbers {
        if number.verdict == "not measured" {
            assert!(
                number.human_approved_reason.is_some(),
                "{}: `not measured` needs a human approval",
                number.text
            );
            continue;
        }
        assert!(
            number.human_approved_reason.is_none(),
            "{}: a measured number must not carry an approval",
            number.text
        );
        assert!(!number.verdict.is_empty(), "{}: empty verdict", number.text);
        assert!(
            number.csv_path.starts_with("reports/store/"),
            "{}: {} is not a store CSV",
            number.text,
            number.csv_path
        );

        let path = root().join(&number.csv_path);
        assert!(
            path.is_file(),
            "{}: {} is missing",
            number.text,
            number.csv_path
        );
        let csv = Csv::parse(&path);
        assert_eq!(
            measure(&csv, &number.measure),
            number.n,
            "{}: {} disagrees with {}",
            number.text,
            number.n,
            number.csv_path
        );
        cited.insert(number.csv_path.clone());
    }

    for producer in ["kill9", "boot_verify", "tests"] {
        assert!(
            cited
                .iter()
                .any(|path| path.contains(&format!("/{producer}_"))),
            "no number cites the {producer} CSV: {cited:?}"
        );
    }
}
