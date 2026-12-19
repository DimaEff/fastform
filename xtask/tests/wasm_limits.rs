//! Task 12 P11 WASM contract gates: the narrow typed host WIT world, pinned
//! Wasmtime limits/deadlines, output cap and the host-assigned proposal
//! fields. Runtime enforcement is M6; these tests only validate the M4
//! contract and fixtures.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("repository root resolves")
}

fn read_text(root: &Path, relative: &str) -> String {
    fs::read_to_string(root.join(relative))
        .unwrap_or_else(|error| panic!("read {relative}: {error}"))
}

/// WIT without `//` comments, keeping structure.
fn wit_code(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Body of a WIT record by its name, up to the matching closing brace.
fn record_body<'a>(code: &'a str, name: &str) -> &'a str {
    let marker = format!("record {name} {{");
    let start = code
        .find(&marker)
        .unwrap_or_else(|| panic!("missing record {name}"))
        + marker.len();
    let rest = &code[start..];
    let end = rest.find('}').expect("record closes");
    &rest[..end]
}

#[test]
fn wasm_host_world_is_narrow_and_typed() {
    let root = repository_root();
    let violations = xtask::checks::wit::run(&root).expect("wit check runs");
    assert!(
        violations.is_empty(),
        "WIT package must parse: {violations:?}"
    );

    let raw = read_text(&root, "contracts/wit/host.wit");
    let code = wit_code(&raw);
    assert!(code.contains("interface host-api"), "host interface exists");
    assert!(code.contains("world plugin-host"), "narrow world exists");
    assert!(
        code.contains("import host-api;"),
        "world imports only the host interface"
    );
    assert!(!code.contains("export "), "the host world exports nothing");
    assert!(!code.contains("include "), "no included worlds");

    let functions: Vec<&str> = code
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (name, _) = line.split_once(": func(")?;
            Some(name.trim())
        })
        .collect();
    assert_eq!(
        functions,
        ["scene-read", "settings", "emit-change-set", "diagnostics"],
        "only the four narrow host functions are exposed"
    );

    for forbidden in [
        "wasi:",
        "filesystem",
        "sockets",
        "network",
        "cli",
        "environment",
        "arguments",
        "pointer",
        "ffi",
        "telemetry",
        "logger",
        "log:",
        "document",
        "ui",
    ] {
        assert!(
            !code.to_lowercase().contains(forbidden),
            "host world must not expose `{forbidden}`:\n{code}"
        );
    }

    let proposal = record_body(&code, "change-set-proposal");
    assert!(proposal.contains("operations:"));
    for forbidden in ["id:", "tx:", "lamport", "transaction", "seq"] {
        assert!(
            !proposal.contains(forbidden),
            "ChangeSetProposal must not contain `{forbidden}`"
        );
    }
    let receipt = record_body(&code, "proposal-receipt");
    assert!(receipt.contains("transaction:") || receipt.contains("tx:"));
    assert!(receipt.contains("lamport:"));

    assert!(
        code.contains("variant effect {"),
        "effects are a closed variant"
    );
    for forbidden in ["undo", "save", "export", "command"] {
        let effect = code
            .split("variant effect {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("effect variant closes");
        assert!(
            !effect.contains(forbidden),
            "host commands are not effects (`{forbidden}`)"
        );
    }
}

