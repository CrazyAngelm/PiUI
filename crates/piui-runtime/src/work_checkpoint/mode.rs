//! The permission mode of a transferred Nano work item. It is read only from
//! the manifest whose SHA-256 the signed handover commits to; a form field or
//! an unchecked receipt never decides it.

use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use super::CheckpointError;

/// Manifest format without a permission mode. Receivers treat it as read-only.
pub const LEGACY_MANIFEST_VERSION: u8 = 1;
/// Manifest format that names exactly one permission mode.
pub const MANIFEST_VERSION: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    ReadOnly,
    WorkspaceWrite,
    Native,
    FullAccess,
}

impl PermissionMode {
    /// The exact wire spelling used in the manifest and the Nano receipt.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::Native => "native",
            Self::FullAccess => "full-access",
        }
    }

    /// Exact, case-sensitive parse of the wire spelling.
    pub fn parse(text: &str) -> Option<Self> {
        [Self::ReadOnly, Self::Native, Self::FullAccess]
            .into_iter()
            .find(|mode| mode.as_str() == text)
    }
}

impl From<piui_contracts::native_work::Permission> for PermissionMode {
    fn from(value: piui_contracts::native_work::Permission) -> Self {
        use piui_contracts::native_work::Permission;
        match value {
            Permission::ReadOnly => Self::ReadOnly,
            Permission::WorkspaceWrite => Self::WorkspaceWrite,
            Permission::Native => Self::Native,
            Permission::FullAccess => Self::FullAccess,
        }
    }
}

/// Distinguishes an absent key from an explicit `null`.
fn present<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(Some)
}

/// Manifest format that adds one active Nano Fusion pair to version 2.
pub const FUSION_MANIFEST_VERSION: u8 = 3;
/// The only Fusion payload layout version 3 carries.
pub const FUSION_PROTOCOL: u8 = 1;

