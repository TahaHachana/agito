//! Turns the injected script's raw DOM events into [`Action`]s: pairs mouse presses into
//! clicks, collapses keystrokes into fills, and gathers wheel bursts into scrolls.
//!
//! The state machine keeps no clock and no timers of its own. Every call takes the current
//! time, and [`InputStateMachine::next_deadline`] says when a debounce runs out, so the
//! recorder sleeps until then and calls [`InputStateMachine::expire`]. Ported from Motus's
//! `InputStateMachine`.

use serde::Deserialize;

use crate::action::{Action, ActionKind, Button};

/// Debounce windows and click thresholds.
#[derive(Debug, Clone)]
pub struct CaptureOptions {
    /// Input events this close together (in milliseconds) collapse into one fill.
    pub fill_debounce_ms: u64,
    /// Scroll reports this close together collapse into one scroll.
    pub scroll_debounce_ms: u64,
    /// The longest press, in milliseconds, that still counts as a click.
    pub click_time_threshold_ms: u64,
    /// How far, in pixels, the mouse may move between press and release in a click.
    pub click_distance_threshold: f64,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            fill_debounce_ms: 600,
            scroll_debounce_ms: 150,
            click_time_threshold_ms: 300,
            click_distance_threshold: 10.0,
        }
    }
}

/// One event, as the injected script reports it. Each type fills in its own fields, named
/// as in `js/recorder.js`.
#[allow(missing_docs)]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DomEvent {
    /// `mousedown`, `mouseup`, `input`, `keydown`, `change`, `scroll` or `blur`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The page's `Date.now()`.
    pub timestamp: f64,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub button: Option<Button>,
    pub click_count: Option<u32>,
    pub modifiers: Option<u32>,
    pub key: Option<String>,
    pub code: Option<String>,
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub selected_values: Option<Vec<String>>,
    pub tag_name: Option<String>,
    pub input_type: Option<String>,
    pub scroll_x: Option<f64>,
    pub scroll_y: Option<f64>,
    pub mouse_x: Option<f64>,
    pub mouse_y: Option<f64>,
    pub target_id: Option<u64>,
    pub page_url: Option<String>,
}

const ALT: u32 = 1;
const CONTROL: u32 = 2;
const META: u32 = 4;

fn point(x: Option<f64>, y: Option<f64>) -> Option<(f64, f64)> {
    Some((x?, y?))
}

struct PendingFill {
    started: u64,
    page_url: String,
    point: Option<(f64, f64)>,
    target_id: Option<u64>,
    value: String,
    deadline: u64,
}

struct PendingScroll {
    started: u64,
    page_url: String,
    point: Option<(f64, f64)>,
    delta_x: f64,
    delta_y: f64,
    deadline: u64,
}

/// Groups raw events into actions. See the module docs.
pub struct InputStateMachine {
    options: CaptureOptions,
    mouse_down: Option<(DomEvent, u64)>,
    fill: Option<PendingFill>,
    scroll: Option<PendingScroll>,
    last_page_url: String,
}

impl InputStateMachine {
    /// A state machine with nothing pending.
    pub fn new(options: CaptureOptions) -> Self {
        Self {
            options,
            mouse_down: None,
            fill: None,
            scroll: None,
            last_page_url: String::new(),
        }
    }

    /// Takes in one event that arrived at `now` (milliseconds since the epoch), and returns
    /// the actions it completes, oldest first.
    pub fn process(&mut self, event: DomEvent, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some(url) = &event.page_url {
            self.last_page_url = url.clone();
        }
        match event.kind.as_str() {
            "mousedown" => self.mouse_down = Some((event, now)),
            "mouseup" => self.mouse_up(&event, now, &mut out),
            "input" => self.input(event, now, &mut out),
            "keydown" => self.key_down(&event, now, &mut out),
            "blur" => self.flush_fill(&mut out),
            "change" => self.change(event, now, &mut out),
            "scroll" => self.scroll(&event, now),
            _ => {}
        }
        out
    }

