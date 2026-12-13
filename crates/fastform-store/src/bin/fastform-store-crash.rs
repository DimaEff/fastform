//! Crash-harness child (`design/47 §10.2`).
//!
//! Seeds a deterministic world, drives one operation to the armed failpoint,
//! writes `READY <point>` through [`Write`] and blocks on stdin. The parent
//! kills this process and inspects the durable state. Process spawning lives
//! only in the conformance driver, never here.

use std::io::Write;
use std::path::{Path, PathBuf};

use fastform_store::fixtures::{self, Scenario};
use fastform_store::{
    ActivationFault, ArtifactInput, BootInput, BootOptions, GcOptions, GenerationId, OpenOptions,
    ProfileName, QuarantineReason, RollbackTarget, SourceClass, Store, StoreError, arm_failpoint,
};

fn main() {
    let code = match run() {
        Ok(()) => 0,
        Err(Failure::Usage(message)) => {
            report(&format!("ERROR {message}"));
            2
        }
        Err(Failure::Missed(point)) => {
            report(&format!("MISSED {point}"));
            3
        }
        Err(Failure::Store(error)) => {
            report(&format!("ERROR {error}"));
            4
        }
    };
    std::process::exit(code);
}

enum Failure {
    Usage(String),
    Missed(String),
    Store(StoreError),
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

struct Args {
    root: PathBuf,
    op: String,
    failpoint: String,
    host_outcome: String,
    scenario: Option<String>,
}

fn parse_args() -> Result<Args, Failure> {
    let mut root = None;
    let mut op = None;
    let mut failpoint = None;
    let mut host_outcome = String::from("success");
    let mut scenario = None;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| Failure::Usage(format!("{flag} needs a value")))?;
        match flag.as_str() {
            "--root" => root = Some(PathBuf::from(value)),
            "--profile" => {
                if value != "default" {
                    return Err(Failure::Usage(format!("unsupported profile {value}")));
                }
            }
            "--op" => op = Some(value),
            "--failpoint" => failpoint = Some(value),
            "--host-outcome" => host_outcome = value,
            "--scenario" => scenario = Some(value),
            other => return Err(Failure::Usage(format!("unknown argument {other}"))),
        }
    }
    Ok(Args {
        root: root.ok_or_else(|| Failure::Usage(String::from("--root is required")))?,
        op: op.ok_or_else(|| Failure::Usage(String::from("--op is required")))?,
        failpoint: failpoint
            .ok_or_else(|| Failure::Usage(String::from("--failpoint is required")))?,
        host_outcome,
        scenario,
    })
}

fn run() -> Result<(), Failure> {
    let args = parse_args()?;
    if !matches!(
        args.host_outcome.as_str(),
        "success" | "fail" | "fail-twice"
    ) {
        return Err(Failure::Usage(format!(
            "unknown host outcome {}",
            args.host_outcome
        )));
    }
    let scenario = match args.scenario.as_deref() {
        Some(name) => scenario_by_name(name)?,
        None => scenario_for(&args.op)?,
    };
    fixtures::seed(&args.root, scenario)?;
    // Arm only after the seed: seeding installs the fixtures and must never
    // block on an install failpoint.
    if !arm_failpoint(&args.failpoint) {
        return Err(Failure::Usage(format!(
            "unknown failpoint {}",
            args.failpoint
        )));
    }
    drive(&args.root, &args.op, args.host_outcome == "fail-twice")?;
    Err(Failure::Missed(args.failpoint))
}

fn scenario_by_name(name: &str) -> Result<Scenario, Failure> {
    match name {
        "default" => Ok(Scenario::Default),
        "trial-one" => Ok(Scenario::TrialOne),
        "rollback" => Ok(Scenario::Rollback),
        "quarantine" => Ok(Scenario::Quarantine),
        "release" => Ok(Scenario::Release),
        "disable" => Ok(Scenario::Disable),
        "gc" => Ok(Scenario::Gc),
        other => Err(Failure::Usage(format!("unknown scenario {other}"))),
    }
}

fn scenario_for(op: &str) -> Result<Scenario, Failure> {
    match op {
        "install" | "boot" | "commit" | "abort" => Ok(Scenario::Default),
        "rollback" => Ok(Scenario::Rollback),
        "quarantine" => Ok(Scenario::Quarantine),
        "release" => Ok(Scenario::Release),
        "disable" => Ok(Scenario::Disable),
        "gc" => Ok(Scenario::Gc),
        other => Err(Failure::Usage(format!("unknown op {other}"))),
    }
}

fn open(root: &Path) -> Result<Store, StoreError> {
    Store::open(
        root,
        ProfileName::new("default").expect("valid profile"),
        fixtures::bundle(),
        &OpenOptions {
            allow_local_sources: true,
        },
    )
}

fn drive(root: &Path, op: &str, fail_twice: bool) -> Result<(), Failure> {
    let mut store = open(root)?;
    match op {
        "install" => {
            let artifact = fixtures::community_artifact();
            store.install_artifact(ArtifactInput {
                path: &artifact,
                source: SourceClass::File,
            })?;
        }
        "boot" => {
            write_live_new(&store)?;
            let spec = fixtures::new_spec();
            store.boot(&BootOptions::default(), BootInput::Resolved(&spec))?;
        }
        "commit" => {
            write_live_new(&store)?;
            let spec = fixtures::new_spec();
            let report = store.boot(&BootOptions::default(), BootInput::Resolved(&spec))?;
            store.commit(&report.activation)?;
        }
        "abort" => {
            let spec = fixtures::old_spec();
            let report = store.boot(&BootOptions::default(), BootInput::Resolved(&spec))?;
            let retry = store.abort(&report.activation, fault())?;
            if fail_twice {
                store.abort(&retry, fault())?;
            }
        }
        "rollback" => {
            let target = GenerationId::new(1).expect("valid generation");
            let spec = fixtures::old_spec();
            let plan = store.rollback_plan(RollbackTarget::Generation(target), Some(&spec))?;
            store.rollback(&plan, true)?;
        }
        "release" => {
            let target = fixtures::release_target();
            store.release(Some(&fixtures::old_spec()), &target.id, target.version)?;
        }
        "quarantine" => {
            let target = fixtures::quarantine_target();
            store.quarantine(
                Some(&fixtures::old_spec()),
                &target.id,
                target.version,
                QuarantineReason::Manual,
            )?;
        }
        "disable" => {
            store.disable_third_party(Some(&fixtures::old_spec()))?;
        }
        "gc" => {
            store.gc(&GcOptions {
                artifact_grace_secs: 0,
                keep_recent: 1,
            })?;
        }
        other => return Err(Failure::Usage(format!("unknown op {other}"))),
    }
    Ok(())
}

/// Stands in for the host that durably applies the new configuration before
/// asking the store to activate it.
fn write_live_new(store: &Store) -> Result<(), StoreError> {
    let spec = fixtures::new_spec();
    write_file(
        &store.profile_dir().join("config.toml"),
        &spec.snapshot.config_toml,
    )?;
    write_file(
        &store.profile_dir().join("lock.toml"),
        &spec.snapshot.lock_toml,
    )
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    std::fs::write(path, bytes).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn fault() -> ActivationFault {
    ActivationFault::Load {
        plugin: fixtures::demo_ref(),
        detail: String::from("crash-harness activation failure"),
    }
}

/// Writes one protocol line through [`Write`]; `println!` is banned in `src/`.
fn report(line: &str) {
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}
