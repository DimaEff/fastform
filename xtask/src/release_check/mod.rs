//! `xtask release-check`: the local L4 release gate (`design/50 §12.4`).
//!
//! The gate is split in two layers:
//!
//! - [`check`] evaluates a repository root plus externally observed facts
//!   ([`External`]). Integration tests build throwaway fixture trees and call
//!   it directly; no device numbers are fabricated in the real repository.
//! - [`run`] is the CLI: it observes the machine gates and `codesign`, then
//!   calls [`check`]. It never signs, uploads, blesses, fills artifacts, runs
//!   W3 or lowers a pinned limit.
//!
//! `--ci-unsigned` is a `CODE_SIGNING_ALLOWED=NO` compile-check mode: it never
//! treats an unsigned build as signed, marks the signing/TestFlight gates
//! `UNSIGNED`, and always exits NO-GO.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

mod abi;
mod binary_plist;
mod build;
mod cli;
mod device;
mod host;
mod human;
mod milestone;
mod mutants;
mod scope;
mod support;

pub use cli::run;
pub use milestone::measure_artifact;
pub use support::table_rows;

use abi::check_abi;
use build::check_build;
use device::{check_device_metrics, check_device_push, check_device_rc_size};
use host::check_host;
use human::check_human;
use milestone::check_milestone;
use mutants::check_mutants;
use scope::check_scope;

/// External gates whose commands the CLI runs and observes.
pub const EXTERNAL_GATE_IDS: &[&str] = &[
    "machine.verify_l2",
    "machine.nextest",
    "machine.doc_tests",
    "machine.codegen",
    "machine.test_manifest",
    "machine.agents",
    "machine.tasks",
    "abi.ffi_smoke",
    "abi.wit_contracts",
];

/// External commands behind [`EXTERNAL_GATE_IDS`]: `(id, program, args)`.
const EXTERNAL_COMMANDS: &[(&str, &str, &[&str])] = &[
    ("machine.verify_l2", "mise", &["run", "verify-l2"]),
    (
        "machine.nextest",
        "cargo",
        &["nextest", "run", "--workspace", "--locked"],
    ),
    (
        "machine.doc_tests",
        "cargo",
        &["test", "--workspace", "--doc"],
    ),
    (
        "machine.codegen",
        "cargo",
        &["run", "-q", "-p", "xtask", "--", "codegen", "--check"],
    ),
    (
        "machine.test_manifest",
        "cargo",
        &["run", "-q", "-p", "xtask", "--", "test-manifest", "check"],
    ),
    (
        "machine.agents",
        "cargo",
        &["run", "-q", "-p", "xtask", "--", "agents", "check"],
    ),
    (
        "machine.tasks",
        "cargo",
        &["run", "-q", "-p", "xtask", "--", "tasks", "check"],
    ),
    ("abi.ffi_smoke", "mise", &["run", "ffi-smoke"]),
    (
        "abi.wit_contracts",
        "cargo",
        &[
            "test",
            "--locked",
            "-p",
            "fastform-conformance",
            "--test",
            "wit_contract",
        ],
    ),
];

/// The honesty statement printed in every report (design/50 §12.4 item 10).
pub const HONESTY: &str = "release-check verifies presence, schema, signature and hashes; \
it cannot prove human authorship of artifacts. Textual claims without an artifact are not \
evidence. Go/no-go is signed by a human.";

const MIB: u64 = 1024 * 1024;
const METRICS_ARTIFACT: &str = "reports/ios/metrics.csv";
const PUSH_ARTIFACT: &str = "reports/ios/push.csv";
const RC_SIZE_ARTIFACT: &str = "reports/ios/rc-size.csv";

/// Arguments of `xtask release-check`.
#[derive(Debug, Clone, clap::Args)]
pub struct Args {
    /// Repository root to inspect.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub root: PathBuf,
    /// CI compile-check mode: does not run codesign and never counts unsigned
    /// as signed; the result is always NO-GO.
    #[arg(long)]
    pub ci_unsigned: bool,
}

/// Gate verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    NoGo,
    Unsigned,
}

impl Status {
    /// Textual label used in the report.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NoGo => "NO-GO",
            Self::Unsigned => "UNSIGNED",
        }
    }
}

/// One gate result.
#[derive(Debug, Clone)]
pub struct Gate {
    pub id: &'static str,
    pub status: Status,
    pub detail: String,
}

/// The release-check report.
#[derive(Debug, Clone)]
pub struct Report {
    pub gates: Vec<Gate>,
    pub unsigned: bool,
    pub honesty: String,
}

