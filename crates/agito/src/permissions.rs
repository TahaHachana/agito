//! Permission names, as pages know them, mapped to the browser's permission types.

use agito_protocol::cdp::browser::PermissionType;

use crate::error::{Error, Result};

/// Permissions API names (`navigator.permissions.query({ name })`) and the type each grants.
const NAMES: &[(&str, PermissionType)] = &[
    ("geolocation", PermissionType::Geolocation),
    ("notifications", PermissionType::Notifications),
    ("camera", PermissionType::VideoCapture),
    ("microphone", PermissionType::AudioCapture),
    ("clipboard-read", PermissionType::ClipboardReadWrite),
    ("clipboard-write", PermissionType::ClipboardSanitizedWrite),
    ("midi", PermissionType::Midi),
    ("midi-sysex", PermissionType::MidiSysex),
    ("background-sync", PermissionType::BackgroundSync),
    (
        "periodic-background-sync",
        PermissionType::PeriodicBackgroundSync,
    ),
    ("payment-handler", PermissionType::PaymentHandler),
    ("storage-access", PermissionType::StorageAccess),
    ("persistent-storage", PermissionType::DurableStorage),
    ("local-fonts", PermissionType::LocalFonts),
    ("idle-detection", PermissionType::IdleDetection),
    ("screen-wake-lock", PermissionType::WakeLockScreen),
    ("system-wake-lock", PermissionType::WakeLockSystem),
    ("window-management", PermissionType::WindowManagement),
    ("keyboard-lock", PermissionType::KeyboardLock),
    ("pointer-lock", PermissionType::PointerLock),
    ("local-network-access", PermissionType::LocalNetworkAccess),
    ("nfc", PermissionType::Nfc),
    ("display-capture", PermissionType::DisplayCapture),
    ("speaker-selection", PermissionType::SpeakerSelection),
    ("accelerometer", PermissionType::Sensors),
    ("gyroscope", PermissionType::Sensors),
    ("magnetometer", PermissionType::Sensors),
    ("ambient-light-sensor", PermissionType::Sensors),
];

/// The permission type `name` grants: a Permissions API name, or Chrome's own name for the
/// type (`videoCapture`, `sensors`, ...).
fn permission_type(name: &str) -> Result<PermissionType> {
    if let Some((_, t)) = NAMES.iter().find(|(n, _)| *n == name) {
        return Ok(*t);
    }
    match serde_json::from_value(serde_json::Value::String(name.to_owned())) {
        Ok(PermissionType::UnrecognizedValue) | Err(_) => {
            let known: Vec<&str> = NAMES.iter().map(|(n, _)| *n).collect();
            Err(Error::invalid_argument(format!(
                "unknown permission `{name}`; known permissions are {}",
                known.join(", ")
            )))
        }
        Ok(t) => Ok(t),
    }
}

/// The permission types `names` grant, each once.
pub(crate) fn permission_types(names: &[impl AsRef<str>]) -> Result<Vec<PermissionType>> {
    let mut types = Vec::new();
    for name in names {
        let t = permission_type(name.as_ref())?;
        if !types.contains(&t) {
            types.push(t);
        }
    }
    Ok(types)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_api_names_map_to_the_browsers_types() {
        assert_eq!(
            permission_types(&["camera", "microphone", "gyroscope", "accelerometer"]).unwrap(),
            [
                PermissionType::VideoCapture,
                PermissionType::AudioCapture,
                PermissionType::Sensors
            ]
        );
    }

    #[test]
    fn chromes_own_names_are_accepted() {
        assert_eq!(
            permission_types(&["videoCapture", "clipboardReadWrite"]).unwrap(),
            [
                PermissionType::VideoCapture,
                PermissionType::ClipboardReadWrite
            ]
        );
    }

    #[test]
    fn an_unknown_name_is_refused_with_the_known_ones() {
        let error = permission_types(&["geolocation", "teleport"])
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown permission `teleport`"), "{error}");
        assert!(error.contains("geolocation, notifications"), "{error}");
    }
}
