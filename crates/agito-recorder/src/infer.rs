//! Selector inference: the best selector for an element that matches it and nothing else.
//!
//! The context's selector strategies are asked in priority order (`data-testid` first, CSS
//! last), and the first selector that matches exactly one element wins. A plugin's strategy
//! takes part like the built-in ones. Ported from Motus's `SelectorInferenceEngine`.

use std::time::Duration;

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
    tokio::time::timeout(options.timeout, async {
        for strategy in page.context().selectors().by_priority() {
            let Ok(Some(selector)) = strategy.generate(element).await else {
                continue;
            };
            if selector.len() > options.max_selector_length {
                continue;
            }
            // Checked through a locator, the way the generated test will use it.
            if let Ok(1) = page.locator(&selector).count().await {
                return Some(selector);
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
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
