//! Page analysis: the elements on a live page that a page object should offer, each with a
//! selector that finds it and a method name. Ported from Motus's `PageAnalysisEngine`.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use agito::selectors::{SelectorStrategy, css_string};
use agito::{ElementHandle, ErrorKind, Page};
use serde::Deserialize;
use tokio::time::{Instant, timeout_at};

use crate::fingerprint::Fingerprint;
use crate::infer::{first_unique, matches_once};
use crate::names::member_names;

const ANALYZE: &str = include_str!("../js/analyze.js");

/// The events that make an element with a listener for them interactive.
const INTERACTION_EVENTS: &[&str] = &[
    "click",
    "pointerdown",
    "pointerup",
    "mousedown",
    "mouseup",
    "keydown",
    "keyup",
    "change",
    "input",
    "submit",
    "touchstart",
];

/// What the analysis read from an element in the page. Attributes that are missing or blank
/// are `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageElement {
    /// The tag, in lower case.
    pub tag: String,
    /// The `type` attribute.
    #[serde(rename = "type")]
    pub input_type: Option<String>,
    /// The `id`.
    pub id: Option<String>,
    /// The `name` attribute.
    pub name: Option<String>,
    /// The `aria-label` attribute.
    pub aria_label: Option<String>,
    /// The `placeholder` attribute.
    pub placeholder: Option<String>,
    /// The text, whitespace collapsed, up to 50 characters.
    pub text: Option<String>,
    /// The `href` attribute.
    pub href: Option<String>,
    /// The `role` attribute.
    pub role: Option<String>,
    /// The `data-testid` attribute.
    pub test_id: Option<String>,
    /// Which `<form>` it is in, numbering the forms in document order from 0.
    pub form: Option<usize>,
    /// Its position among the elements found, from 0.
    #[serde(skip)]
    pub index: usize,
}

/// An element found on the page, ready to be written as a page-object method.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredElement {
    /// What the element is.
    pub element: PageElement,
    /// A selector that finds it and nothing else, or `None` when none could be found.
    pub selector: Option<String>,
    /// The method name for it: `email_input`, `sign_in_button`.
    pub member_name: String,
    /// What it looked like, for the selector manifest. Read for elements with a selector.
    pub fingerprint: Option<Fingerprint>,
}

/// How a page is analyzed.
#[derive(Debug, Clone)]
pub struct AnalysisOptions {
    /// Selector strategies to try first, by prefix (`data-testid`, `role`, `text`, `css`,
    /// `xpath`, or a plugin's), in this order; the others follow in their usual priority
    /// order. Names are matched ignoring case, and unknown ones are passed over.
    pub selector_priority: Vec<String>,
    /// Selectors longer than this are not used.
    pub max_selector_length: usize,
    /// How long the whole analysis may take. Elements not reached by then have no selector.
    pub timeout: Duration,
    /// Also find elements that script made interactive: shown with a pointer cursor or
    /// focusable through `tabindex`, with a click, key or input listener of their own.
    /// Listeners that a framework attaches higher up (React's delegation) are not seen.
    pub detect_event_listeners: bool,
    /// A CSS selector for the part of the page to analyze, such as `#login-form` or
    /// `.modal`. The whole page when `None`.
    pub scope: Option<String>,
}

impl Default for AnalysisOptions {
    fn default() -> Self {
        Self {
            selector_priority: Vec::new(),
            max_selector_length: 200,
            timeout: Duration::from_secs(60),
            detect_event_listeners: false,
            scope: None,
        }
    }
}

#[derive(Deserialize)]
struct Found {
    #[serde(flatten)]
    element: PageElement,
    candidate: bool,
}