#[derive(Deserialize)]
struct Header {
    version: u8,
    #[serde(default, deserialize_with = "present", rename = "permissionMode")]
    permission_mode: Option<serde_json::Value>,
    // Parsed straight into its strict type so nested duplicate keys fail.
    #[serde(default, deserialize_with = "present_fusion")]
    fusion: Option<FusionHeader>,
    #[serde(default, rename = "nativeId")]
    native_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    native: Option<serde_json::Value>,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ObjectHeader {
    pub sha256: String,
    pub size: u64,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SidekickHeader {
    pub session_id: String,
    pub native_id: String,
    pub checkpoint: ObjectHeader,
    pub permission_mode: String,
}

/// Distinguishes an absent key from an explicit `null` for the sidekick.
fn required<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SidekickHeader>, D::Error> {
    Option::<SidekickHeader>::deserialize(deserializer)
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct FusionHeader {
    pub protocol: u8,
    pub journal: ObjectHeader,
    #[serde(deserialize_with = "required")]
    pub sidekick: Option<SidekickHeader>,
}

fn present_fusion<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<FusionHeader>, D::Error> {
    FusionHeader::deserialize(deserializer).map(Some)
}

/// What the signed manifest says before anything runs.
pub(crate) struct ManifestHeader {
    pub version: u8,
    pub permission_mode: PermissionMode,
    /// The lead session the signed manifest names; read for version 3 only.
    pub native_id: Option<String>,
    /// Present exactly for version 3, validated against the lead session.
    pub fusion: Option<FusionHeader>,
    pub native: Option<piui_contracts::native_work::Producer>,
}

/// The version and mode a manifest declares. Version 1 may not carry a mode
/// (it is read-only); versions 2 and 3 must carry exactly one valid mode, and
/// only version 3 carries the one `fusion` pair object.
pub(crate) fn parse_manifest(manifest: &[u8]) -> Result<ManifestHeader, CheckpointError> {
    let header: Header = serde_json::from_slice(manifest)?;
    if header.version == piui_contracts::native_work::MANIFEST_VERSION {
        let native: piui_contracts::native_work::Producer =
            serde_json::from_value(header.native.ok_or(CheckpointError::Invalid)?)?;
        let signed = header
            .permission_mode
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .and_then(piui_contracts::native_work::Permission::parse)
            .map(PermissionMode::from)
            .ok_or(CheckpointError::Invalid)?;
        if header.fusion.is_some() || !native.supports_layout() || header.native_id.is_none() {
            return Err(CheckpointError::Invalid);
        }
        return Ok(ManifestHeader {
            version: header.version,
            permission_mode: signed,
            native_id: header.native_id,
            fusion: None,
            native: Some(native),
        });
    }
    if header.native.is_some() {
        return Err(CheckpointError::Invalid);
    }
    let mode = |value: Option<serde_json::Value>| match value {
        Some(serde_json::Value::String(text)) => {
            PermissionMode::parse(&text).ok_or(CheckpointError::Invalid)
        }
        _ => Err(CheckpointError::Invalid),
    };
    match header.version {
        LEGACY_MANIFEST_VERSION if header.permission_mode.is_none() && header.fusion.is_none() => {
            Ok(ManifestHeader {
                version: LEGACY_MANIFEST_VERSION,
                permission_mode: PermissionMode::ReadOnly,
                native_id: None,
                fusion: None,
                native: None,
            })
        }
        MANIFEST_VERSION if header.fusion.is_none() => Ok(ManifestHeader {
            version: MANIFEST_VERSION,
            permission_mode: mode(header.permission_mode)?,
            native_id: None,
            fusion: None,
            native: None,
        }),
        FUSION_MANIFEST_VERSION => {
            let permission_mode = mode(header.permission_mode)?;
            let fusion = header.fusion.ok_or(CheckpointError::Invalid)?;
            let lead = header.native_id.ok_or(CheckpointError::Invalid)?;
            if fusion.protocol != FUSION_PROTOCOL
                || fusion.sidekick.as_ref().is_some_and(|sidekick| {
                    sidekick.native_id == lead
                        || PermissionMode::parse(&sidekick.permission_mode).is_none()
                })
            {
                return Err(CheckpointError::Invalid);
            }
            Ok(ManifestHeader {
                version: FUSION_MANIFEST_VERSION,
                permission_mode,
                native_id: Some(lead),
                fusion: Some(fusion),
                native: None,
            })
        }
        _ => Err(CheckpointError::Invalid),
    }
}

pub(crate) fn parse_header(manifest: &[u8]) -> Result<(u8, PermissionMode), CheckpointError> {
    parse_manifest(manifest).map(|header| (header.version, header.permission_mode))
}

/// The permission mode bound by `expected`, the manifest SHA-256 from the
/// authenticated handover. Fails unless `manifest` hashes to `expected`.
pub fn manifest_permission_mode(
    manifest: &[u8],
    expected: &[u8; 32],
) -> Result<PermissionMode, CheckpointError> {
    if <[u8; 32]>::from(Sha256::digest(manifest)) != *expected {
        return Err(CheckpointError::Invalid);
    }
    parse_header(manifest).map(|(_, mode)| mode)
}

/// Permission and provider layout committed by this handover, if native.
pub fn manifest_admission(
    manifest: &[u8],
    expected: &[u8; 32],
) -> Result<
    (
        PermissionMode,
        Option<piui_contracts::native_work::Producer>,
    ),
    CheckpointError,
> {
    if <[u8; 32]>::from(Sha256::digest(manifest)) != *expected {
        return Err(CheckpointError::Invalid);
    }
    let parsed = parse_manifest(manifest)?;
    Ok((parsed.permission_mode, parsed.native))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mode(value: serde_json::Value) -> Result<PermissionMode, CheckpointError> {
        parse_header(value.to_string().as_bytes()).map(|(_, mode)| mode)
    }

    #[test]
    fn v2_names_one_valid_mode() {
        for (text, expected) in [
            ("read-only", PermissionMode::ReadOnly),
            ("native", PermissionMode::Native),
            ("full-access", PermissionMode::FullAccess),
        ] {
            assert_eq!(
                mode(json!({"version": 2, "permissionMode": text})).unwrap(),
                expected
            );
            assert_eq!(expected.as_str(), text);
        }
        for bad in [
            json!({"version": 2}),
            json!({"version": 2, "permissionMode": null}),
            json!({"version": 2, "permissionMode": 1}),
            json!({"version": 2, "permissionMode": "Native"}),
            json!({"version": 2, "permissionMode": "workspace-write"}),
            json!({"version": 2, "permissionMode": ""}),
            json!({"version": 2, "permissionMode": ["native"]}),
        ] {
            assert!(mode(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn v1_is_read_only_and_cannot_smuggle_a_mode() {
        assert_eq!(
            mode(json!({"version": 1})).unwrap(),
            PermissionMode::ReadOnly
        );
        for smuggled in [json!("native"), json!("read-only"), json!(null)] {
            assert!(mode(json!({"version": 1, "permissionMode": smuggled})).is_err());
        }
    }

    #[test]
    fn unknown_versions_and_shapes_are_refused() {
        for bad in [
            json!({"version": 0}),
            json!({"version": 3}),
            json!({"version": 256}),
            json!({"version": "2", "permissionMode": "native"}),
            json!({}),
            json!([]),
        ] {
            assert!(mode(bad.clone()).is_err(), "{bad}");
        }
        assert!(
            parse_header(
                br#"{"version":2,"permissionMode":"native","permissionMode":"read-only"}"#
            )
            .is_err()
        );
    }

    fn pair(sidekick: serde_json::Value) -> serde_json::Value {
        json!({
            "version": 3, "permissionMode": "native", "nativeId": "lead-1",
            "fusion": {
                "protocol": 1,
                "journal": {"sha256": "a".repeat(64), "size": 7},
                "sidekick": sidekick,
            },
        })
    }

    fn side() -> serde_json::Value {
        json!({
            "sessionId": "side-session", "nativeId": "side-1", "permissionMode": "read-only",
            "checkpoint": {"sha256": "b".repeat(64), "size": 9},
        })
    }

    #[test]
    fn v3_names_one_mode_and_one_pair() {
        for sidekick in [side(), json!(null)] {
            let header = parse_manifest(pair(sidekick.clone()).to_string().as_bytes()).unwrap();
            assert_eq!(header.version, FUSION_MANIFEST_VERSION);
            assert_eq!(header.permission_mode, PermissionMode::Native);
            assert_eq!(header.native_id.as_deref(), Some("lead-1"));
            let fusion = header.fusion.unwrap();
            assert_eq!(fusion.journal.size, 7);
            assert_eq!(fusion.sidekick.is_some(), !sidekick.is_null());
        }
        // The v2 mode rules still apply to version 3.
        for mode in [
            json!(null),
            json!("Native"),
            json!("workspace-write"),
            json!(1),
        ] {
            let mut value = pair(side());
            value["permissionMode"] = mode;
            assert!(parse_manifest(value.to_string().as_bytes()).is_err());
        }
        let mut missing = pair(side());
        missing.as_object_mut().unwrap().remove("permissionMode");
        assert!(parse_manifest(missing.to_string().as_bytes()).is_err());
    }

    #[test]
    fn v3_refuses_unknown_missing_and_repeated_pair_fields() {
        let mut cases = Vec::new();
        let mut extra = pair(side());
        extra["fusion"]["unexpected"] = json!(true);
        cases.push(extra);
        let mut extra_side = pair(side());
        extra_side["fusion"]["sidekick"]["unexpected"] = json!(1);
        cases.push(extra_side);
        let mut extra_object = pair(side());
        extra_object["fusion"]["journal"]["path"] = json!("x");
        cases.push(extra_object);
        let mut protocol = pair(side());
        protocol["fusion"]["protocol"] = json!(2);
        cases.push(protocol);
        let mut absent = pair(side());
        absent["fusion"].as_object_mut().unwrap().remove("sidekick");
        cases.push(absent);
        let mut no_fusion = pair(side());
        no_fusion.as_object_mut().unwrap().remove("fusion");
        cases.push(no_fusion);
        let mut null_fusion = pair(side());
        null_fusion["fusion"] = json!(null);
        cases.push(null_fusion);
        let mut bad_mode = pair(side());
        bad_mode["fusion"]["sidekick"]["permissionMode"] = json!("root");
        cases.push(bad_mode);
        let mut same = pair(side());
        same["fusion"]["sidekick"]["nativeId"] = json!("lead-1");
        cases.push(same);
        let mut no_lead = pair(side());
        no_lead.as_object_mut().unwrap().remove("nativeId");
        cases.push(no_lead);
        for case in cases {
            assert!(
                parse_manifest(case.to_string().as_bytes()).is_err(),
                "{case}"
            );
        }
        // Repeated keys are not collapsed into the last one.
        let repeated = r#"{"version":3,"permissionMode":"native","nativeId":"lead-1","fusion":{"protocol":1,"protocol":1,"journal":{"sha256":"aa","size":1},"sidekick":null}}"#;
        assert!(parse_manifest(repeated.as_bytes()).is_err());
    }

    #[test]
    fn only_version_3_may_name_a_pair() {
        for version in [1, 2] {
            let mut value = pair(side());
            value["version"] = json!(version);
            if version == 1 {
                value.as_object_mut().unwrap().remove("permissionMode");
            }
            assert!(parse_manifest(value.to_string().as_bytes()).is_err());
        }
        assert!(
            parse_manifest(br#"{"version":2,"permissionMode":"native","fusion":null}"#).is_err()
        );
        assert!(parse_manifest(br#"{"version":4,"permissionMode":"native"}"#).is_err());
    }

    #[test]
    fn the_signed_digest_binds_the_mode() {
        let native = br#"{"version":2,"permissionMode":"native"}"#;
        let read_only = br#"{"version":2,"permissionMode":"read-only"}"#;
        let digest: [u8; 32] = Sha256::digest(native).into();
        assert_eq!(
            manifest_permission_mode(native, &digest).unwrap(),
            PermissionMode::Native
        );
        assert!(manifest_permission_mode(read_only, &digest).is_err());
    }
}
