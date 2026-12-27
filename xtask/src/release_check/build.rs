use std::path::{Path, PathBuf};

use super::binary_plist::{self, PlistValue};
use super::support::{file_sha256, read_bytes, read_text, sha256_hex};
use super::{External, Gate, Outcome, Signature, Status, push_outcome};

const APP_BUNDLE_CANDIDATES: &[&str] = &[
    "target/FastFormDemo.xcarchive/Products/Applications/FastFormDemo.app",
    "apps/ios/build/Build/Products/Release-iphoneos/FastFormDemo.app",
];

pub(super) fn find_app_bundle(root: &Path) -> Option<PathBuf> {
    APP_BUNDLE_CANDIDATES
        .iter()
        .map(|rel| root.join(rel))
        .find(|path| path.is_dir())
}

fn app_rel(root: &Path, app: &Path) -> String {
    app.strip_prefix(root)
        .unwrap_or(app)
        .to_string_lossy()
        .replace('\\', "/")
}

fn plist_value(xml: &str, key: &str) -> Option<PlistValue> {
    let needle = format!("<key>{key}</key>");
    let start = xml.find(&needle)? + needle.len();
    let rest = xml[start..].trim_start();
    if let Some(inner) = rest.strip_prefix("<string>") {
        let end = inner.find("</string>")?;
        return Some(PlistValue::String(inner[..end].to_owned()));
    }
    if let Some(inner) = rest.strip_prefix("<integer>") {
        let end = inner.find("</integer>")?;
        return Some(PlistValue::String(inner[..end].trim().to_owned()));
    }
    if rest.starts_with("<true/>") {
        return Some(PlistValue::Bool(true));
    }
    if rest.starts_with("<false/>") {
        return Some(PlistValue::Bool(false));
    }
    Some(PlistValue::Other)
}

fn is_version_0xy(value: &str) -> bool {
    let parts = value.split('.').collect::<Vec<_>>();
    parts.len() == 3
        && parts[0] == "0"
        && parts[1..]
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn plist_string(value: Option<PlistValue>, key: &str) -> Result<String, String> {
    match value {
        Some(PlistValue::String(value)) => Ok(value),
        Some(PlistValue::Bool(_)) => Err(format!("{key} is a boolean, expected a string")),
        Some(PlistValue::Other) => Err(format!("{key} has an unsupported plist type")),
        None => Err(format!("{key} is missing")),
    }
}

/// Reads one top-level key from an XML or binary `bplist00` property list.
fn read_plist_value(root: &Path, rel: &str, key: &str) -> Result<Option<PlistValue>, String> {
    let bytes = read_bytes(root, rel)?;
    if bytes.starts_with(b"bplist") {
        return binary_plist::value(&bytes, key).map_err(|error| format!("binary plist: {error}"));
    }
    let xml = std::str::from_utf8(&bytes)
        .map_err(|_| "property list is neither XML nor binary plist".to_owned())?;
    Ok(plist_value(xml, key))
}

fn read_plist_string(root: &Path, rel: &str, key: &str) -> Result<String, String> {
    let value = read_plist_value(root, rel, key).map_err(|error| format!("{rel}: {error}"))?;
    plist_string(value, key).map_err(|error| format!("{rel}: {error}"))
}

fn check_build_ffi(root: &Path) -> Outcome {
    let paths = [
        "target/aarch64-apple-ios/release/libfastform_ffi.a",
        "apps/ios/Vendor/libfastform_ffi.a",
    ];
    let mut details = Vec::new();
    for rel in paths {
        let bytes = read_bytes(root, rel)?;
        if bytes.is_empty() {
            return Err(format!("{rel}: empty static library"));
        }
        if !bytes.starts_with(b"!<arch>\n") {
            return Err(format!(
                "{rel}: not an ar archive (`libfastform_ffi.a` for aarch64-apple-ios release)"
            ));
        }
        details.push(format!(
            "{rel} ({} bytes, sha256={})",
            bytes.len(),
            sha256_hex(&bytes)
        ));
    }
    Ok(format!(
        "release aarch64-apple-ios libfastform_ffi.a present: {}",
        details.join(", ")
    ))
}

fn check_build_archive(root: &Path) -> Outcome {
    let app = find_app_bundle(root).ok_or_else(|| {
        format!(
            "no .xcarchive/.app release bundle found (looked at {})",
            APP_BUNDLE_CANDIDATES.join(", ")
        )
    })?;
    let rel = app_rel(root, &app);
    let has_archive = app.join("Info.plist").is_file();
    if !has_archive {
        return Err(format!("{rel}: Info.plist missing from app bundle"));
    }
    Ok(format!(
        "release app bundle present: {rel} (inside .xcarchive: {})",
        rel.contains(".xcarchive")
    ))
}

fn check_build_signing(root: &Path, ci_unsigned: bool, external: &External) -> (Status, String) {
    if ci_unsigned {
        return (
            Status::Unsigned,
            "UNSIGNED: --ci-unsigned is a CODE_SIGNING_ALLOWED=NO compile-check; the app is not signed and cannot satisfy TestFlight; NO-GO"
                .to_owned(),
        );
    }
    let Some(app) = find_app_bundle(root) else {
        return (
            Status::NoGo,
            "no .xcarchive/.app release bundle to verify signature".to_owned(),
        );
    };
    let rel = app_rel(root, &app);
    match &external.signature {
        Signature::Signed {
            team_identifier,
            ad_hoc: false,
        } if !team_identifier.trim().is_empty() => (
            Status::Ok,
            format!(
                "{rel}: codesign --verify --deep --strict ok; TeamIdentifier={team_identifier}; not ad-hoc"
            ),
        ),
        Signature::Signed { ad_hoc: true, .. } => (
            Status::NoGo,
            format!("{rel}: ad-hoc signature is not a release signature"),
        ),
        Signature::Signed {
            team_identifier, ..
        } => (
            Status::NoGo,
            format!("{rel}: TeamIdentifier missing or `not set` (`{team_identifier}`)"),
        ),
        Signature::Unsigned => (
            Status::NoGo,
            format!(
                "{rel}: unsigned or invalid signature (codesign --verify --deep --strict failed); strict release-check requires a signed archive"
            ),
        ),
        Signature::Unavailable => (
            Status::NoGo,
            format!("{rel}: codesign result unavailable; failing closed"),
        ),
    }
}

fn check_build_info_plist(root: &Path) -> Outcome {
    let app = find_app_bundle(root)
        .ok_or_else(|| "no .xcarchive/.app release bundle found".to_owned())?;
    let rel = app_rel(root, &app);
    let plist_rel = format!("{rel}/Info.plist");
    let version = read_plist_string(root, &plist_rel, "CFBundleShortVersionString")?;
    if !is_version_0xy(&version) {
        return Err(format!(
            "{plist_rel}: CFBundleShortVersionString `{version}` must be 0.x.y (e.g. 0.5.0)"
        ));
    }
    let build = read_plist_string(root, &plist_rel, "CFBundleVersion")?;
    if build.is_empty() || !build.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "{plist_rel}: CFBundleVersion `{build}` must be numeric"
        ));
    }
    match read_plist_value(root, &plist_rel, "ITSAppUsesNonExemptEncryption")
        .map_err(|error| format!("{plist_rel}: {error}"))?
    {
        Some(PlistValue::Bool(_)) => {}
        Some(PlistValue::String(value)) => {
            if !matches!(value.as_str(), "false" | "true" | "NO" | "YES") {
                return Err(format!(
                    "{plist_rel}: ITSAppUsesNonExemptEncryption `{value}` is not a boolean"
                ));
            }
        }
        _ => {
            return Err(format!(
                "{plist_rel}: ITSAppUsesNonExemptEncryption is missing"
            ));
        }
    }
    Ok(format!(
        "{plist_rel}: CFBundleShortVersionString={version}; CFBundleVersion={build}; ITSAppUsesNonExemptEncryption set; sha256={}",
        file_sha256(root, &plist_rel)?
    ))
}