    /// When the earliest pending debounce runs out, if any is pending.
    pub fn next_deadline(&self) -> Option<u64> {
        let fill = self.fill.as_ref().map(|f| f.deadline);
        let scroll = self.scroll.as_ref().map(|s| s.deadline);
        match (fill, scroll) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Completes the fills and scrolls whose debounce ran out by `now`.
    pub fn expire(&mut self, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        if self.fill.as_ref().is_some_and(|f| f.deadline <= now) {
            self.flush_fill(&mut out);
        }
        if self.scroll.as_ref().is_some_and(|s| s.deadline <= now) {
            self.flush_scroll(&mut out);
        }
        out
    }

    /// Completes everything pending, as when recording stops. A press with no release yet
    /// is dropped.
    pub fn flush(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        self.flush_fill(&mut out);
        self.flush_scroll(&mut out);
        self.mouse_down = None;
        out
    }

    fn mouse_up(&mut self, event: &DomEvent, now: u64, out: &mut Vec<Action>) {
        let Some((down, at)) = self.mouse_down.take() else {
            return;
        };
        if now.saturating_sub(at) > self.options.click_time_threshold_ms {
            return;
        }
        let dx = event.x.unwrap_or(0.0) - down.x.unwrap_or(0.0);
        let dy = event.y.unwrap_or(0.0) - down.y.unwrap_or(0.0);
        if (dx * dx + dy * dy).sqrt() > self.options.click_distance_threshold {
            return;
        }
        // A click elsewhere ends the typing before it.
        self.flush_fill(out);
        out.push(Action {
            timestamp: at,
            page_url: self.last_page_url.clone(),
            point: point(down.x, down.y),
            target_id: down.target_id,
            kind: ActionKind::Click {
                button: down.button.unwrap_or_default(),
                click_count: down.click_count.unwrap_or(1).max(1),
                modifiers: down.modifiers.unwrap_or(0),
            },
        });
    }

    fn input(&mut self, event: DomEvent, now: u64, out: &mut Vec<Action>) {
        let deadline = now + self.options.fill_debounce_ms;
        let value = event.value.unwrap_or_default();
        // Typing into a different field ends the fill of the one before.
        if let Some(fill) = &mut self.fill
            && fill.target_id == event.target_id
        {
            fill.value = value;
            fill.deadline = deadline;
            return;
        }
        self.flush_fill(out);
        self.fill = Some(PendingFill {
            started: now,
            page_url: self.last_page_url.clone(),
            point: point(event.x, event.y),
            target_id: event.target_id,
            value,
            deadline,
        });
    }

    fn key_down(&mut self, event: &DomEvent, now: u64, out: &mut Vec<Action>) {
        let key = event.key.as_deref().unwrap_or_default();
        let modifiers = event.modifiers.unwrap_or(0);
        // Shift only changes the character; Control, Alt and Meta make a shortcut.
        if is_printable(key) && modifiers & (ALT | CONTROL | META) == 0 {
            // The character arrives as an input event; without a field to type into, it
            // does nothing worth replaying.
            return;
        }
        // Keys the replay keyboard cannot press, such as "Dead", "Process" and "Unidentified"
        // from an IME or a non-US layout, are left out: a recorded press of one would fail on
        // replay, and the text they help compose still arrives through the fill.
        if !agito::input::is_known_key(key) {
            return;
        }
        // Modifiers pressed alone say nothing yet; they show up in the next action's
        // modifiers.
        if matches!(key, "Shift" | "Control" | "Alt" | "Meta") {
            return;
        }
        self.flush_fill(out);
        out.push(Action {
            timestamp: now,
            page_url: self.last_page_url.clone(),
            point: point(event.x, event.y),
            target_id: None,
            kind: ActionKind::Press {
                key: key.to_owned(),
                code: event.code.clone().unwrap_or_default(),
                modifiers,
            },
        });
    }

    fn change(&mut self, event: DomEvent, now: u64, out: &mut Vec<Action>) {
        let tag = event.tag_name.as_deref().unwrap_or_default();
        let input_type = event
            .input_type
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let kind = if tag.eq_ignore_ascii_case("select") {
            ActionKind::Select {
                values: event.selected_values.unwrap_or_default(),
            }
        } else if input_type == "checkbox" || input_type == "radio" {
            ActionKind::Check {
                checked: event.checked.unwrap_or(false),
            }
        } else {
            return;
        };
        self.flush_fill(out);
        out.push(Action {
            timestamp: now,
            page_url: self.last_page_url.clone(),
            point: point(event.x, event.y),
            target_id: event.target_id,
            kind,
        });
    }

    fn scroll(&mut self, event: &DomEvent, now: u64) {
        let deadline = now + self.options.scroll_debounce_ms;
        let scroll = self.scroll.get_or_insert_with(|| PendingScroll {
            started: now,
            page_url: String::new(),
            point: point(event.mouse_x, event.mouse_y),
            delta_x: 0.0,
            delta_y: 0.0,
            deadline,
        });
        scroll.page_url = self.last_page_url.clone();
        scroll.delta_x += event.scroll_x.unwrap_or(0.0);
        scroll.delta_y += event.scroll_y.unwrap_or(0.0);
        scroll.deadline = deadline;
    }

    fn flush_fill(&mut self, out: &mut Vec<Action>) {
        let Some(fill) = self.fill.take() else {
            return;
        };
        out.push(Action {
            timestamp: fill.started,
            page_url: fill.page_url,
            point: fill.point,
            target_id: fill.target_id,
            kind: ActionKind::Fill { value: fill.value },
        });
    }

    fn flush_scroll(&mut self, out: &mut Vec<Action>) {
        let Some(scroll) = self.scroll.take() else {
            return;
        };
        out.push(Action {
            timestamp: scroll.started,
            page_url: scroll.page_url,
            point: scroll.point,
            target_id: None,
            kind: ActionKind::Scroll {
                delta_x: scroll.delta_x,
                delta_y: scroll.delta_y,
            },
        });
    }
}

/// A key that types a character: one character, and not a control character.
fn is_printable(key: &str) -> bool {
    let mut chars = key.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(json: serde_json::Value) -> DomEvent {
        serde_json::from_value(json).unwrap()
    }

    fn machine() -> InputStateMachine {
        InputStateMachine::new(CaptureOptions::default())
    }

    fn down(x: f64, target: u64) -> DomEvent {
        event(serde_json::json!({
            "type": "mousedown", "x": x, "y": 10.0, "button": "left", "clickCount": 1,
            "modifiers": 0, "targetId": target, "pageUrl": "https://shop.test/"
        }))
    }

    fn up(x: f64) -> DomEvent {
        event(serde_json::json!({ "type": "mouseup", "x": x, "y": 10.0 }))
    }

    fn input(value: &str, target: u64) -> DomEvent {
        event(serde_json::json!({ "type": "input", "value": value, "targetId": target }))
    }

    fn key(key: &str, modifiers: u32) -> DomEvent {
        event(
            serde_json::json!({ "type": "keydown", "key": key, "code": key, "modifiers": modifiers }),
        )
    }

    #[test]
    fn a_quick_press_and_release_is_a_click() {
        let mut m = machine();
        assert!(m.process(down(5.0, 7), 1_000).is_empty());
        let actions = m.process(up(8.0), 1_100);
        assert_eq!(actions.len(), 1);
        let click = &actions[0];
        assert_eq!(click.timestamp, 1_000);
        assert_eq!(click.page_url, "https://shop.test/");
        assert_eq!(click.point, Some((5.0, 10.0)));
        assert_eq!(click.target_id, Some(7));
        assert!(matches!(
            click.kind,
            ActionKind::Click { click_count: 1, .. }
        ));
    }

    #[test]
    fn a_slow_press_or_a_drag_is_not_a_click() {
        let mut m = machine();
        m.process(down(5.0, 1), 1_000);
        assert!(m.process(up(5.0), 1_400).is_empty());
        m.process(down(5.0, 1), 2_000);
        assert!(m.process(up(50.0), 2_050).is_empty());
        // A release with no press before it is ignored.
        assert!(m.process(up(5.0), 3_000).is_empty());
    }

    #[test]
    fn typing_becomes_one_fill_once_it_pauses() {
        let mut m = machine();
        m.process(input("l", 3), 1_000);
        m.process(input("la", 3), 1_100);
        m.process(input("lam", 3), 1_200);
        assert_eq!(m.next_deadline(), Some(1_800));
        assert!(m.expire(1_799).is_empty());
        let actions = m.expire(1_800);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].timestamp, 1_000);
        assert_eq!(actions[0].target_id, Some(3));
        assert_eq!(
            actions[0].kind,
            ActionKind::Fill {
                value: "lam".into()
            }
        );
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn typing_ends_with_blur_another_field_or_a_key() {
        let mut m = machine();
        m.process(input("a", 1), 0);
        let blurred = m.process(event(serde_json::json!({ "type": "blur" })), 10);
        assert_eq!(blurred.len(), 1);

        m.process(input("a", 1), 20);
        let switched = m.process(input("b", 2), 30);
        assert_eq!(switched.len(), 1);
        assert_eq!(switched[0].target_id, Some(1));

        let entered = m.process(key("Enter", 0), 40);
        assert_eq!(entered.len(), 2);
        assert_eq!(entered[0].kind, ActionKind::Fill { value: "b".into() });
        assert!(matches!(&entered[1].kind, ActionKind::Press { key, .. } if key == "Enter"));
    }