/// The interactive elements in `page`'s main frame (inputs, buttons, selects, text areas,
/// links and `role=button` elements, in document order), each with a selector from the
/// context's strategies, a method name and a fingerprint.
///
/// Fails when the page cannot be read, or `options.scope` matches nothing.
pub async fn analyze_page(
    page: &Page,
    options: &AnalysisOptions,
) -> agito::Result<Vec<DiscoveredElement>> {
    let deadline = Instant::now() + options.timeout;
    let frame = page.main_frame();
    let found: Option<Vec<Found>> = frame
        .evaluate_with(
            ANALYZE,
            &serde_json::json!({
                "scope": options.scope,
                "listeners": options.detect_event_listeners,
            }),
        )
        .await?;
    let Some(found) = found else {
        let scope = options.scope.as_deref().unwrap_or_default();
        return Err(ErrorKind::InvalidArgument(format!(
            "No element matches the scope {scope:?}, so there is nothing to analyze."
        ))
        .into());
    };
    let handles = frame.query_all("window.__agito_codegen__ || []").await;
    let _ = frame
        .evaluate::<()>("delete window.__agito_codegen__")
        .await;
    let handles = handles?;
    if handles.len() != found.len() {
        return Err(ErrorKind::Other(
            "The page changed while it was being analyzed; try again once it has settled.".into(),
        )
        .into());
    }

    // Candidates count only with listeners of their own.
    let mut kept: Vec<(PageElement, ElementHandle)> = Vec::new();
    for (found, handle) in found.into_iter().zip(handles) {
        if found.candidate && !has_interaction_listener(&handle, deadline).await {
            continue;
        }
        kept.push((found.element, handle));
    }
    for (index, (element, _)) in kept.iter_mut().enumerate() {
        element.index = index;
    }

    let elements: Vec<PageElement> = kept.iter().map(|(e, _)| e.clone()).collect();
    let names = member_names(&elements);
    let strategies = reorder(
        page.context().selectors().by_priority(),
        &options.selector_priority,
    );
    let mut discovered = Vec::with_capacity(kept.len());
    for ((element, handle), member_name) in kept.into_iter().zip(names) {
        let selector = timeout_at(
            deadline,
            infer(page, &handle, &element, &strategies, options),
        )
        .await
        .ok()
        .flatten();
        let fingerprint = match &selector {
            Some(_) => timeout_at(deadline, Fingerprint::of(&handle))
                .await
                .ok()
                .flatten(),
            None => None,
        };
        discovered.push(DiscoveredElement {
            element,
            selector,
            member_name,
            fingerprint,
        });
    }
    Ok(discovered)
}

async fn has_interaction_listener(handle: &ElementHandle, deadline: Instant) -> bool {
    match timeout_at(deadline, handle.event_listener_types()).await {
        Ok(Ok(types)) => types
            .iter()
            .any(|t| INTERACTION_EVENTS.iter().any(|e| e.eq_ignore_ascii_case(t))),
        _ => false,
    }
}

/// The first unique selector, asking the strategies in order. Just before the `css`
/// strategy, whose selectors can follow the element's position, selectors from its
/// identifying attributes are tried.
async fn infer(
    page: &Page,
    handle: &ElementHandle,
    element: &PageElement,
    strategies: &[Arc<dyn SelectorStrategy>],
    options: &AnalysisOptions,
) -> Option<String> {
    let max = options.max_selector_length;
    for strategy in strategies {
        if strategy.name().eq_ignore_ascii_case("css") {
            for candidate in attribute_fallbacks(element) {
                if candidate.len() <= max && matches_once(page, &candidate).await {
                    return Some(candidate);
                }
            }
        }
        if let Some(selector) =
            first_unique(page, handle, std::slice::from_ref(strategy), max).await
        {
            return Some(selector);
        }
    }
    None
}

/// CSS selectors from the element's identifying attributes, most telling first.
fn attribute_fallbacks(element: &PageElement) -> Vec<String> {
    let mut out = Vec::new();
    let tag = element.tag.as_str();
    let input_type = element.input_type.as_deref();
    if let Some(name) = &element.name {
        if let ("input", Some(t)) = (tag, input_type) {
            out.push(format!(
                "css=input[type={}][name={}]",
                css_string(t),
                css_string(name)
            ));
        }
        out.push(format!("css=[name={}]", css_string(name)));
    }
    if let Some(placeholder) = &element.placeholder {
        out.push(format!("css=[placeholder={}]", css_string(placeholder)));
    }
    if let (Some(href), "a") = (&element.href, tag) {
        out.push(format!("css=a[href={}]", css_string(href)));
    }
    if let ("button" | "input", Some(t @ ("submit" | "reset"))) = (tag, input_type) {
        out.push(format!("css={tag}[type={}]", css_string(t)));
    }
    if let Some(label) = &element.aria_label {
        out.push(format!("css=[aria-label={}]", css_string(label)));
    }
    out
}

