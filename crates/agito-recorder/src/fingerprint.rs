//! DOM fingerprints: what an element looked like when a selector was recorded for it, so a
//! selector that later stops matching can be traced back to the element it meant.

use std::collections::BTreeMap;

use agito::ElementHandle;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const DESCRIBE: &str = include_str!("../js/fingerprint.js");

/// What an element looked like when it was recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprint {
    /// The element's tag, in lower case.
    pub tag_name: String,
    /// The identifying attributes it had: `id`, `name`, `role`, `data-testid`,
    /// `aria-label`, `type` and `href`.
    pub key_attributes: BTreeMap<String, String>,
    /// Its text, whitespace collapsed, up to 100 characters.
    pub visible_text: Option<String>,
    /// The tags of up to three ancestors, outermost first: `main > form > div`.
    pub ancestor_path: String,
    /// A SHA-256 of the above, in lower-case hex, to compare fingerprints at a glance.
    pub hash: String,
}

/// What `js/fingerprint.js` reads from an element.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Facts {
    tag_name: String,
    key_attributes: BTreeMap<String, String>,
    visible_text: Option<String>,
    ancestor_path: String,
}

impl Fingerprint {
    /// Builds a fingerprint from its parts, computing the hash.
    pub fn new(
        tag_name: impl Into<String>,
        key_attributes: BTreeMap<String, String>,
        visible_text: Option<String>,
        ancestor_path: impl Into<String>,
    ) -> Self {
        let tag_name = tag_name.into();
        let ancestor_path = ancestor_path.into();
        let hash = hash(
            &tag_name,
            &key_attributes,
            visible_text.as_deref(),
            &ancestor_path,
        );
        Self {
            tag_name,
            key_attributes,
            visible_text,
            ancestor_path,
            hash,
        }
    }

    /// The fingerprint of `element`, or `None` when it cannot be read (the element is gone,
    /// or is not an element).
    pub async fn of(element: &ElementHandle) -> Option<Fingerprint> {
        let facts: Facts = element.evaluate(DESCRIBE, &[]).await.ok()?;
        Some(Fingerprint::from_facts(facts))
    }

    pub(crate) fn from_facts(facts: Facts) -> Fingerprint {
        Fingerprint::new(
            facts.tag_name,
            facts.key_attributes,
            facts.visible_text,
            facts.ancestor_path,
        )
    }
}

/// `tag|k=v;k=v;|text|ancestors`, attributes sorted by name, hashed with SHA-256. The same
/// recipe as Motus, so the two tools agree on a fingerprint's hash.
fn hash(
    tag_name: &str,
    key_attributes: &BTreeMap<String, String>,
    visible_text: Option<&str>,
    ancestor_path: &str,
) -> String {
    let mut text = format!("{tag_name}|");
    for (k, v) in key_attributes {
        text.push_str(&format!("{k}={v};"));
    }
    text.push('|');
    text.push_str(visible_text.unwrap_or_default());
    text.push('|');
    text.push_str(ancestor_path);
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_follows_motus_recipe() {
        let attributes = BTreeMap::from([
            ("type".to_owned(), "submit".to_owned()),
            ("id".to_owned(), "save".to_owned()),
        ]);
        let f = Fingerprint::new("button", attributes, Some("Save".into()), "main > form");
        // sha256("button|id=save;type=submit;|Save|main > form")
        assert_eq!(
            f.hash,
            "80965de37fd1c76da1439781ea071d65eacf6869ee8badbcfe2ee65cdb824524"
        );
        let other = Fingerprint::new(
            "button",
            BTreeMap::new(),
            Some("Save".into()),
            "main > form",
        );
        assert_ne!(f.hash, other.hash);
    }
}
