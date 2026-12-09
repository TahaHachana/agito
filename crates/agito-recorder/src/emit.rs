//! Turns recorded actions into an `#[agito::test]` function. Ported from Motus's
//! `CodeEmitter`, which wrote C# for MSTest, NUnit or xUnit; agito writes Rust.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::action::{ActionKind, Button, RecordedAction};
use crate::fingerprint::Fingerprint;

/// How the test is written.
#[derive(Debug, Clone)]
pub struct EmitOptions {
    /// The test function's name.
    pub test_name: String,
    /// Wait between actions as long as the person did, for pages that need the time.
    pub preserve_timing: bool,
    /// With `preserve_timing`, pauses shorter than this (in milliseconds) are left out.
    pub min_delay_ms: u64,
}

impl Default for EmitOptions {
    fn default() -> Self {
        Self {
            test_name: "recorded_scenario".into(),
            preserve_timing: false,
            min_delay_ms: 250,
        }
    }
}

/// One locator in generated code, for the selector manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmittedLocator {
    /// The selector, as agito resolves it (`data-testid=save`, `css=#q`, `text=Sign in`).
    pub selector: String,
    /// The method the code calls with it: `locator`, `get_by_test_id` or `get_by_role`.
    pub locator_method: String,
    /// The 1-based line of the call in the generated source.
    pub line: usize,
    /// The URL of the page the element was recorded in.
    pub page_url: String,
    /// What the element looked like when it was recorded.
    pub fingerprint: Option<Fingerprint>,
}

/// Generated source, with the locators in it.
#[derive(Debug, Clone)]
pub struct EmitResult {
    /// The Rust source.
    pub source: String,
    /// Every locator call in the source, in order.
    pub locators: Vec<EmittedLocator>,
}

const INDENT: &str = "    ";

/// Writes `actions` as a test file holding one `#[agito::test]` function.
pub fn emit_test(actions: &[RecordedAction], options: &EmitOptions) -> EmitResult {
    let actions = coalesce(actions);
    let mut out = Source::default();
    out.line("//! Recorded with `agito record`.");
    out.line("");
    out.line("use agito::Page;");
    out.line("");
    out.line("#[agito::test]");
    out.line(&format!(
        "async fn {}(page: Page) -> agito::Result<()> {{",
        options.test_name
    ));
    emit_dialog_answers(&actions, &mut out);

    let mut previous: Option<&Step> = None;
    for step in &actions {
        if let Some(before) = previous
            && options.preserve_timing
        {
            let pause = step
                .action
                .action
                .timestamp
                .saturating_sub(before.action.action.timestamp);
            if pause >= options.min_delay_ms && pause > 0 {
                out.body(&format!(
                    "page.wait_for_timeout(std::time::Duration::from_millis({pause})).await;"
                ));
            }
        }
        emit_step(step, previous, &mut out);
        previous = Some(step);
    }

    out.body("Ok(())");
    out.line("}");
    EmitResult {
        source: out.text,
        locators: out.locators,
    }
}

/// An action as it will be written: a double click is one step, not two clicks.
struct Step {
    action: RecordedAction,
    double: bool,
}

/// Merges what the page reported as several actions into the one the person meant: the
/// keystrokes into one field become its last value, and a click followed by the second
/// click of a double click becomes a double click.
fn coalesce(actions: &[RecordedAction]) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    for recorded in actions {
        if let Some(last) = steps.last_mut()
            && last.action.selector.is_some()
            && last.action.selector == recorded.selector
        {
            match (&last.action.action.kind, &recorded.action.kind) {
                (ActionKind::Fill { .. }, ActionKind::Fill { .. }) => {
                    last.action = recorded.clone();
                    continue;
                }
                (
                    ActionKind::Click {
                        button: Button::Left,
                        click_count: 1,
                        modifiers: 0,
                    },
                    ActionKind::Click {
                        button: Button::Left,
                        click_count: 2,
                        modifiers: 0,
                    },
                ) if !last.double => {
                    last.double = true;
                    continue;
                }
                _ => {}
            }
        }
        steps.push(Step {
            action: recorded.clone(),
            double: false,
        });
    }
    steps
}

