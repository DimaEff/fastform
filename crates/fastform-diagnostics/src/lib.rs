#![forbid(unsafe_code)]

//! Crash-log contract types, generated JSON Schema and validator
//! (`design/50 §11.1`).
//!
//! Rust owns the schema and the closed dictionary; the iOS app owns the only
//! writer (`CrashLogWriter`). This crate never writes files and adds no C ABI.

mod code;
mod validate;

pub use code::{CrashCode, CrashDocumentBucket, CrashKind, CrashPhase, CrashPlatform, CrashTool};
pub use validate::{CrashValidationError, validate_json, validate_record};

use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};

/// Schema version carried by every crash record.
pub const SCHEMA_VERSION: &str = "fastform.crash/1";

/// Maximum size of one compact JSON crash record.
pub const MAX_CRASH_RECORD_BYTES: usize = 2048;

/// Repository-relative path of the generated crash JSON Schema.
pub const CRASH_SCHEMA_PATH: &str = "contracts/schema/crash.json";

/// Stable `$id` of the crash JSON Schema.
pub const CRASH_SCHEMA_ID: &str = "https://fastform.dev/schema/crash.json";

/// App version, build and FFI API version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CrashApp {
    /// Semantic app version (`0.5.0`).
    #[schemars(regex(pattern = r"^[0-9]+\.[0-9]+\.[0-9]+$"))]
    pub version: String,
    /// Numeric build string.
    #[schemars(regex(pattern = r"^[0-9]+$"))]
    pub build: String,
    /// FFI API version (integer ≥ 0).
    #[schemars(range(min = 0))]
    pub api_version: u32,
}

/// Platform and OS version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CrashOs {
    /// Closed platform dictionary.
    pub platform: CrashPlatform,
    /// Numeric dotted OS version, or `unknown`.
    #[schemars(regex(pattern = r"^(unknown|[0-9]+(\.[0-9]+)*)$"), length(max = 32))]
    pub version: String,
}

/// Optional, non-identifying application state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CrashState {
    /// Closed lifecycle phase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<CrashPhase>,
    /// Closed active-tool token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<CrashTool>,
    /// Closed document-size bucket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_bucket: Option<CrashDocumentBucket>,
}

/// One crash-log record (`fastform.crash/1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CrashRecord {
    /// Schema version; always `fastform.crash/1`.
    #[schemars(extend("const" = "fastform.crash/1"))]
    pub schema: String,
    /// Crash kind.
    pub kind: CrashKind,
    /// Wall-clock Unix seconds from the host.
    pub at_unix: i64,
    /// App identity.
    pub app: CrashApp,
    /// OS identity.
    pub os: CrashOs,
    /// Optional state; the key itself is required and may be `null`.
    #[schemars(required)]
    pub state: Option<CrashState>,
    /// Closed crash code.
    pub code: CrashCode,
}

impl CrashRecord {
    /// Builds a record with the fixed schema version.
    #[must_use]
    pub fn new(
        kind: CrashKind,
        at_unix: i64,
        app: CrashApp,
        os: CrashOs,
        state: Option<CrashState>,
        code: CrashCode,
    ) -> Self {
        Self {
            schema: SCHEMA_VERSION.to_owned(),
            kind,
            at_unix,
            app,
            os,
            state,
            code,
        }
    }
}

/// Renders the `fastform.crash/1` JSON Schema from the Rust types.
#[must_use]
pub fn crash_schema() -> String {
    String::from("{}\n")
}

#[allow(
    dead_code,
    reason = "red skeleton keeps the schema import for the implementation"
)]
fn schema_value() -> serde_json::Value {
    schema_for!(CrashRecord).to_value()
}

#[cfg(test)]
mod tests {
    use super::{
        CRASH_SCHEMA_PATH, CrashApp, CrashCode, CrashDocumentBucket, CrashKind, CrashOs,
        CrashPhase, CrashPlatform, CrashRecord, CrashState, CrashTool, MAX_CRASH_RECORD_BYTES,
        SCHEMA_VERSION, crash_schema, validate_json, validate_record,
    };

    fn base_record() -> CrashRecord {
        CrashRecord::new(
            CrashKind::UncleanExit,
            1_766_400_000,
            CrashApp {
                version: "0.5.0".to_owned(),
                build: "42".to_owned(),
                api_version: 3,
            },
            CrashOs {
                platform: CrashPlatform::Ios,
                version: "27.2".to_owned(),
            },
            Some(CrashState {
                phase: Some(CrashPhase::Drawing),
                tool: Some(CrashTool::Brush),
                document_bucket: Some(CrashDocumentBucket::UpTo1000),
            }),
            CrashCode::CrashUnclean,
        )
    }

