//! What the recorder captures: one [`Action`] per thing the user did, and the
//! [`RecordedAction`] it becomes once the recorder has found a selector for its element.

use serde::{Deserialize, Serialize};

use crate::fingerprint::Fingerprint;

/// A mouse button, as the page reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    /// The primary button.
    #[default]
    Left,
    /// The wheel button.
    Middle,
    /// The secondary button.
    Right,
}

/// One thing the user did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Action {
    /// When it happened, in milliseconds since the Unix epoch.
    pub timestamp: u64,
    /// The URL of the page it happened in.
    pub page_url: String,
    /// Where, in viewport coordinates, when that is known.
    pub point: Option<(f64, f64)>,
    /// The page's number for the element it targeted, when there is one (see the injected
    /// script). Used to find the element again for selector inference.
    #[serde(skip)]
    pub target_id: Option<u64>,
    /// What it was.
    pub kind: ActionKind,
}

/// The kinds of [`Action`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActionKind {
    /// A press and release of a mouse button, close in time and place.
    Click {
        /// The button pressed.
        button: Button,
        /// 1 for a single click, 2 for the second click of a double click.
        click_count: u32,
        /// Modifier keys held, as a CDP bitmask (Alt=1, Control=2, Meta=4, Shift=8).
        modifiers: u32,
    },
    /// Text typed into a field, as the field's final value.
    Fill {
        /// The field's value once the user stopped typing.
        value: String,
    },
    /// A key that is not text, such as `Enter` or `Tab`.
    Press {
        /// The key, as `KeyboardEvent.key` names it.
        key: String,
        /// The physical key, as `KeyboardEvent.code` names it.
        code: String,
        /// Modifier keys held, as a CDP bitmask.
        modifiers: u32,
    },
    /// The page's main frame loaded a new document.
    Navigate {
        /// Where it went.
        url: String,
    },
    /// Options chosen in a `<select>`.
    Select {
        /// The values of the options now selected.
        values: Vec<String>,
    },
    /// A checkbox or radio button changed.
    Check {
        /// Whether it is now checked.
        checked: bool,
    },
    /// A file input asked for files. The recorder cannot see which files a person would
    /// pick, so the generated test leaves them to fill in.
    Upload,
    /// A JavaScript dialog was answered.
    Dialog {
        /// `alert`, `confirm`, `prompt` or `beforeunload`.
        dialog_type: String,
        /// Whether it was accepted.
        accepted: bool,
        /// What a prompt was answered with.
        prompt_text: Option<String>,
    },
    /// The mouse wheel turned.
    Scroll {
        /// The horizontal distance, summed over the burst of wheel events.
        delta_x: f64,
        /// The vertical distance, summed over the burst of wheel events.
        delta_y: f64,
    },
}

impl ActionKind {
    /// Whether the action is about an element, and so needs a selector.
    pub fn needs_selector(&self) -> bool {
        matches!(
            self,
            ActionKind::Click { .. }
                | ActionKind::Fill { .. }
                | ActionKind::Select { .. }
                | ActionKind::Check { .. }
                | ActionKind::Upload
        )
    }
}

/// An [`Action`] with the selector the recorder found for its element.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordedAction {
    /// What the user did.
    pub action: Action,
    /// A selector that matches the action's element and nothing else, or `None` when the
    /// action has no element or no strategy could make a unique selector for it.
    pub selector: Option<String>,
    /// What the element looked like when it was recorded.
    pub fingerprint: Option<Fingerprint>,
}

impl RecordedAction {
    /// An action that needs no selector, or for which none was found.
    pub fn without_selector(action: Action) -> Self {
        Self {
            action,
            selector: None,
            fingerprint: None,
        }
    }
}