/// `strategies` with those named in `priority` first, in that order, then the rest in
/// their original order. Names match ignoring case; unknown ones are passed over.
pub(crate) fn reorder(
    strategies: Vec<Arc<dyn SelectorStrategy>>,
    priority: &[String],
) -> Vec<Arc<dyn SelectorStrategy>> {
    if priority.is_empty() {
        return strategies;
    }
    let mut placed = HashSet::new();
    let mut out = Vec::with_capacity(strategies.len());
    for name in priority {
        let name = name.to_ascii_lowercase();
        if let Some(s) = strategies
            .iter()
            .find(|s| s.name().eq_ignore_ascii_case(&name))
            && placed.insert(name)
        {
            out.push(s.clone());
        }
    }
    for s in strategies {
        if placed.insert(s.name().to_ascii_lowercase()) {
            out.push(s);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use agito::{ElementHandle, Frame};

    struct Named(&'static str);

    #[async_trait::async_trait]
    impl SelectorStrategy for Named {
        fn name(&self) -> &str {
            self.0
        }
        async fn resolve(&self, _: &str, _: &Frame, _: bool) -> agito::Result<Vec<ElementHandle>> {
            Ok(Vec::new())
        }
    }

    fn strategies() -> Vec<Arc<dyn SelectorStrategy>> {
        ["data-testid", "role", "text", "css", "xpath"]
            .into_iter()
            .map(|n| Arc::new(Named(n)) as Arc<dyn SelectorStrategy>)
            .collect()
    }

    fn names(strategies: &[Arc<dyn SelectorStrategy>]) -> Vec<&str> {
        strategies.iter().map(|s| s.name()).collect()
    }

    fn priority(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn no_priority_keeps_the_order() {
        assert_eq!(
            names(&reorder(strategies(), &[])),
            ["data-testid", "role", "text", "css", "xpath"]
        );
    }

    #[test]
    fn named_strategies_go_first() {
        assert_eq!(
            names(&reorder(strategies(), &priority(&["css", "text"]))),
            ["css", "text", "data-testid", "role", "xpath"]
        );
        assert_eq!(
            names(&reorder(strategies(), &priority(&["CSS", "Role", "css"]))),
            ["css", "role", "data-testid", "text", "xpath"]
        );
        assert_eq!(
            names(&reorder(strategies(), &priority(&["unknown", "xpath"]))),
            ["xpath", "data-testid", "role", "text", "css"]
        );
    }

    #[test]
    fn fallbacks_come_from_attributes() {
        let element = PageElement {
            tag: "input".into(),
            input_type: Some("submit".into()),
            name: Some("go".into()),
            placeholder: Some("Say \"hi\"".into()),
            aria_label: Some("Go".into()),
            ..Default::default()
        };
        assert_eq!(
            attribute_fallbacks(&element),
            [
                r#"css=input[type="submit"][name="go"]"#,
                r#"css=[name="go"]"#,
                r#"css=[placeholder="Say \"hi\""]"#,
                r#"css=input[type="submit"]"#,
                r#"css=[aria-label="Go"]"#,
            ]
        );
        let link = PageElement {
            tag: "a".into(),
            href: Some("/orders".into()),
            ..Default::default()
        };
        assert_eq!(attribute_fallbacks(&link), [r#"css=a[href="/orders"]"#]);
    }

    #[test]
    fn elements_read_from_the_page_script() {
        let found: Found = serde_json::from_value(serde_json::json!({
            "tag": "input", "type": "email", "id": null, "name": "email", "ariaLabel": null,
            "placeholder": null, "text": null, "href": null, "role": null, "testId": "mail",
            "form": 0, "candidate": false
        }))
        .unwrap();
        assert_eq!(found.element.input_type.as_deref(), Some("email"));
        assert_eq!(found.element.test_id.as_deref(), Some("mail"));
        assert_eq!(found.element.form, Some(0));
        assert!(!found.candidate);
    }
}
