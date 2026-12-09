//! Repairs for a broken selector: find the element it was recorded for by its fingerprint,
//! then make new selectors for it. A port of Motus's `FingerprintScanner`,
//! `RepairSuggestionPipeline` and `SuggestionBuilder`.

use std::sync::Arc;

use agito::selectors::{SelectorStrategy, css_string};
use agito::{ElementHandle, Page};
use serde::Serialize;

use crate::emit::locator_method_call;
use crate::fingerprint::{DESCRIBE, Facts, Fingerprint};
use crate::infer::matches_once;

/// How many elements are compared with a fingerprint, at the most.
const MAX_CANDIDATES: usize = 500;
/// Longer selectors are not suggested.
const MAX_SELECTOR_LENGTH: usize = 200;

/// How sure a repair is that it found the element the selector was recorded for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// An element has the same fingerprint: the same tag, attributes, text and ancestors.
    /// Only these repairs are applied by `--fix`.
    High,
    /// The only element with the same tag and identifying attributes (all of them, or at
    /// least three).
    Medium,
    /// The only element with the same tag and ancestors.
    Low,
}

/// A replacement for a broken locator call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repair {
    /// The call to put in its place, without its receiver: `get_by_test_id("save")`.
    pub replacement: String,
    /// The method it calls: `locator`, `get_by_test_id` or `get_by_role`.
    pub locator_method: String,
    /// The selector, as a manifest records it: `data-testid=save`.
    pub selector: String,
    /// The selector strategy that made it, or `attribute` for one made from the element's
    /// attributes.
    pub strategy: String,
    /// How sure the repair is of the element.
    pub confidence: Confidence,
}

impl Repair {
    fn new(selector: String, strategy: &str, confidence: Confidence) -> Repair {
        let (method, replacement) = locator_method_call(&selector);
        Repair {
            replacement,
            locator_method: method.to_owned(),
            selector,
            strategy: strategy.to_owned(),
            confidence,
        }
    }
}

/// Repairs for a selector recorded for the element `fingerprint` describes, best first:
/// empty when no element on `page` fits it, or none can be given a selector of its own.
pub async fn find_repairs(page: &Page, fingerprint: &Fingerprint) -> Vec<Repair> {
    let Some((element, current, confidence)) = find_element(page, fingerprint).await else {
        return Vec::new();
    };
    suggest(page, &element, &current, confidence).await
}

/// The element that fits `fingerprint` best, with its fingerprint now. The elements that
/// share its most telling attribute are compared first, then every element with its tag.
async fn find_element(
    page: &Page,
    fingerprint: &Fingerprint,
) -> Option<(ElementHandle, Fingerprint, Confidence)> {
    let mut filters = vec![pre_filter(fingerprint)];
    if filters[0] != fingerprint.tag_name {
        filters.push(fingerprint.tag_name.clone());
    }
    for filter in filters {
        let list = format!(
            "Array.from(document.querySelectorAll({})).slice(0, {MAX_CANDIDATES})",
            js_string(&filter)
        );
        let script = format!(
            "(() => {{ const describe = {DESCRIBE}; return {list}.map(el => describe.call(el)); }})()"
        );
        let Ok(facts) = page.evaluate::<Vec<Facts>>(&script).await else {
            continue;
        };
        let candidates: Vec<Fingerprint> = facts.into_iter().map(Fingerprint::from_facts).collect();
        let Some((index, confidence)) = best_match(fingerprint, &candidates) else {
            continue;
        };
        let handles = page.main_frame().query_all(&list).await.ok()?;
        // The page may have changed between the two looks; check it is the same element.
        let element = handles.into_iter().nth(index)?;
        let current = Fingerprint::of(&element).await?;
        if current != candidates[index] {
            return None;
        }
        return Some((element, current, confidence));
    }
    None
}

/// A CSS selector for the elements worth comparing first: those sharing the fingerprint's
/// test id, id or name, or its tag.
pub(crate) fn pre_filter(fingerprint: &Fingerprint) -> String {
    let attributes = &fingerprint.key_attributes;
    if let Some(id) = attributes.get("data-testid") {
        format!("[data-testid={}]", css_string(id))
    } else if let Some(id) = attributes.get("id") {
        format!("[id={}]", css_string(id))
    } else if let Some(name) = attributes.get("name") {
        format!("{}[name={}]", fingerprint.tag_name, css_string(name))
    } else {
        fingerprint.tag_name.clone()
    }
}

