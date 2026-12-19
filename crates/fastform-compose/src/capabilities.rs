//! Host requirements (manifest schema 2) and the closed capability vocabulary
//! (`design/48 §4.9`, D6).
//!
//! `[host_requirements].features` is a closed set: `pencil`, `metal` and
//! `surface:embedded`. `filesystem` stays a permission (`[permissions]`) and
//! `arch` is an artifact/build constraint, never a capability. Unknown or
//! duplicate features and over-limit lists are rejected.

use std::collections::BTreeSet;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::manifest::Filesystem;

/// Version of the `[host_requirements]` contract (manifest schema 2).
pub const HOST_REQUIREMENTS_SCHEMA: u32 = 2;

/// Maximum number of feature entries in one `[host_requirements]` list.
pub const MAX_HOST_FEATURES: usize = 16;

/// One closed host feature name.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum HostFeature {
    /// The host exposes the Pencil input path (pressure, tilt, hover).
    #[serde(rename = "pencil")]
    #[schemars(rename = "pencil")]
    Pencil,
    /// The host provides a Metal GPU backend.
    #[serde(rename = "metal")]
    #[schemars(rename = "metal")]
    Metal,
    /// The host can mount an embedded interactive surface.
    #[serde(rename = "surface:embedded")]
    #[schemars(rename = "surface:embedded")]
    SurfaceEmbedded,
}

impl HostFeature {
    /// Every feature the schema knows, in stable declaration order.
    pub const ALL: [Self; 3] = [Self::Pencil, Self::Metal, Self::SurfaceEmbedded];

    /// The wire spelling of this feature.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pencil => "pencil",
            Self::Metal => "metal",
            Self::SurfaceEmbedded => "surface:embedded",
        }
    }

    /// Parses one exact feature spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pencil" => Some(Self::Pencil),
            "metal" => Some(Self::Metal),
            "surface:embedded" => Some(Self::SurfaceEmbedded),
            _ => None,
        }
    }
}

/// Existing capability/permission fields a closed host feature maps onto.
///
/// `surface:embedded` maps to `[capabilities].embedded` plus
/// `document.resources = read`; it never introduces a second permission or a
/// duplicate host-feature field. Other host features need no extra mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityMapping {
    /// Capability field the feature maps onto.
    pub capability_field: &'static str,
    /// Permission field the feature maps onto, when any.
    pub permission_field: Option<&'static str>,
    /// Required permission value, when any.
    pub permission_value: Option<&'static str>,
}

impl HostFeature {
    /// Returns the existing capability/permission mapping for a host feature.
    #[must_use]
    pub const fn capability_mapping(self) -> Option<CapabilityMapping> {
        match self {
            Self::SurfaceEmbedded => Some(CapabilityMapping {
                capability_field: "capabilities.embedded",
                permission_field: Some("document.resources"),
                permission_value: Some("read"),
            }),
            Self::Pencil | Self::Metal => None,
        }
    }
}

/// A host requirement declaration (`[host_requirements]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostRequirements {
    /// Closed host feature names; duplicates and unknown names are errors.
    #[serde(default)]
    #[schemars(length(max = 16), extend("uniqueItems" = true))]
    pub features: Vec<HostFeature>,
}

impl HostRequirements {
    /// True when no host feature is required.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.features.is_empty()
    }

    /// Rejects duplicates and lists above [`MAX_HOST_FEATURES`].
    ///
    /// # Errors
    ///
    /// Returns [`HostRequirementsError::LimitExceeded`] or
    /// [`HostRequirementsError::Duplicate`].
    pub fn validate(&self) -> Result<(), HostRequirementsError> {
        if self.features.len() > MAX_HOST_FEATURES {
            return Err(HostRequirementsError::LimitExceeded {
                max: MAX_HOST_FEATURES,
            });
        }
        let mut seen = BTreeSet::new();
        for feature in &self.features {
            if !seen.insert(*feature) {
                return Err(HostRequirementsError::Duplicate {
                    feature: feature.as_str().to_owned(),
                });
            }
        }
        Ok(())
    }

    /// Parses a closed list of feature names and enforces the limits.
    ///
    /// # Errors
    ///
    /// Returns [`HostRequirementsError::LimitExceeded`] before inspecting the
    /// entries, then the first unknown or duplicate name.
    pub fn from_names(names: &[&str]) -> Result<Self, HostRequirementsError> {
        let features = validate_capabilities(names)?;
        Ok(Self { features })
    }
}

/// Why a host requirements declaration is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostRequirementsError {
    /// The list has more entries than [`MAX_HOST_FEATURES`].
    LimitExceeded {
        /// The owned maximum.
        max: usize,
    },
    /// A feature name is outside the closed set.
    Unknown {
        /// The rejected name.
        feature: String,
    },
    /// A feature name appears more than once.
    Duplicate {
        /// The repeated spelling.
        feature: String,
    },
}

impl fmt::Display for HostRequirementsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LimitExceeded { max } => {
                write!(formatter, "more than {max} host requirement features")
            }
            Self::Unknown { feature } => write!(formatter, "unknown host feature `{feature}`"),
            Self::Duplicate { feature } => write!(formatter, "duplicate host feature `{feature}`"),
        }
    }
}

