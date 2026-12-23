//! Closed crash-log dictionaries (`design/50 §11.1`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Stable crash-code dictionary tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum CrashCode {
    /// Process died without a clean marker.
    #[serde(rename = "crash.unclean")]
    CrashUnclean,
    /// `MetricKit` delivered a crash diagnostic on the next launch.
    #[serde(rename = "crash.metrickit")]
    CrashMetricKit,
    /// A fixed exception marker was consumed on the next launch.
    #[serde(rename = "crash.exception")]
    CrashException,
    /// Any token outside this dictionary.
    #[serde(rename = "crash.unknown")]
    CrashUnknown,
    /// An FFI call returned `FfStatus::Poisoned`.
    #[serde(rename = "ffi.poisoned")]
    FfiPoisoned,
    /// Saving a document failed.
    #[serde(rename = "save.failed")]
    SaveFailed,
    /// Opening a store failed.
    #[serde(rename = "store.open_failed")]
    StoreOpenFailed,
    /// The store format version is newer than this app supports.
    #[serde(rename = "store.format_too_new")]
    StoreFormatTooNew,
    /// The store hit an enforced limit.
    #[serde(rename = "store.limit_exceeded")]
    StoreLimitExceeded,
    /// Importing a document failed during decoding.
    #[serde(rename = "import.decode_failed")]
    ImportDecodeFailed,
    /// Importing a document exceeded a size limit.
    #[serde(rename = "import.too_large")]
    ImportTooLarge,
    /// Export rendering failed.
    #[serde(rename = "export.render_failed")]
    ExportRenderFailed,
}

impl CrashCode {
    /// Every token in the closed dictionary.
    pub const ALL: [Self; 12] = [
        Self::CrashUnclean,
        Self::CrashMetricKit,
        Self::CrashException,
        Self::CrashUnknown,
        Self::FfiPoisoned,
        Self::SaveFailed,
        Self::StoreOpenFailed,
        Self::StoreFormatTooNew,
        Self::StoreLimitExceeded,
        Self::ImportDecodeFailed,
        Self::ImportTooLarge,
        Self::ExportRenderFailed,
    ];

    /// The exact JSON token of this code.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CrashUnclean => "crash.unclean",
            Self::CrashMetricKit => "crash.metrickit",
            Self::CrashException => "crash.exception",
            Self::CrashUnknown => "crash.unknown",
            Self::FfiPoisoned => "ffi.poisoned",
            Self::SaveFailed => "save.failed",
            Self::StoreOpenFailed => "store.open_failed",
            Self::StoreFormatTooNew => "store.format_too_new",
            Self::StoreLimitExceeded => "store.limit_exceeded",
            Self::ImportDecodeFailed => "import.decode_failed",
            Self::ImportTooLarge => "import.too_large",
            Self::ExportRenderFailed => "export.render_failed",
        }
    }

    /// Normalizes any token; unknown or unverified tokens become `crash.unknown`.
    #[must_use]
    pub fn normalize(token: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|code| code.as_str() == token)
            .unwrap_or(Self::CrashUnknown)
    }
}

/// Closed crash-kind dictionary tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum CrashKind {
    /// No clean or backgrounded marker was left for the previous boot.
    #[serde(rename = "unclean_exit")]
    UncleanExit,
    /// An OS crash report delivered by `MetricKit`.
    #[serde(rename = "os_crash")]
    OsCrash,
    /// A Rust panic observed through the FFI status boundary.
    #[serde(rename = "panic")]
    Panic,
    /// A previously recorded fixed exception marker.
    #[serde(rename = "exception")]
    Exception,
}

impl CrashKind {
    /// Every token in the closed dictionary.
    pub const ALL: [Self; 4] = [
        Self::UncleanExit,
        Self::OsCrash,
        Self::Panic,
        Self::Exception,
    ];