/// The candidate that fits `expected`, and how well: one with the same hash; else the only
/// one with the same tag and all its identifying attributes, or at least three of them;
/// else the only one with the same tag and ancestors.
pub(crate) fn best_match(
    expected: &Fingerprint,
    candidates: &[Fingerprint],
) -> Option<(usize, Confidence)> {
    if let Some(i) = candidates.iter().position(|c| c.hash == expected.hash) {
        return Some((i, Confidence::High));
    }
    let same_tag = |c: &Fingerprint| c.tag_name == expected.tag_name;
    let attributes = |c: &Fingerprint| {
        let matching = expected
            .key_attributes
            .iter()
            .filter(|(k, v)| c.key_attributes.get(*k) == Some(*v))
            .count();
        (!expected.key_attributes.is_empty() && matching == expected.key_attributes.len())
            || matching >= 3
    };
    if let Some(i) = only(candidates, |c| same_tag(c) && attributes(c)) {
        return Some((i, Confidence::Medium));
    }
    only(candidates, |c| {
        same_tag(c) && c.ancestor_path == expected.ancestor_path
    })
    .map(|i| (i, Confidence::Low))
}

/// The index of the one candidate that `fits`, if exactly one does.
fn only(candidates: &[Fingerprint], fits: impl Fn(&Fingerprint) -> bool) -> Option<usize> {
    let mut found = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| fits(c))
        .map(|(i, _)| i);
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Selectors that match `element` and nothing else, from the context's strategies in
/// priority order; just before the `css` strategy, whose selectors can follow the
/// element's position, selectors from its attributes. When none of those is unique, the
/// first unique one of a few more made from its fingerprint.
async fn suggest(
    page: &Page,
    element: &ElementHandle,
    current: &Fingerprint,
    confidence: Confidence,
) -> Vec<Repair> {
    let mut out: Vec<Repair> = Vec::new();
    let add = |selector: String, strategy: &str, out: &mut Vec<Repair>| {
        if !out.iter().any(|r| r.selector == selector) {
            out.push(Repair::new(selector, strategy, confidence));
        }
    };
    let strategies: Vec<Arc<dyn SelectorStrategy>> = page
        .context()
        .selectors()
        .by_priority()
        .into_iter()
        .filter(|s| !s.name().starts_with('_') && s.name() != "backend-node-id")
        .collect();
    for strategy in &strategies {
        if strategy.name().eq_ignore_ascii_case("css") {
            for selector in attribute_selectors(current) {
                if unique(page, &selector).await {
                    add(selector, "attribute", &mut out);
                }
            }
        }
        let Ok(Some(selector)) = strategy.generate(element).await else {
            continue;
        };
        if unique(page, &selector).await {
            add(selector, strategy.name(), &mut out);
        }
    }
    if out.is_empty() {
        for selector in fallback_selectors(current) {
            if unique(page, &selector).await {
                add(selector, "attribute", &mut out);
                break;
            }
        }
    }
    out
}

async fn unique(page: &Page, selector: &str) -> bool {
    selector.len() <= MAX_SELECTOR_LENGTH && matches_once(page, selector).await
}

/// CSS selectors from an element's identifying attributes, most telling first.
fn attribute_selectors(f: &Fingerprint) -> Vec<String> {
    let tag = f.tag_name.as_str();
    let attributes = &f.key_attributes;
    let mut out = Vec::new();
    if let Some(name) = attributes.get("name") {
        if let (Some(t), "input") = (attributes.get("type"), tag) {
            out.push(format!(
                "css=input[type={}][name={}]",
                css_string(t),
                css_string(name)
            ));
        }
        out.push(format!("css={tag}[name={}]", css_string(name)));
    }
    if let (Some(href), "a") = (attributes.get("href"), tag) {
        out.push(format!("css=a[href={}]", css_string(href)));
    }
    if let Some(label) = attributes.get("aria-label") {
        out.push(format!("css=[aria-label={}]", css_string(label)));
    }
    out
}

