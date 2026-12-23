use std::fmt::Write as _;
use std::path::Path;

pub(super) fn read_bytes(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    std::fs::read(root.join(rel)).map_err(|error| format!("{rel}: {error}"))
}

pub(super) fn read_text(root: &Path, rel: &str) -> Result<String, String> {
    let bytes = read_bytes(root, rel)?;
    String::from_utf8(bytes).map_err(|error| format!("{rel}: not UTF-8: {error}"))
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub(super) fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

pub(super) fn file_sha256(root: &Path, rel: &str) -> Result<String, String> {
    Ok(sha256_hex(&read_bytes(root, rel)?))
}

pub(super) fn is_hex_digest(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn validate_relative_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return Err(format!(
            "path must be repository-relative without backslashes: `{path}`"
        ));
    }
    if path
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(format!(
            "path must not contain empty, `.` or `..` components: `{path}`"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(super) struct Csv {
    header: Vec<String>,
    pub(super) rows: Vec<Vec<String>>,
}

pub(super) fn parse_csv_text(rel: &str, text: &str) -> Result<Csv, String> {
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

pub(super) fn parse_csv(root: &Path, rel: &str, expected_header: &[&str]) -> Result<Csv, String> {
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
    pub(super) fn column(&self, name: &str) -> Option<usize> {
        self.header.iter().position(|cell| cell == name)
    }

    pub(super) fn cell<'a>(&self, row: &'a [String], name: &str) -> Result<&'a str, String> {
        let index = self
            .column(name)
            .ok_or_else(|| format!("missing column `{name}`"))?;
        row.get(index)
            .map(String::as_str)
            .ok_or_else(|| format!("missing cell for column `{name}`"))
    }
}

pub(super) fn parse_u64(value: &str, what: &str) -> Result<u64, String> {
    value
        .trim()
        .parse::<u64>()
        .map_err(|error| format!("{what}: not an unsigned integer `{value}` ({error})"))
}

pub(super) fn percentile(values: &[u64], p: usize) -> Option<u64> {
    if values.is_empty() || p == 0 || p > 100 {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let rank = (p * sorted.len()).div_ceil(100);
    sorted.get(rank.saturating_sub(1)).copied()
}

pub(super) fn section_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let start = text.find(marker)? + marker.len();
    let body = &text[start..];
    let end = body.find("\n## ").map_or(body.len(), |index| index + 1);
    Some(&body[..end])
}

pub(super) fn parse_table_row(line: &str) -> Option<Vec<String>> {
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

/// Parses markdown table rows (header and data) from a section body.
#[must_use]
pub fn table_rows(section: &str) -> Vec<Vec<String>> {
    section.lines().filter_map(parse_table_row).collect()
}

pub(super) fn first_backtick_path(cell: &str) -> Option<&str> {
    let start = cell.find('`')?;
    let rest = &cell[start + 1..];
    let end = rest.find('`')?;
    Some(rest[..end].trim())
}

pub(super) fn trim_backticks(cell: &str) -> &str {
    cell.trim().trim_matches('`').trim()
}

pub(super) fn is_iso_date(value: &str) -> bool {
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
    let Ok(year) = value[0..4].parse::<u32>() else {
        return false;
    };
    let Ok(month) = value[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = value[8..10].parse::<u32>() else {
        return false;
    };
    if year == 0 || !(1..=12).contains(&month) {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (1..=max_day).contains(&day)
}