/// A dialog blocks the action that opened it, so its answer has to be set up before. One
/// handler answers every dialog, in the order they were recorded.
fn emit_dialog_answers(steps: &[Step], out: &mut Source) {
    let answers: Vec<String> = steps
        .iter()
        .filter_map(|s| match &s.action.action.kind {
            ActionKind::Dialog {
                accepted,
                prompt_text,
                ..
            } => Some(match (accepted, prompt_text) {
                (true, Some(text)) => format!("(true, Some({}))", literal(text)),
                (true, None) => "(true, None)".to_owned(),
                (false, _) => "(false, None)".to_owned(),
            }),
            _ => None,
        })
        .collect();
    if answers.is_empty() {
        return;
    }
    out.body("// The recording answered these dialogs, in this order: accept (with a prompt's");
    out.body("// answer) or dismiss.");
    out.body("let answers = std::sync::Mutex::new(std::collections::VecDeque::from([");
    for answer in answers {
        out.body(&format!("{INDENT}{answer},"));
    }
    out.body("]));");
    out.body("page.on_dialog(move |dialog| {");
    out.body(&format!(
        "{INDENT}let answer: Option<(bool, Option<&str>)> = answers.lock().unwrap().pop_front();"
    ));
    out.body(&format!("{INDENT}async move {{"));
    out.body(&format!("{INDENT}{INDENT}let _ = match answer {{"));
    out.body(&format!(
        "{INDENT}{INDENT}{INDENT}Some((true, text)) => dialog.accept(text).await,"
    ));
    out.body(&format!(
        "{INDENT}{INDENT}{INDENT}_ => dialog.dismiss().await,"
    ));
    out.body(&format!("{INDENT}{INDENT}}};"));
    out.body(&format!("{INDENT}}}"));
    out.body("});");
}