/// Last resorts, from the fingerprint: its role and text, its text, its tag.
fn fallback_selectors(f: &Fingerprint) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(role) = f.key_attributes.get("role") {
        out.push(agito::selectors::role_selector(
            role,
            f.visible_text.as_deref(),
        ));
    }
    if let Some(text) = &f.visible_text {
        out.push(format!("text={text}"));
    }
    out.push(format!("css={}", f.tag_name));
    out
}

fn js_string(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn fingerprint(tag: &str, attributes: &[(&str, &str)], text: &str, path: &str) -> Fingerprint {
        Fingerprint::new(
            tag,
            attributes
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
            (!text.is_empty()).then(|| text.to_owned()),
            path,
        )
    }

    #[test]
    fn the_same_hash_is_a_sure_match() {
        let save = fingerprint("button", &[("id", "save")], "Save", "main > form");
        let candidates = [
            fingerprint("button", &[("id", "cancel")], "Cancel", "main > form"),
            save.clone(),
        ];
        assert_eq!(best_match(&save, &candidates), Some((1, Confidence::High)));
    }

    #[test]
    fn the_same_attributes_are_a_likely_match_when_only_one_has_them() {
        let save = fingerprint(
            "button",
            &[("id", "save"), ("type", "submit")],
            "Save",
            "main > form",
        );
        // The text changed.
        let renamed = fingerprint(
            "button",
            &[("id", "save"), ("type", "submit")],
            "Save changes",
            "main > form",
        );
        let other = fingerprint("button", &[("type", "submit")], "Go", "main > form");
        assert_eq!(
            best_match(&save, &[other.clone(), renamed.clone()]),
            Some((1, Confidence::Medium))
        );
        // Two elements with every attribute: neither is chosen on attributes, and both share
        // the ancestors, so neither on those.
        assert_eq!(best_match(&save, &[renamed.clone(), renamed]), None);
        // An element with no identifying attributes never matches on attributes.
        let bare = fingerprint("button", &[], "Save", "main");
        let moved = fingerprint("button", &[], "Save!", "main");
        assert_eq!(best_match(&bare, &[moved]), Some((0, Confidence::Low)));
    }

    #[test]
    fn three_shared_attributes_are_enough() {
        let field = fingerprint(
            "input",
            &[
                ("id", "q"),
                ("name", "q"),
                ("type", "search"),
                ("aria-label", "Search"),
            ],
            "",
            "header > form",
        );
        let changed = fingerprint(
            "input",
            &[
                ("id", "query"),
                ("name", "q"),
                ("type", "search"),
                ("aria-label", "Search"),
            ],
            "",
            "div > header > form",
        );
        assert_eq!(
            best_match(&field, &[changed]),
            Some((0, Confidence::Medium))
        );
    }

    #[test]
    fn the_same_ancestors_are_a_weak_match() {
        let save = fingerprint("button", &[("data-testid", "save")], "Save", "main > form");
        let restyled = fingerprint(
            "button",
            &[("data-testid", "submit")],
            "Submit",
            "main > form",
        );
        let elsewhere = fingerprint("button", &[], "Help", "header");
        assert_eq!(
            best_match(&save, &[elsewhere.clone(), restyled]),
            Some((1, Confidence::Low))
        );
        assert_eq!(best_match(&save, &[elsewhere]), None);
    }

    #[test]
    fn the_pre_filter_uses_the_most_telling_attribute() {
        let f = |attributes: &[(&str, &str)]| pre_filter(&fingerprint("input", attributes, "", ""));
        assert_eq!(
            f(&[("data-testid", "q"), ("id", "x")]),
            "[data-testid=\"q\"]"
        );
        assert_eq!(f(&[("id", "x"), ("name", "q")]), "[id=\"x\"]");
        assert_eq!(f(&[("name", "q")]), "input[name=\"q\"]");
        assert_eq!(f(&[("type", "text")]), "input");
    }

    #[test]
    fn repairs_are_written_as_calls() {
        let r = Repair::new("data-testid=save".into(), "data-testid", Confidence::High);
        assert_eq!(r.replacement, "get_by_test_id(\"save\")");
        assert_eq!(r.locator_method, "get_by_test_id");
        let r = Repair::new("css=[name=\"q\"]".into(), "attribute", Confidence::Low);
        assert_eq!(r.replacement, "locator(\"css=[name=\\\"q\\\"]\")");
    }
}
