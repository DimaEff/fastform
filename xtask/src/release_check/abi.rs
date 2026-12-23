use std::path::Path;

use walkdir::WalkDir;

use super::support::{file_sha256, read_text};
use super::{Gate, push_outcome};

#[expect(
    clippy::too_many_lines,
    reason = "ABI/version gate checks six contract assertions in order"
)]
pub(super) fn check_abi(root: &Path, gates: &mut Vec<Gate>) {
    // Assert 2: FF_API_VERSION == 3 and the C header matches.
    push_outcome(
        gates,
        "abi.ff_api_version",
        (|| {
            let source = read_text(root, "crates/fastform-ffi/src/lib.rs")?;
            let version = source
                .lines()
                .find_map(|line| {
                    let trimmed = line.trim();
                    let rest = trimmed.strip_prefix("pub const FF_API_VERSION: u32 = ")?;
                    rest.strip_suffix(';')
                })
                .ok_or_else(|| {
                    "crates/fastform-ffi/src/lib.rs: `pub const FF_API_VERSION: u32 = ...;` not found"
                        .to_owned()
                })?;
            if version.trim() != "3" {
                return Err(format!("FF_API_VERSION is `{version}`, expected `3`"));
            }
            let header = read_text(root, "contracts/ffi/fastform.h")?;
            if !header.contains("ff_api_version") {
                return Err("contracts/ffi/fastform.h does not declare ff_api_version".to_owned());
            }
            Ok(
                "FF_API_VERSION=3; header declares ff_api_version; artifact crates/fastform-ffi/src/lib.rs"
                    .to_owned(),
            )
        })(),
    );

    // Assert 2: the five design/49 ABI static_asserts are present.
    push_outcome(
        gates,
        "abi.static_asserts",
        (|| {
            let header = read_text(root, "contracts/ffi/fastform.h")?;
            let expected = [
                ("FfSample", 32),
                ("FfVertex", 24),
                ("FfObjId", 16),
                ("FfBrushParams", 16),
                ("FfDrawBatch", 16),
            ];
            let mut missing = Vec::new();
            for (name, size) in expected {
                let needle = format!("_Static_assert(sizeof({name}) == {size},");
                if !header.contains(&needle) {
                    missing.push(format!("{name} == {size}"));
                }
            }
            if !missing.is_empty() {
                return Err(format!(
                    "contracts/ffi/fastform.h missing design/49 static asserts: {}",
                    missing.join(", ")
                ));
            }
            Ok(format!(
                "5 design/49 static asserts present; artifact contracts/ffi/fastform.h sha256={}",
                file_sha256(root, "contracts/ffi/fastform.h")?
            ))
        })(),
    );

    // Assert 2: WIT parses and the package version is 1.1.0.
    push_outcome(
        gates,
        "abi.wit_package",
        (|| {
            let violations = crate::checks::wit::check(root);
            if !violations.is_empty() {
                let rendered = violations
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
                    .join("; ");
                return Err(format!("WIT package validation failed: {rendered}"));
            }
            let dir = root.join(crate::checks::wit::CONTRACTS_DIR);
            let mut files = Vec::new();
            if dir.is_dir() {
                for entry in WalkDir::new(&dir).max_depth(1) {
                    let entry = entry.map_err(|error| format!("contracts/wit: {error}"))?;
                    if entry.file_type().is_file()
                        && entry.path().extension().is_some_and(|ext| ext == "wit")
                    {
                        files.push(entry.path().to_path_buf());
                    }
                }
            }
            if files.is_empty() {
                return Err("contracts/wit contains no .wit package".to_owned());
            }
            files.sort();
            for file in &files {
                let text = std::fs::read_to_string(file)
                    .map_err(|error| format!("{}: {error}", file.display()))?;
                if !text.contains("package fastform:api@1.1.0;") {
                    return Err(format!(
                        "{}: expected `package fastform:api@1.1.0;`",
                        file.display()
                    ));
                }
            }
            Ok(format!(
                "WIT validates; package fastform:api@1.1.0; files={}",
                files.len()
            ))
        })(),
    );

    // Assert 2: selection contract exists and uses the shared tool-error type.
    push_outcome(
        gates,
        "abi.wit_selection",
        (|| {
            let path = "contracts/wit/selection.wit";
            let text = read_text(root, path)?;
            if !text.contains("interface selection") {
                return Err(format!("{path}: selection interface missing"));
            }
            if !text.contains("tool-error") || text.contains("variant tool-error") {
                return Err(format!(
                    "{path}: must use the shared types tool-error, not redeclare it"
                ));
            }
            Ok(format!(
                "{path}: selection interface uses shared tool-error; sha256={}",
                file_sha256(root, path)?
            ))
        })(),
    );

    // Assert 2: crash.json matches the generated Rust schema.
    push_outcome(
        gates,
        "abi.crash_schema",
        (|| {
            let committed = read_text(root, "contracts/schema/crash.json")?;
            let generated = fastform_diagnostics::crash_schema();
            if committed.trim() != generated.trim() {
                return Err("contracts/schema/crash.json drifted from codegen".to_owned());
            }
            Ok(format!(
                "contracts/schema/crash.json matches codegen; sha256={}",
                file_sha256(root, "contracts/schema/crash.json")?
            ))
        })(),
    );

    // Assert 2: format_version and container_version unchanged (v1).
    push_outcome(
        gates,
        "abi.format_version",
        (|| {
            let decode = read_text(root, "crates/fastform-api/src/cbor/decode.rs")?;
            if !decode.contains("format_version > 1") || !decode.contains("format_version != 1") {
                return Err(
                    "crates/fastform-api/src/cbor/decode.rs: format_version v1 pins not found"
                        .to_owned(),
                );
            }
            Ok(format!(
                "format_version remains v1; artifact crates/fastform-api/src/cbor/decode.rs sha256={}",
                file_sha256(root, "crates/fastform-api/src/cbor/decode.rs")?
            ))
        })(),
    );
    push_outcome(
        gates,
        "abi.container_version",
        (|| {
            let container = read_text(root, "crates/fastform-api/src/cbor/container.rs")?;
            if !container.contains("const CONTAINER_VERSION: u16 = 1;") {
                return Err(
                    "crates/fastform-api/src/cbor/container.rs: CONTAINER_VERSION must remain 1"
                        .to_owned(),
                );
            }
            Ok(format!(
                "CONTAINER_VERSION=1; artifact crates/fastform-api/src/cbor/container.rs sha256={}",
                file_sha256(root, "crates/fastform-api/src/cbor/container.rs")?
            ))
        })(),
    );
}