fn emit_step(step: &Step, previous: Option<&Step>, out: &mut Source) {
    let recorded = &step.action;
    let action = &recorded.action;
    let at = |what: &str| match action.point {
        Some((x, y)) => format!("{what} at ({x}, {y})"),
        None => what.to_owned(),
    };
    match &action.kind {
        ActionKind::Navigate { url } => {
            if caused_by(previous, action.timestamp) {
                out.body(&format!("// The page navigated to {url}"));
            } else {
                out.body(&format!("page.goto({}).await?;", literal(url)));
            }
        }
        ActionKind::Press { key, modifiers, .. } => {
            out.body(&format!(
                "page.keyboard().press({}).await?;",
                literal(&chord(key, *modifiers))
            ));
        }
        ActionKind::Scroll { delta_x, delta_y } => {
            if let Some((x, y)) = action.point {
                out.body(&format!(
                    "page.mouse().move_to({}, {}, 1).await?;",
                    float(x),
                    float(y)
                ));
            }
            out.body(&format!(
                "page.mouse().wheel({}, {}).await?;",
                float(*delta_x),
                float(*delta_y)
            ));
        }
        ActionKind::Dialog {
            dialog_type,
            accepted,
            ..
        } => {
            let answer = if *accepted { "accepted" } else { "dismissed" };
            out.body(&format!(
                "// A {dialog_type} dialog opened and was {answer} (see `answers` above)."
            ));
        }
        kind => {
            let Some(selector) = &recorded.selector else {
                let what = match kind {
                    ActionKind::Click { .. } => at("Click"),
                    ActionKind::Fill { value } => at(&format!("Fill {}", literal(value))),
                    ActionKind::Select { .. } => at("Select"),
                    ActionKind::Check { checked: true } => at("Check"),
                    ActionKind::Check { checked: false } => at("Uncheck"),
                    _ => at("File upload"),
                };
                out.body(&format!(
                    "// TODO: {what}: no selector found for the element."
                ));
                return;
            };
            let (method, locator) = locator_call("page", selector);
            let call = match kind {
                ActionKind::Click {
                    button,
                    click_count,
                    modifiers,
                } => click_call(step.double, *button, *click_count, *modifiers),
                ActionKind::Fill { value } => format!("fill({})", literal(value)),
                ActionKind::Select { values } => format!(
                    "select_option(&[{}])",
                    values
                        .iter()
                        .map(|v| literal(v))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                ActionKind::Check { checked: true } => "check()".to_owned(),
                ActionKind::Check { checked: false } => "uncheck()".to_owned(),
                _ => {
                    out.body("// TODO: choose the files to upload, then uncomment:");
                    out.locator(
                        &format!("// {locator}.set_input_files([\"path/to/file\"]).await?;"),
                        selector,
                        method,
                        recorded,
                    );
                    return;
                }
            };
            out.locator(
                &format!("{locator}.{call}.await?;"),
                selector,
                method,
                recorded,
            );
        }
    }
}

/// Whether a navigation followed from the action before it (a click on a link, Enter in a
/// form), rather than being typed in by the person. Only the latter is replayed with
/// `goto`.
fn caused_by(previous: Option<&Step>, timestamp: u64) -> bool {
    const WITHIN_MS: u64 = 5_000;
    let Some(previous) = previous else {
        return false;
    };
    let action = &previous.action.action;
    matches!(
        action.kind,
        ActionKind::Click { .. }
            | ActionKind::Press { .. }
            | ActionKind::Fill { .. }
            | ActionKind::Select { .. }
            | ActionKind::Check { .. }
            | ActionKind::Navigate { .. }
    ) && timestamp.saturating_sub(action.timestamp) <= WITHIN_MS
}

fn click_call(double: bool, button: Button, click_count: u32, modifiers: u32) -> String {
    if double {
        return "dblclick()".to_owned();
    }
    if button == Button::Left && click_count <= 1 && modifiers == 0 {
        return "click()".to_owned();
    }
    let mut fields = Vec::new();
    match button {
        Button::Left => {}
        Button::Middle => fields.push("button: agito::MouseButton::Middle".to_owned()),
        Button::Right => fields.push("button: agito::MouseButton::Right".to_owned()),
    }
    if click_count > 1 {
        fields.push(format!("click_count: Some({click_count})"));
    }
    if modifiers != 0 {
        fields.push(format!("modifiers: {modifiers}"));
    }
    format!(
        "click_with(agito::ClickOptions {{ {}, ..Default::default() }})",
        fields.join(", ")
    )
}

/// The code that finds the element on `page` (an expression for a [`agito::Page`]): the
/// idiomatic `get_by_*` call where there is one. Returns the method's name too.
pub(crate) fn locator_call(page: &str, selector: &str) -> (&'static str, String) {
    let (method, call) = locator_method_call(selector);
    (method, format!("{page}.{call}"))
}

/// The method call, without its receiver, that locates `selector`: `get_by_test_id("save")`
/// for `data-testid=save`, `get_by_role("button", Some("Save"))` for a role selector, and
/// `locator("...")` for the rest. Also returns the method's name.
pub(crate) fn locator_method_call(selector: &str) -> (&'static str, String) {
    if let Some(id) = selector.strip_prefix("data-testid=") {
        return ("get_by_test_id", format!("get_by_test_id({})", literal(id)));
    }
    if let Some(role) = selector.strip_prefix("role=") {
        let (role, name) = agito::selectors::parse_role_selector(role);
        let name = match name {
            Some(n) => format!("Some({})", literal(&n)),
            None => "None".to_owned(),
        };
        return (
            "get_by_role",
            format!("get_by_role({}, {name})", literal(&role)),
        );
    }
    ("locator", format!("locator({})", literal(selector)))
}

/// `Control+Shift+Tab` from a key and the modifier bitmask.
fn chord(key: &str, modifiers: u32) -> String {
    let mut parts = Vec::new();
    for (bit, name) in [(2, "Control"), (1, "Alt"), (4, "Meta"), (8, "Shift")] {
        if modifiers & bit != 0 && key != name {
            parts.push(name);
        }
    }
    parts.push(key);
    parts.join("+")
}

/// A Rust string literal.
pub(crate) fn literal(value: &str) -> String {
    format!("{value:?}")
}

/// An `f64` literal: `100.0`, never `100`.
fn float(value: f64) -> String {
    format!("{value:?}")
}

/// The generated file, line by line, with the locators it holds.
#[derive(Default)]
struct Source {
    text: String,
    lines: usize,
    locators: Vec<EmittedLocator>,
}

impl Source {
    fn line(&mut self, line: &str) {
        let _ = writeln!(self.text, "{line}");
        self.lines += 1;
    }

    fn body(&mut self, line: &str) {
        self.line(&format!("{INDENT}{line}"));
    }

    fn locator(&mut self, line: &str, selector: &str, method: &str, recorded: &RecordedAction) {
        self.body(line);
        self.locators.push(EmittedLocator {
            selector: selector.to_owned(),
            locator_method: method.to_owned(),
            line: self.lines,
            page_url: recorded.action.page_url.clone(),
            fingerprint: recorded.fingerprint.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Action;

    fn recorded(timestamp: u64, kind: ActionKind, selector: Option<&str>) -> RecordedAction {
        RecordedAction {
            action: Action {
                timestamp,
                page_url: "https://shop.test/".into(),
                point: Some((10.0, 20.0)),
                target_id: None,
                kind,
            },
            selector: selector.map(str::to_owned),
            fingerprint: None,
        }
    }

    fn click(count: u32) -> ActionKind {
        ActionKind::Click {
            button: Button::Left,
            click_count: count,
            modifiers: 0,
        }
    }

    #[test]
    fn writes_a_test_function() {
        let actions = vec![
            recorded(
                0,
                ActionKind::Navigate {
                    url: "https://shop.test/".into(),
                },
                None,
            ),
            recorded(
                1_000,
                ActionKind::Fill {
                    value: "lamp".into(),
                },
                Some("css=#q"),
            ),
            recorded(
                2_000,
                ActionKind::Press {
                    key: "Enter".into(),
                    code: "Enter".into(),
                    modifiers: 0,
                },
                None,
            ),
            recorded(
                2_300,
                ActionKind::Navigate {
                    url: "https://shop.test/search?q=lamp".into(),
                },
                None,
            ),
            recorded(3_000, click(1), Some("data-testid=product-lamp")),
            recorded(
                4_000,
                ActionKind::Select {
                    values: vec!["red".into()],
                },
                Some("role=combobox[name=\"Colour\"]"),
            ),
            recorded(
                5_000,
                ActionKind::Check { checked: false },
                Some("css=#gift"),
            ),
        ];
        let result = emit_test(&actions, &EmitOptions::default());
        let expected = r##"//! Recorded with `agito record`.

use agito::Page;

#[agito::test]
async fn recorded_scenario(page: Page) -> agito::Result<()> {
    page.goto("https://shop.test/").await?;
    page.locator("css=#q").fill("lamp").await?;
    page.keyboard().press("Enter").await?;
    // The page navigated to https://shop.test/search?q=lamp
    page.get_by_test_id("product-lamp").click().await?;
    page.get_by_role("combobox", Some("Colour")).select_option(&["red"]).await?;
    page.locator("css=#gift").uncheck().await?;
    Ok(())
}
"##;
        assert_eq!(result.source, expected);
        let lines: Vec<_> = result
            .locators
            .iter()
            .map(|l| (l.locator_method.as_str(), l.line))
            .collect();
        assert_eq!(
            lines,
            vec![
                ("locator", 8),
                ("get_by_test_id", 11),
                ("get_by_role", 12),
                ("locator", 13)
            ]
        );
        for locator in &result.locators {
            let line = result.source.lines().nth(locator.line - 1).unwrap();
            assert!(line.contains("page."), "{line}");
        }
    }

    #[test]
    fn merges_keystrokes_and_double_clicks() {
        let fill = |v: &str| ActionKind::Fill { value: v.into() };
        let actions = vec![
            recorded(0, fill("a"), Some("css=#q")),
            recorded(10, fill("ab"), Some("css=#q")),
            recorded(20, fill("x"), Some("css=#other")),
            recorded(30, click(1), Some("css=#row")),
            recorded(40, click(2), Some("css=#row")),
            recorded(50, click(1), Some("css=#row")),
        ];
        let source = emit_test(&actions, &EmitOptions::default()).source;
        assert!(source.contains(r#"page.locator("css=#q").fill("ab").await?;"#));
        assert!(!source.contains(r#"fill("a")"#));
        assert!(source.contains(r#"page.locator("css=#other").fill("x").await?;"#));
        assert!(source.contains(r#"page.locator("css=#row").dblclick().await?;"#));
        // The click after the double click is a click of its own.
        assert_eq!(source.matches(r#"locator("css=#row").click()"#).count(), 1);
    }

    #[test]
    fn writes_what_it_cannot_replay_as_comments() {
        let actions = vec![
            recorded(0, click(1), None),
            recorded(10, ActionKind::Upload, Some("css=#avatar")),
            recorded(
                20,
                ActionKind::Click {
                    button: Button::Right,
                    click_count: 1,
                    modifiers: 2,
                },
                Some("css=#menu"),
            ),
        ];
        let result = emit_test(&actions, &EmitOptions::default());
        assert!(
            result
                .source
                .contains("    // TODO: Click at (10, 20): no selector found for the element.\n")
        );
        assert!(result.source.contains(
            r#"    // page.locator("css=#avatar").set_input_files(["path/to/file"]).await?;"#
        ));
        assert!(result.source.contains(
            r#"page.locator("css=#menu").click_with(agito::ClickOptions { button: agito::MouseButton::Right, modifiers: 2, ..Default::default() }).await?;"#
        ));
    }

    #[test]
    fn sets_up_dialog_answers_before_the_actions() {
        let dialog = |accepted, text: Option<&str>| ActionKind::Dialog {
            dialog_type: "prompt".into(),
            accepted,
            prompt_text: text.map(str::to_owned),
        };
        let actions = vec![
            recorded(0, click(1), Some("css=#ask")),
            recorded(10, dialog(true, Some("42")), None),
            recorded(20, click(1), Some("css=#ask")),
            recorded(30, dialog(false, None), None),
        ];
        let source = emit_test(&actions, &EmitOptions::default()).source;
        let answers = source.find("(true, Some(\"42\")),").unwrap();
        let first_click = source.find(r#"locator("css=#ask").click()"#).unwrap();
        assert!(answers < first_click);
        assert!(source.contains("(false, None),"));
        assert!(source.contains("// A prompt dialog opened and was accepted"));
    }

    #[test]
    fn keeps_timing_and_modifiers_when_asked() {
        let actions = vec![
            recorded(
                0,
                ActionKind::Press {
                    key: "a".into(),
                    code: "KeyA".into(),
                    modifiers: 2,
                },
                None,
            ),
            recorded(
                100,
                ActionKind::Scroll {
                    delta_x: 0.0,
                    delta_y: 300.0,
                },
                None,
            ),
            recorded(1_100, click(1), Some("css=#b")),
        ];
        let options = EmitOptions {
            preserve_timing: true,
            ..Default::default()
        };
        let source = emit_test(&actions, &options).source;
        assert!(source.contains(r#"page.keyboard().press("Control+a").await?;"#));
        assert!(source.contains("page.mouse().move_to(10.0, 20.0, 1).await?;"));
        assert!(source.contains("page.mouse().wheel(0.0, 300.0).await?;"));
        // 100ms is under the threshold; 1000ms is not.
        assert_eq!(source.matches("wait_for_timeout").count(), 1);
        assert!(source.contains("from_millis(1000)"));
    }
}