    /// The exact JSON token of this kind.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UncleanExit => "unclean_exit",
            Self::OsCrash => "os_crash",
            Self::Panic => "panic",
            Self::Exception => "exception",
        }
    }
}

/// Closed OS-platform dictionary tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum CrashPlatform {
    /// iOS.
    #[serde(rename = "ios")]
    Ios,
    /// iPadOS.
    #[serde(rename = "ipados")]
    IpadOs,
    /// macOS.
    #[serde(rename = "macos")]
    MacOs,
    /// Android.
    #[serde(rename = "android")]
    Android,
    /// Windows.
    #[serde(rename = "windows")]
    Windows,
    /// Linux.
    #[serde(rename = "linux")]
    Linux,
    /// Web.
    #[serde(rename = "web")]
    Web,
    /// Any platform outside this dictionary.
    #[serde(rename = "unknown")]
    Unknown,
}

impl CrashPlatform {
    /// Every token in the closed dictionary.
    pub const ALL: [Self; 8] = [
        Self::Ios,
        Self::IpadOs,
        Self::MacOs,
        Self::Android,
        Self::Windows,
        Self::Linux,
        Self::Web,
        Self::Unknown,
    ];

    /// The exact JSON token of this platform.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::IpadOs => "ipados",
            Self::MacOs => "macos",
            Self::Android => "android",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Web => "web",
            Self::Unknown => "unknown",
        }
    }

    /// Normalizes a platform string; unknown strings become `unknown`.
    #[must_use]
    pub fn normalize(token: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|platform| platform.as_str() == token)
            .unwrap_or(Self::Unknown)
    }
}

/// Closed lifecycle-phase dictionary tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum CrashPhase {
    /// Startup.
    #[serde(rename = "startup")]
    Startup,
    /// Idle.
    #[serde(rename = "idle")]
    Idle,
    /// Drawing.
    #[serde(rename = "drawing")]
    Drawing,
    /// Saving.
    #[serde(rename = "saving")]
    Saving,
    /// Exporting.
    #[serde(rename = "exporting")]
    Exporting,
    /// Importing.
    #[serde(rename = "importing")]
    Importing,
    /// Recovery.
    #[serde(rename = "recovery")]
    Recovery,
}

impl CrashPhase {
    /// Every token in the closed dictionary.
    pub const ALL: [Self; 7] = [
        Self::Startup,
        Self::Idle,
        Self::Drawing,
        Self::Saving,
        Self::Exporting,
        Self::Importing,
        Self::Recovery,
    ];

    /// The exact JSON token of this phase.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Idle => "idle",
            Self::Drawing => "drawing",
            Self::Saving => "saving",
            Self::Exporting => "exporting",
            Self::Importing => "importing",
            Self::Recovery => "recovery",
        }
    }
}

/// Closed active-tool dictionary tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum CrashTool {
    /// No tool.
    #[serde(rename = "none")]
    None,
    /// Brush tool.
    #[serde(rename = "brush")]
    Brush,
    /// Eraser tool.
    #[serde(rename = "eraser")]
    Eraser,
    /// Select tool.
    #[serde(rename = "select")]
    Select,
}

impl CrashTool {
    /// Every token in the closed dictionary.
    pub const ALL: [Self; 4] = [Self::None, Self::Brush, Self::Eraser, Self::Select];

    /// The exact JSON token of this tool.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Brush => "brush",
            Self::Eraser => "eraser",
            Self::Select => "select",
        }
    }
}

/// Closed document-size bucket tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum CrashDocumentBucket {
    /// An empty document.
    #[serde(rename = "empty")]
    Empty,
    /// 1–100 objects.
    #[serde(rename = "1-100")]
    UpTo100,
    /// 101–1000 objects.
    #[serde(rename = "101-1000")]
    UpTo1000,
    /// 1001–10000 objects.
    #[serde(rename = "1001-10000")]
    UpTo10000,
    /// More than 10000 objects.
    #[serde(rename = "10001+")]
    Over10000,
}

