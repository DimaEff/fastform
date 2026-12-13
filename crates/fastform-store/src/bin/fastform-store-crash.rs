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
    root: Option<PathBuf>,
    profile: String,
    op: Option<String>,
    failpoint: Option<String>,
    host_outcome: String,
    scenario: Option<String>,
    report: bool,
    help: bool,
}

fn parse_args() -> Result<Args, Failure> {
    let mut root = None;
    let mut profile = String::from("default");
    let mut op = None;
    let mut failpoint = None;
    let mut host_outcome = String::from("success");
    let mut scenario = None;
    let mut report = false;
    let mut help = false;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--help" | "-h" => help = true,
            "--report" => report = true,
            "--root" | "--profile" | "--op" | "--failpoint" | "--host-outcome" | "--scenario" => {
                let value = args
                    .next()
                    .ok_or_else(|| Failure::Usage(format!("{flag} needs a value")))?;
                match flag.as_str() {
                    "--root" => root = Some(PathBuf::from(value)),
                    "--profile" => profile = value,
                    "--op" => op = Some(value),
                    "--failpoint" => failpoint = Some(value),
                    "--host-outcome" => host_outcome = value,
                    "--scenario" => scenario = Some(value),
                    _ => unreachable!("the outer match lists the value flags"),
                }
            }
            other => return Err(Failure::Usage(format!("unknown argument {other}"))),
        }
    }
    if profile != "default" {
        return Err(Failure::Usage(format!("unsupported profile {profile}")));
    }
    Ok(Args {
        root,
        profile,
        op,
        failpoint,
        host_outcome,
        scenario,
        report,
        help,
    })
}

fn run() -> Result<(), Failure> {
    let args = parse_args()?;
    if args.help {
        write_usage();
        return Ok(());
    }
    let root = args
        .root
        .ok_or_else(|| Failure::Usage(String::from("--root is required")))?;
    if args.report {
        return write_report(&root, &args.profile);
    }
    let op = args
        .op
        .ok_or_else(|| Failure::Usage(String::from("--op is required")))?;
    let failpoint = args
        .failpoint
        .ok_or_else(|| Failure::Usage(String::from("--failpoint is required")))?;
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
        None => scenario_for(&op)?,
    };
    let seed = fixtures::seed(&root, scenario)?;
    // Arm only after the seed: seeding installs the fixtures and must never
    // block on an install failpoint.
    if !arm_failpoint(&failpoint) {
        return Err(Failure::Usage(format!("unknown failpoint {failpoint}")));
    }
    drive(&root, &seed, &op, args.host_outcome == "fail-twice")?;
    Err(Failure::Missed(failpoint))
}

/// `--report`: renders the durable state without booting or writing.
fn write_report(root: &Path, profile: &str) -> Result<(), Failure> {
    let profile = ProfileName::new(profile)?;
    let store = Store::open_for_report(root, profile)?;
    let report = store.read_report()?;
    let text = fastform_store::render_report(&report);
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{text}");
    let _ = stdout.flush();
    Ok(())
}

fn write_usage() {
    let mut stdout = std::io::stdout();
    let _ = writeln!(
        stdout,
        "usage:\n  fastform-store-crash --root <tmp> --profile default --op <op> \\\n    \
         --failpoint <point> --host-outcome success|fail|fail-twice [--scenario <name>]\n  \
         fastform-store-crash --report --root <tmp> [--profile default]"
    );
    let _ = stdout.flush();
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
    Store::open_harness(
        root,
        ProfileName::new("default").expect("valid profile"),
        fixtures::bundle(),
        &OpenOptions {
            allow_local_sources: true,
        },
    )
}

fn drive(root: &Path, seed: &fixtures::Seed, op: &str, fail_twice: bool) -> Result<(), Failure> {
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
            write_live_new(&store, seed)?;
            store.boot(&BootOptions::default(), BootInput::Resolved(&seed.new))?;
        }
        "commit" => {
            write_live_new(&store, seed)?;
            let report = store.boot(&BootOptions::default(), BootInput::Resolved(&seed.new))?;
            store.commit(&report.activation)?;
        }
        "abort" => {
            let report = store.boot(&BootOptions::default(), BootInput::Resolved(&seed.old))?;
            let retry = store.abort(&report.activation, fault())?;
            if fail_twice {
                store.abort(&retry, fault())?;
            }
        }
        "rollback" => {
            let target = GenerationId::new(1).expect("valid generation");
            let plan = store.rollback_plan(RollbackTarget::Generation(target), Some(&seed.old))?;
            store.rollback(&plan, true)?;
        }
        "release" => {
            let target = fixtures::release_target();
            store.release(Some(&seed.old), &target.id, target.version)?;
        }
        "quarantine" => {
            let target = fixtures::quarantine_target();
            store.quarantine(
                Some(&seed.old),
                &target.id,
                target.version,
                QuarantineReason::Manual,
            )?;
        }
        "disable" => {
            store.disable_third_party(Some(&seed.old))?;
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
fn write_live_new(store: &Store, seed: &fixtures::Seed) -> Result<(), StoreError> {
    let spec = &seed.new;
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