#[test]
fn wasm_limits_pin_memory_fuel_epoch_deadlines() {
    let root = repository_root();
    let text = read_text(&root, "contracts/wasm/limits.toml");
    let value: toml::Value = toml::from_str(&text).expect("limits.toml parses");
    let table = value.as_table().expect("limits table");
    let wasm = table["wasm"].as_table().expect("[wasm] table");
    assert_eq!(wasm["memory_limit_mib"].as_integer(), Some(64));
    assert_eq!(wasm["max_instances"].as_integer(), Some(1));
    assert_eq!(wasm["max_memories"].as_integer(), Some(1));
    assert_eq!(wasm["max_tables"].as_integer(), Some(4));
    assert_eq!(wasm["max_stack_kib"].as_integer(), Some(1024));
    assert_eq!(wasm["fuel_cpu_ms"].as_integer(), Some(10));
    assert_eq!(wasm["epoch_interruption"].as_bool(), Some(true));
    assert!(wasm["epoch_tick_ms"].as_integer().is_some_and(|ms| ms > 0));
    assert_eq!(wasm["threads"].as_bool(), Some(false));
    assert_eq!(wasm["shared_memory"].as_bool(), Some(false));
    assert_eq!(wasm["capability_token_per_host_call"].as_bool(), Some(true));

    let deadlines = table["deadlines"].as_table().expect("[deadlines] table");
    assert_eq!(deadlines["render_ms"].as_integer(), Some(16));
    assert_eq!(deadlines["panel_query_ms"].as_integer(), Some(50));
    assert_eq!(deadlines["tool_ms"].as_integer(), Some(2));

    let io = table["io"].as_table().expect("[io] table");
    assert_eq!(io["diagnostics_max_bytes"].as_integer(), Some(65_536));
    assert_eq!(io["output_max_bytes"].as_integer(), Some(1_048_576));

    let imports = table["imports"].as_table().expect("[imports] table");
    for key in [
        "wasi_filesystem",
        "wasi_sockets",
        "wasi_cli_env",
        "wasi_cli_args",
    ] {
        assert_eq!(imports[key].as_bool(), Some(false), "{key} must be false");
    }
}

#[test]
fn output_cap_is_one_mib() {
    let root = repository_root();
    let text = read_text(&root, "contracts/wasm/limits.toml");
    let value: toml::Value = toml::from_str(&text).expect("limits.toml parses");
    assert_eq!(
        value["io"]["output_max_bytes"].as_integer(),
        Some(1_048_576),
        "output cap is exactly 1 MiB"
    );
    let expectations: serde_json::Value = serde_json::from_str(&read_text(
        &root,
        "contracts/wasm/fixtures/expectations.json",
    ))
    .expect("expectations.json parses");
    let fixture = expectations["fixtures"]
        .as_array()
        .expect("fixtures array")
        .iter()
        .find(|fixture| fixture["file"] == "huge-output.wasm")
        .expect("huge output fixture");
    assert_eq!(fixture["expected_outcome"], "reject");
    assert_eq!(fixture["output_cap_bytes"], 1_048_576);
    let bytes = fs::read(root.join("contracts/wasm/fixtures/huge-output.wasm"))
        .expect("huge-output fixture reads");
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    let status = Command::new("wasm-tools")
        .args(["validate"])
        .arg(root.join("contracts/wasm/fixtures/huge-output.wasm"))
        .status()
        .expect("wasm-tools runs");
    assert!(
        status.success(),
        "huge-output.wasm must be a valid wasm module"
    );
}

#[test]
fn change_set_proposal_has_no_id_tx_lamport() {
    let root = repository_root();
    let raw = read_text(&root, "contracts/wit/host.wit");
    let code = wit_code(&raw);
    let proposal = record_body(&code, "change-set-proposal");
    let fields: Vec<&str> = proposal
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim().trim_end_matches(',');
            let (name, _) = trimmed.split_once(':')?;
            Some(name.trim())
        })
        .filter(|name| !name.is_empty())
        .collect();
    assert_eq!(fields, ["operations"], "proposal carries only operations");
    for forbidden in [
        "id",
        "tx",
        "lamport",
        "transaction",
        "seq",
        "actor",
        "counter",
    ] {
        assert!(
            !fields.contains(&forbidden),
            "proposal must not carry host field {forbidden}"
        );
    }
    let receipt = record_body(&code, "proposal-receipt");
    assert!(
        receipt.contains("transaction:") && receipt.contains("lamport:"),
        "host receipt is where id/tx/lamport are assigned"
    );

    let swift = read_text(&root, "apps/ios/Sources/Shared/Contracts/EffectSink.swift");
    let struct_start = swift
        .find("struct ChangeSetProposal")
        .expect("Swift ChangeSetProposal exists");
    let body = &swift[struct_start..];
    let body = &body[..body.find("\n}").expect("struct closes")];
    for forbidden in [
        "var id",
        "var tx",
        "var lamport",
        "var transaction",
        "var seq",
    ] {
        assert!(
            !body.contains(forbidden),
            "Swift ChangeSetProposal must not contain `{forbidden}`"
        );
    }
}