impl CrashDocumentBucket {
    /// Every token in the closed dictionary.
    pub const ALL: [Self; 5] = [
        Self::Empty,
        Self::UpTo100,
        Self::UpTo1000,
        Self::UpTo10000,
        Self::Over10000,
    ];

    /// The exact JSON token of this bucket.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::UpTo100 => "1-100",
            Self::UpTo1000 => "101-1000",
            Self::UpTo10000 => "1001-10000",
            Self::Over10000 => "10001+",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CrashCode, CrashDocumentBucket, CrashKind, CrashPhase, CrashPlatform, CrashTool};

    #[test]
    fn crash_code_dictionary_is_closed_and_normalizes_unknown() {
        let expected = [
            "crash.unclean",
            "crash.metrickit",
            "crash.exception",
            "crash.unknown",
            "ffi.poisoned",
            "save.failed",
            "store.open_failed",
            "store.format_too_new",
            "store.limit_exceeded",
            "import.decode_failed",
            "import.too_large",
            "export.render_failed",
        ];
        let actual: Vec<_> = CrashCode::ALL.iter().map(|code| code.as_str()).collect();
        assert_eq!(actual, expected);
        assert_eq!(CrashCode::ALL.len(), 12);
        for code in CrashCode::ALL {
            assert_eq!(CrashCode::normalize(code.as_str()), code);
            let json = serde_json::to_string(&code).expect("code serializes");
            assert_eq!(json, format!("\"{}\"", code.as_str()));
            let parsed: CrashCode = serde_json::from_str(&json).expect("code parses");
            assert_eq!(parsed, code);
        }
        for token in [
            "",
            "save",
            "SAVE.FAILED",
            "save.failed ",
            "crash.unclean\n",
            "custom.code",
            "ffi.poisoned_v2",
        ] {
            assert_eq!(CrashCode::normalize(token), CrashCode::CrashUnknown);
            assert!(
                serde_json::from_value::<CrashCode>(serde_json::Value::String(token.to_owned()))
                    .is_err()
            );
        }
        assert_eq!(
            CrashCode::normalize("not.in.dictionary"),
            CrashCode::CrashUnknown
        );
    }

    #[test]
    fn closed_dictionaries_have_exact_tokens() {
        let kind: Vec<_> = CrashKind::ALL.iter().map(|value| value.as_str()).collect();
        assert_eq!(kind, ["unclean_exit", "os_crash", "panic", "exception"]);
        let platform: Vec<_> = CrashPlatform::ALL
            .iter()
            .map(|value| value.as_str())
            .collect();
        assert_eq!(
            platform,
            [
                "ios", "ipados", "macos", "android", "windows", "linux", "web", "unknown"
            ]
        );
        let phase: Vec<_> = CrashPhase::ALL.iter().map(|value| value.as_str()).collect();
        assert_eq!(
            phase,
            [
                "startup",
                "idle",
                "drawing",
                "saving",
                "exporting",
                "importing",
                "recovery"
            ]
        );
        let tool: Vec<_> = CrashTool::ALL.iter().map(|value| value.as_str()).collect();
        assert_eq!(tool, ["none", "brush", "eraser", "select"]);
        let bucket: Vec<_> = CrashDocumentBucket::ALL
            .iter()
            .map(|value| value.as_str())
            .collect();
        assert_eq!(
            bucket,
            ["empty", "1-100", "101-1000", "1001-10000", "10001+"]
        );
        assert_eq!(CrashPlatform::normalize("ios"), CrashPlatform::Ios);
        assert_eq!(CrashPlatform::normalize("visionos"), CrashPlatform::Unknown);
        assert_ne!(CrashPlatform::normalize("ipados"), CrashPlatform::Unknown);
        assert_ne!(CrashPlatform::normalize("unknown"), CrashPlatform::Ios);
    }
}
