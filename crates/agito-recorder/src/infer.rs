//! Selector inference: the best selector for an element that matches it and nothing else.
//!
//! The context's selector strategies are asked in priority order (`data-testid` first, CSS
//! last), and the first selector that matches exactly one element wins. A plugin's strategy
//! takes part like the built-in ones. Ported from Motus's `SelectorInferenceEngine`.

use std::sync::Arc;
use std::time::Duration;

use agito::selectors::SelectorStrategy;
use agito::{ElementHandle, Page};

/// Limits on inference.
#[derive(Debug, Clone)]
pub struct InferenceOptions {
    /// Selectors longer than this are not used.
    pub max_selector_length: usize,
    /// How long inference may take for one element before it gives up.
    pub timeout: Duration,
}

impl Default for InferenceOptions {
    fn default() -> Self {
        Self {
            max_selector_length: 200,
            timeout: Duration::from_secs(2),
        }
    }
}

/// A selector, from the highest-priority strategy that can make a unique one, that matches
/// `element` in `page`'s main frame. `None` when no strategy can, or time runs out.
pub async fn infer_selector(
    page: &Page,
    element: &ElementHandle,
    options: &InferenceOptions,
) -> Option<String> {
    let strategies = page.context().selectors().by_priority();
    tokio::time::timeout(
        options.timeout,
        first_unique(page, element, &strategies, options.max_selector_length),
    )
    .await
    .ok()
    .flatten()
}

/// The first selector, asking `strategies` in order, that is no longer than `max_length`
/// and matches `element` and nothing else in `page`. A strategy that fails is passed over.
pub(crate) async fn first_unique(
    page: &Page,
    element: &ElementHandle,
    strategies: &[Arc<dyn SelectorStrategy>],
    max_length: usize,
) -> Option<String> {
    for strategy in strategies {
        let Ok(Some(selector)) = strategy.generate(element).await else {
            continue;
        };
        if selector.len() <= max_length && matches_once(page, &selector).await {
            return Some(selector);
        }
    }
    None
}

/// Whether `selector` matches exactly one element in `page`, checked through a locator, the
/// way the generated code will use it.
pub(crate) async fn matches_once(page: &Page, selector: &str) -> bool {
    matches!(page.locator(selector).count().await, Ok(1))
}

/// The element an event was about: the one the injected script numbered `target_id`, or
/// failing that the one at `point`.
pub(crate) async fn find_element(
    page: &Page,
    target_id: Option<u64>,
    point: Option<(f64, f64)>,
) -> Option<ElementHandle> {
    let frame = page.main_frame();
    if let Some(id) = target_id {
        let found = frame
            .query_all(&format!(
                "[window.__agito_recorder_target__ && window.__agito_recorder_target__({id})].filter(Boolean)"
            ))
            .await;
        if let Ok(mut found) = found
            && let Some(element) = found.pop()
        {
            return Some(element);
        }
    }
    let (x, y) = point?;
    frame
        .query_all(&format!(
            "[document.elementFromPoint({x}, {y})].filter(Boolean)"
        ))
        .await
        .ok()?
        .pop()
}
