use std::path::Path;
use std::process::Command;

use anyhow::{Result, bail};

use super::build::find_app_bundle;
use super::{Args, EXTERNAL_COMMANDS, External, ExternalGate, Signature, Status, check};

fn compact_tail(text: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars = compact.chars().collect::<Vec<_>>();
    if chars.len() <= 600 {
        compact
    } else {
        chars[chars.len() - 600..].iter().collect()
    }
}

fn run_external_command(
    root: &Path,
    id: &'static str,
    program: &str,
    args: &[&str],
) -> ExternalGate {
    match Command::new(program).args(args).current_dir(root).output() {
        Ok(output) => {
            if output.status.success() {
                ExternalGate {
                    id,
                    ok: true,
                    detail: format!("ok: {program} {}", args.join(" ")),
                }
            } else {
                let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
                combined.push('\n');
                combined.push_str(&String::from_utf8_lossy(&output.stderr));
                let code = output
                    .status
                    .code()
                    .map_or_else(|| "signal".to_owned(), |code| code.to_string());
                ExternalGate {
                    id,
                    ok: false,
                    detail: format!(
                        "failed (exit {code}): {program} {} — {}",
                        args.join(" "),
                        compact_tail(&combined)
                    ),
                }
            }
        }
        Err(error) => ExternalGate {
            id,
            ok: false,
            detail: format!("failed to run `{program}`: {error}"),
        },
    }
}

fn observe_external(root: &Path, ci_unsigned: bool) -> External {
    let gates = EXTERNAL_COMMANDS
        .iter()
        .map(|(id, program, args)| run_external_command(root, id, program, args))
        .collect();
    External {
        gates,
        signature: observe_signature(root, ci_unsigned),
    }
}

fn observe_signature(root: &Path, ci_unsigned: bool) -> Signature {
    if ci_unsigned {
        return Signature::Unsigned;
    }
    let Some(app) = find_app_bundle(root) else {
        return Signature::Unavailable;
    };
    let verify = Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&app)
        .output();
    match verify {
        Err(_) => return Signature::Unavailable,
        Ok(output) if !output.status.success() => return Signature::Unsigned,
        Ok(_) => {}
    }
    let info = Command::new("codesign")
        .args(["-dv", "--verbose=4"])
        .arg(&app)
        .output();
    let Ok(info) = info else {
        return Signature::Unavailable;
    };
    if !info.status.success() {
        return Signature::Unavailable;
    }
    let mut combined = String::from_utf8_lossy(&info.stdout).into_owned();
    combined.push('\n');
    combined.push_str(&String::from_utf8_lossy(&info.stderr));
    let mut team_identifier = String::new();
    for line in combined.lines() {
        if let Some(rest) = line.trim().strip_prefix("TeamIdentifier=") {
            let value = rest.trim();
            if value != "not set" {
                value.clone_into(&mut team_identifier);
            }
        }
    }
    let lower = combined.to_lowercase();
    let ad_hoc = lower.contains("signature=adhoc") || lower.contains("adhoc");
    Signature::Signed {
        team_identifier,
        ad_hoc,
    }
}

/// CLI entry point.
///
/// Observes the machine gates and `codesign`, evaluates [`check`], prints the
/// report, and fails (non-zero exit) on NO-GO or `--ci-unsigned`.
///
/// # Errors
///
/// Returns an error (non-zero exit) on NO-GO.
pub fn run(args: &Args) -> Result<()> {
    let root = &args.root;
    let external = observe_external(root, args.ci_unsigned);
    let report = check(root, args.ci_unsigned, &external);
    print!("{}", report.render());
    if report.is_go() {
        Ok(())
    } else {
        let failed = report
            .gates
            .iter()
            .filter(|gate| gate.status != Status::Ok)
            .count();
        bail!("release-check: NO-GO ({failed} gate(s) not ok)")
    }
}