    #[test]
    fn keys_that_type_or_cannot_be_replayed_are_left_out() {
        let mut m = machine();
        assert!(m.process(key("a", 0), 0).is_empty());
        assert!(m.process(key("A", 8), 0).is_empty());
        assert!(m.process(key("Dead", 0), 0).is_empty());
        assert!(m.process(key("Shift", 8), 0).is_empty());
        let shortcut = m.process(key("a", 2), 0);
        assert!(matches!(
            &shortcut[0].kind,
            ActionKind::Press { key, modifiers: 2, .. } if key == "a"
        ));
    }

    #[test]
    fn changes_become_selections_and_checks() {
        let mut m = machine();
        let select = m.process(
            event(serde_json::json!({
                "type": "change", "tagName": "SELECT", "selectedValues": ["red", "blue"], "targetId": 4
            })),
            0,
        );
        assert_eq!(
            select[0].kind,
            ActionKind::Select {
                values: vec!["red".into(), "blue".into()]
            }
        );
        let check = m.process(
            event(serde_json::json!({
                "type": "change", "tagName": "INPUT", "inputType": "checkbox", "checked": true
            })),
            0,
        );
        assert_eq!(check[0].kind, ActionKind::Check { checked: true });
        // A text field's change follows its input events, which already made the fill.
        let text = m.process(
            event(serde_json::json!({ "type": "change", "tagName": "INPUT", "inputType": "text" })),
            0,
        );
        assert!(text.is_empty());
    }

    #[test]
    fn wheel_bursts_add_up_into_one_scroll() {
        let mut m = machine();
        let wheel = |dy: f64| {
            event(serde_json::json!({
                "type": "scroll", "scrollX": 0.0, "scrollY": dy, "mouseX": 100.0, "mouseY": 200.0
            }))
        };
        m.process(wheel(100.0), 0);
        m.process(wheel(50.0), 100);
        assert_eq!(m.next_deadline(), Some(250));
        let actions = m.expire(250);
        assert_eq!(actions[0].point, Some((100.0, 200.0)));
        assert_eq!(
            actions[0].kind,
            ActionKind::Scroll {
                delta_x: 0.0,
                delta_y: 150.0
            }
        );
    }

    #[test]
    fn flush_completes_what_is_pending() {
        let mut m = machine();
        m.process(input("x", 1), 0);
        m.process(down(1.0, 1), 10);
        let actions = m.flush();
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0].kind, ActionKind::Fill { .. }));
        // The press was dropped with the flush.
        assert!(m.process(up(1.0), 20).is_empty());
    }
}