impl std::error::Error for HostRequirementsError {}

/// Validates raw feature strings against the closed vocabulary and limits.
///
/// # Errors
///
/// Returns [`HostRequirementsError::LimitExceeded`] for more than
/// [`MAX_HOST_FEATURES`] entries, `Unknown` for an unknown or malformed
/// spelling, and `Duplicate` for a repeated entry.
pub fn validate_capabilities(names: &[&str]) -> Result<Vec<HostFeature>, HostRequirementsError> {
    if names.len() > MAX_HOST_FEATURES {
        return Err(HostRequirementsError::LimitExceeded {
            max: MAX_HOST_FEATURES,
        });
    }
    let mut features = Vec::with_capacity(names.len());
    let mut seen = BTreeSet::new();
    for name in names {
        let Some(feature) = HostFeature::parse(name) else {
            return Err(HostRequirementsError::Unknown {
                feature: (*name).to_owned(),
            });
        };
        if !seen.insert(feature) {
            return Err(HostRequirementsError::Duplicate {
                feature: (*name).to_owned(),
            });
        }
        features.push(feature);
    }
    Ok(features)
}

/// The set of host features a host publishes (`CapabilitySet`, `design/48
/// §4.9`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilitySet {
    features: BTreeSet<HostFeature>,
}

impl CapabilitySet {
    /// Builds a set from parsed features.
    #[must_use]
    pub fn new(features: impl IntoIterator<Item = HostFeature>) -> Self {
        Self {
            features: features.into_iter().collect(),
        }
    }

    /// Parses a closed list of names into a set.
    ///
    /// # Errors
    ///
    /// Returns the first unknown or duplicate name and the list limit.
    pub fn from_names(names: &[&str]) -> Result<Self, HostRequirementsError> {
        Ok(Self::new(validate_capabilities(names)?))
    }

    /// True when the host publishes `feature`.
    #[must_use]
    pub fn contains(&self, feature: HostFeature) -> bool {
        self.features.contains(&feature)
    }

    /// True when every feature of `requirements` is published.
    #[must_use]
    pub fn satisfies(&self, requirements: &HostRequirements) -> bool {
        requirements
            .features
            .iter()
            .all(|feature| self.features.contains(feature))
    }
}

/// A supported artifact architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Arch {
    /// 64-bit ARM (device and simulator builds).
    #[serde(rename = "arm64")]
    #[schemars(rename = "arm64")]
    Arm64,
    /// 64-bit x86 (Apple silicon Rosetta and desktop builds).
    #[serde(rename = "x86_64")]
    #[schemars(rename = "x86_64")]
    X86_64,
    /// WebAssembly; architecture-neutral for external T1/T2 plugins.
    #[serde(rename = "wasm32")]
    #[schemars(rename = "wasm32")]
    Wasm32,
}

/// Artifact/build metadata; `arch` is a constraint here, not a capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactMetadata {
    /// The architecture the artifact was built for.
    pub arch: Arch,
}

/// Permission subset relevant to capability filtering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CapabilityPermissions {
    /// External filesystem scope; a permission, never a host feature.
    pub filesystem: Filesystem,
}

/// The root document described by `contracts/schema/capabilities.schema.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CapabilityRequirements {
    /// Contract version; must equal [`HOST_REQUIREMENTS_SCHEMA`].
    #[schemars(range(min = 2, max = 2))]
    pub schema: u32,
    /// Exact host API level the plugin targets (equality, never a range).
    pub api_level: u32,
    /// Closed host feature list.
    pub host_requirements: HostRequirements,
    /// Permissions kept separate from host features.
    pub permissions: CapabilityPermissions,
    /// Artifact/build constraint (architecture).
    pub artifact: ArtifactMetadata,
}

impl CapabilityRequirements {
    /// Validates the semantic rules JSON Schema cannot state.
    ///
    /// # Errors
    ///
    /// Returns an error when the schema is not 2 or the feature list has
    /// duplicates or exceeds the limit.
    pub fn validate(&self) -> Result<(), HostRequirementsError> {
        if self.schema != HOST_REQUIREMENTS_SCHEMA {
            return Err(HostRequirementsError::Unknown {
                feature: format!("schema {}", self.schema),
            });
        }
        self.host_requirements.validate()
    }

    /// Exact `api_level` equality: no `host_api >= N` ranges.
    #[must_use]
    pub const fn accepts_host_api(&self, host_api: u32) -> bool {
        self.api_level == host_api
    }
}

/// Validates a JSON value against `contracts/schema/capabilities.schema.json`.
///
/// # Errors
///
/// Returns the schema or validation error as text.
pub fn validate_capability_requirements(
    root: &std::path::Path,
    value: &serde_json::Value,
) -> Result<(), String> {
    crate::schema::validate_instance(root, crate::schema::CAPABILITIES_SCHEMA_PATH, value)?;
    let parsed: CapabilityRequirements =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    parsed.validate().map_err(|error| error.to_string())
}
