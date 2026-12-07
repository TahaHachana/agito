//! Selector manifests: a `*.selectors.json` file next to generated code, listing each
//! locator in it with its line and the fingerprint of the element it was made for.
//! `agito check-selectors` reads them to find and repair selectors that stopped matching.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::emit::EmittedLocator;
use crate::fingerprint::Fingerprint;

/// The manifest format's version, written into every manifest.
pub const MANIFEST_VERSION: u32 = 1;

/// The locators in one generated file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectorManifest {
    /// The format's version: [`MANIFEST_VERSION`].
    pub version: u32,
    /// One entry per locator call, in source order.
    pub entries: Vec<SelectorEntry>,
}

/// One locator call in generated code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectorEntry {
    /// The selector, as agito resolves it.
    pub selector: String,
    /// The method the code calls with it: `locator`, `get_by_test_id` or `get_by_role`.
    pub locator_method: String,
    /// The generated file.
    pub source_file: PathBuf,
    /// The 1-based line of the call.
    pub source_line: usize,
    /// The URL of the page the element was recorded in.
    pub page_url: String,
    /// What the element looked like, when it could be read.
    pub fingerprint: Option<Fingerprint>,
}

impl SelectorManifest {
    /// A manifest for the locators emitted into `source_file`.
    pub fn new(source_file: &Path, locators: &[EmittedLocator]) -> Self {
        Self {
            version: MANIFEST_VERSION,
            entries: locators
                .iter()
                .map(|l| SelectorEntry {
                    selector: l.selector.clone(),
                    locator_method: l.locator_method.clone(),
                    source_file: source_file.to_path_buf(),
                    source_line: l.line,
                    page_url: l.page_url.clone(),
                    fingerprint: l.fingerprint.clone(),
                })
                .collect(),
        }
    }

    /// Writes the manifest as pretty JSON, creating the directory if needed.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, json + "\n")
    }

    /// Reads a manifest.
    pub fn read(path: &Path) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        serde_json::from_str(&text)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

/// Where the manifest for a generated file goes: `tests/login.rs` →
/// `tests/login.selectors.json`.
pub fn manifest_path_for(generated: &Path) -> PathBuf {
    let stem = generated
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    generated.with_file_name(format!("{stem}.selectors.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_sits_next_to_the_source() {
        assert_eq!(
            manifest_path_for(Path::new("tests/login.rs")),
            PathBuf::from("tests/login.selectors.json")
        );
        assert_eq!(
            manifest_path_for(Path::new("login.rs")),
            PathBuf::from("login.selectors.json")
        );
    }

    #[test]
    fn round_trips_through_json() {
        let dir = std::env::temp_dir().join(format!("agito-manifest-{}", std::process::id()));
        let path = dir.join("nested/login.selectors.json");
        let manifest = SelectorManifest::new(
            Path::new("tests/login.rs"),
            &[EmittedLocator {
                selector: "css=#q".into(),
                locator_method: "locator".into(),
                line: 8,
                page_url: "https://shop.test/".into(),
                fingerprint: Some(Fingerprint::new(
                    "input",
                    [("id".to_owned(), "q".to_owned())].into(),
                    None,
                    "main > form",
                )),
            }],
        );
        manifest.write(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"sourceLine\": 8"), "{text}");
        assert!(text.contains("\"locatorMethod\": \"locator\""), "{text}");
        assert_eq!(SelectorManifest::read(&path).unwrap(), manifest);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