impl Report {
    /// Go only when every gate is `ok` and the run was not unsigned.
    #[must_use]
    pub fn is_go(&self) -> bool {
        !self.unsigned && self.gates.iter().all(|gate| gate.status == Status::Ok)
    }

    /// Looks up a gate by id.
    #[must_use]
    pub fn gate(&self, id: &str) -> Option<&Gate> {
        self.gates.iter().find(|gate| gate.id == id)
    }

    /// The id of the first failing gate, if any.
    #[must_use]
    pub fn first_failure(&self) -> Option<&Gate> {
        self.gates.iter().find(|gate| gate.status != Status::Ok)
    }

    /// Renders the human-readable report.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        for gate in &self.gates {
            let _ = writeln!(
                out,
                "{:<32} {:<8} {}",
                gate.id,
                gate.status.label(),
                gate.detail
            );
        }
        let _ = writeln!(out, "honesty: {}", self.honesty);
        let verdict = if self.is_go() { "GO" } else { "NO-GO" };
        let _ = writeln!(out, "release-check: {verdict}");
        out
    }
}

/// One observed external command gate.
#[derive(Debug, Clone)]
pub struct ExternalGate {
    pub id: &'static str,
    pub ok: bool,
    pub detail: String,
}

/// Observed codesign result for the archive/app bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signature {
    Signed {
        team_identifier: String,
        ad_hoc: bool,
    },
    Unsigned,
    Unavailable,
}

/// Facts the CLI observes by running external commands.
#[derive(Debug, Clone)]
pub struct External {
    pub gates: Vec<ExternalGate>,
    pub signature: Signature,
}

impl External {
    /// Fixture helper: every external command passed and the app is signed.
    #[must_use]
    pub fn all_ok() -> Self {
        Self {
            gates: EXTERNAL_GATE_IDS
                .iter()
                .map(|id| ExternalGate {
                    id,
                    ok: true,
                    detail: "ok (fixture)".to_owned(),
                })
                .collect(),
            signature: Signature::Signed {
                team_identifier: "A68XWF77X2".to_owned(),
                ad_hoc: false,
            },
        }
    }
}

type Outcome = Result<String, String>;

fn push_outcome(gates: &mut Vec<Gate>, id: &'static str, outcome: Outcome) {
    match outcome {
        Ok(detail) => gates.push(Gate {
            id,
            status: Status::Ok,
            detail,
        }),
        Err(detail) => gates.push(Gate {
            id,
            status: Status::NoGo,
            detail,
        }),
    }
}

fn check_external(external: &External) -> Vec<Gate> {
    let mut gates = Vec::new();
    for id in EXTERNAL_GATE_IDS {
        let outcome = match external.gates.iter().find(|gate| gate.id == *id) {
            Some(gate) if gate.ok => Ok(gate.detail.clone()),
            Some(gate) => Err(format!("external gate `{id}` failed: {}", gate.detail)),
            None => Err(format!("external gate `{id}` was not observed")),
        };
        push_outcome(&mut gates, id, outcome);
    }
    gates
}

/// Pure artifact gate evaluation (fixture entry point).
///
/// Never signs, uploads, blesses, fills artifacts, runs W3 or lowers a pinned
/// limit: it only reads the tree under `root` and the externally observed
/// facts in `external`.
#[must_use]
pub fn check(root: &Path, ci_unsigned: bool, external: &External) -> Report {
    let mut gates = check_external(external);
    check_abi(root, &mut gates);
    check_milestone(root, &mut gates);
    push_outcome(&mut gates, "device.metrics", check_device_metrics(root));
    push_outcome(&mut gates, "device.push", check_device_push(root));
    push_outcome(&mut gates, "device.rc_size", check_device_rc_size(root));
    check_host(root, &mut gates);
    check_human(root, &mut gates);
    check_scope(root, &mut gates);
    check_build(root, ci_unsigned, external, &mut gates);
    push_outcome(&mut gates, "mutants.l3", check_mutants(root));

    if ci_unsigned && let Some(gate) = gates.iter_mut().find(|gate| gate.id == "scope.testflight") {
        gate.status = Status::Unsigned;
        gate.detail = format!(
            "UNSIGNED: TestFlight requires a signed archive; --ci-unsigned is a CODE_SIGNING_ALLOWED=NO compile-check only; {}",
            gate.detail
        );
    }

    Report {
        gates,
        unsigned: ci_unsigned,
        honesty: HONESTY.to_owned(),
    }
}