fn check_build_privacy(root: &Path) -> Outcome {
    let app = find_app_bundle(root)
        .ok_or_else(|| "no .xcarchive/.app release bundle found".to_owned())?;
    let rel = app_rel(root, &app);
    let privacy_rel = format!("{rel}/PrivacyInfo.xcprivacy");
    let xml = read_text(root, &privacy_rel)?;
    match plist_value(&xml, "NSPrivacyTracking") {
        Some(PlistValue::Bool(false)) => {}
        Some(PlistValue::Bool(true)) => {
            return Err(format!("{privacy_rel}: NSPrivacyTracking is true"));
        }
        Some(PlistValue::String(value)) if value == "false" => {}
        Some(_) => {
            return Err(format!(
                "{privacy_rel}: NSPrivacyTracking is not set to false"
            ));
        }
        None => {
            return Err(format!("{privacy_rel}: NSPrivacyTracking is missing"));
        }
    }
    Ok(format!(
        "{privacy_rel}: NSPrivacyTracking=false; sha256={}",
        file_sha256(root, &privacy_rel)?
    ))
}

fn check_build_changelog(root: &Path) -> Outcome {
    let app = find_app_bundle(root)
        .ok_or_else(|| "no .xcarchive/.app release bundle found".to_owned())?;
    let rel = app_rel(root, &app);
    let plist_rel = format!("{rel}/Info.plist");
    let version = read_plist_string(root, &plist_rel, "CFBundleShortVersionString")?;
    let build = read_plist_string(root, &plist_rel, "CFBundleVersion")?;
    let changelog = read_text(root, "CHANGELOG.md")?;
    let mut found = None;
    for line in changelog.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("## ") else {
            continue;
        };
        let Some(build_start) = rest.find("(build ") else {
            continue;
        };
        let tail = &rest[build_start + "(build ".len()..];
        let Some(build_end) = tail.find(')') else {
            continue;
        };
        let changelog_build = tail[..build_end].trim();
        let changelog_version = rest.split_whitespace().next().unwrap_or("");
        found = Some((changelog_version.to_owned(), changelog_build.to_owned()));
        break;
    }
    let Some((changelog_version, changelog_build)) = found else {
        return Err("CHANGELOG.md has no `## <version> ... (build <n>)` heading".to_owned());
    };
    if changelog_version != version || changelog_build != build {
        return Err(format!(
            "CHANGELOG.md heading `{changelog_version} (build {changelog_build})` does not match Info.plist `{version} (build {build})`"
        ));
    }
    Ok(format!(
        "CHANGELOG.md matches bundle version {version} (build {build}); sha256={}",
        file_sha256(root, "CHANGELOG.md")?
    ))
}

pub(super) fn check_build(
    root: &Path,
    ci_unsigned: bool,
    external: &External,
    gates: &mut Vec<Gate>,
) {
    push_outcome(gates, "build.ffi_lib", check_build_ffi(root));
    push_outcome(gates, "build.archive", check_build_archive(root));
    let (status, detail) = check_build_signing(root, ci_unsigned, external);
    gates.push(Gate {
        id: "build.signing",
        status,
        detail,
    });
    push_outcome(gates, "build.info_plist", check_build_info_plist(root));
    push_outcome(gates, "build.privacy", check_build_privacy(root));
    push_outcome(gates, "build.changelog", check_build_changelog(root));
}