    #[test]
    fn crash_schema_validates_records_and_rejects_unknown_fields() {
        let record = base_record();
        assert_eq!(record.schema, SCHEMA_VERSION);
        assert_eq!(validate_record(&record), Ok(()));
        let json = serde_json::to_string(&record).expect("record serializes");
        assert!(json.len() <= MAX_CRASH_RECORD_BYTES);
        assert_eq!(validate_json(&json), Ok(()));

        for fixture in [
            include_str!("../fixtures/unclean_exit.json"),
            include_str!("../fixtures/metrickit.json"),
            include_str!("../fixtures/poisoned.json"),
            include_str!("../fixtures/exception.json"),
        ] {
            let fixture = fixture.trim();
            assert_eq!(validate_json(fixture), Ok(()), "fixture: {fixture}");
        }

        let mut unknown_field: serde_json::Value =
            serde_json::from_str(&json).expect("record JSON parses");
        unknown_field
            .as_object_mut()
            .expect("record is an object")
            .insert(
                "path".to_owned(),
                serde_json::json!("/Users/alice/doc.fastform"),
            );
        assert!(validate_json(&unknown_field.to_string()).is_err());

        let mut unknown_code: serde_json::Value =
            serde_json::from_str(&json).expect("record JSON parses");
        unknown_code
            .as_object_mut()
            .expect("record is an object")
            .insert("code".to_owned(), serde_json::json!("made.up"));
        assert!(validate_json(&unknown_code.to_string()).is_err());

        let mut missing_state: serde_json::Value =
            serde_json::from_str(&json).expect("record JSON parses");
        missing_state
            .as_object_mut()
            .expect("record is an object")
            .remove("state");
        assert!(validate_json(&missing_state.to_string()).is_err());

        let mut nested_extra: serde_json::Value =
            serde_json::from_str(&json).expect("record JSON parses");
        nested_extra["app"]["document"] = serde_json::json!("notes.fastform");
        assert!(validate_json(&nested_extra.to_string()).is_err());

        let mut wrong_schema = base_record();
        wrong_schema.schema = "fastform.crash/2".to_owned();
        assert!(validate_record(&wrong_schema).is_err());

        let schema: serde_json::Value =
            serde_json::from_str(&crash_schema()).expect("schema JSON parses");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["$id"], "https://fastform.dev/schema/crash.json");
        assert!(CRASH_SCHEMA_PATH.ends_with("/crash.json"));
        let required: Vec<_> = schema["required"]
            .as_array()
            .expect("required is an array")
            .iter()
            .map(|value| value.as_str().expect("required entries are strings"))
            .collect();
        assert_eq!(
            required,
            ["schema", "kind", "at_unix", "app", "os", "state", "code"]
        );
        assert!(
            schema["properties"]["os"]["properties"]["platform"]["enum"]
                .as_array()
                .expect("platform enum")
                .iter()
                .any(|value| value == "unknown")
        );
    }

    #[test]
    fn crash_record_never_contains_pii_or_paths_all_paths() {
        let record = base_record();
        let json = serde_json::to_string(&record).expect("record serializes");
        assert_eq!(
            json.matches('/').count(),
            1,
            "only the fixed schema token may contain a slash: {json}"
        );
        assert!(json.contains("\"schema\":\"fastform.crash/1\""));
        for forbidden in ["@", "Users", ".fastform", "alice"] {
            assert!(
                !json.contains(forbidden),
                "record leaked {forbidden}: {json}"
            );
        }
        assert!(!json.to_lowercase().contains("uuid"));

        let fixtures = [
            include_str!("../fixtures/unclean_exit.json").trim(),
            include_str!("../fixtures/metrickit.json").trim(),
            include_str!("../fixtures/poisoned.json").trim(),
            include_str!("../fixtures/exception.json").trim(),
        ];
        for fixture in fixtures {
            assert_eq!(validate_json(fixture), Ok(()), "fixture: {fixture}");
            assert!(!fixture.contains('@'), "fixture has @: {fixture}");
            assert!(!fixture.contains("Users/"), "fixture has path: {fixture}");
            assert!(!fixture.to_lowercase().contains("uuid"));
        }

        let mut hostile_version = base_record();
        hostile_version.app.version = "0.5.0/Users/alice/secret.fastform".to_owned();
        assert!(validate_record(&hostile_version).is_err());
        assert!(
            validate_record(&hostile_version)
                .err()
                .is_some_and(|error| !error.to_string().contains("alice"))
        );

        let mut hostile_os = base_record();
        hostile_os.os.version = "alice@example.com".to_owned();
        assert!(validate_record(&hostile_os).is_err());

        let mut hostile_build = base_record();
        hostile_build.app.build = "12345678-1234-1234-1234-123456789abc".to_owned();
        assert!(validate_record(&hostile_build).is_err());

        let mut bad_len = base_record();
        bad_len.os.version = "1.2.3.4.5.6.7.8.9.10.11.12.13.14.15".to_owned();
        assert!(validate_record(&bad_len).is_err());

        let mut oversized = base_record();
        oversized.app.version = format!("0.5.0{}", "0".repeat(MAX_CRASH_RECORD_BYTES));
        assert!(validate_record(&oversized).is_err());
        assert!(validate_json(&"x".repeat(MAX_CRASH_RECORD_BYTES + 1)).is_err());

        for code in CrashCode::ALL {
            assert!(!code.as_str().contains(['/', '@', '\\']));
        }
        for token in CrashKind::ALL
            .iter()
            .map(|value| value.as_str())
            .chain(CrashPlatform::ALL.iter().map(|value| value.as_str()))
            .chain(CrashPhase::ALL.iter().map(|value| value.as_str()))
            .chain(CrashTool::ALL.iter().map(|value| value.as_str()))
            .chain(CrashDocumentBucket::ALL.iter().map(|value| value.as_str()))
        {
            assert!(!token.contains(['/', '@', '\\', ' ']));
            assert!(!token.to_lowercase().contains("uuid"));
        }
    }
}
