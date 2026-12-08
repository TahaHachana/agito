//! Writes a page object: a struct over a [`Page`](agito::Page) with a [`Locator`](agito::Locator)
//! method per element and a method per form that fills it in and submits it. Ported from
//! Motus's `PomEmitter` and `FormGrouper`, which wrote a C# partial class.

use std::collections::HashSet;
use std::fmt::Write as _;

use crate::analysis::{DiscoveredElement, PageElement};
use crate::emit::{EmitResult, EmittedLocator, literal, locator_call};
use crate::names::unique;

/// How the page object is written.
#[derive(Debug, Clone)]
pub struct PageObjectOptions {
    /// The struct's name.
    pub struct_name: String,
    /// The URL of the page, which `goto` opens.
    pub page_url: String,
}

impl Default for PageObjectOptions {
    fn default() -> Self {
        Self {
            struct_name: "GeneratedPage".into(),
            page_url: String::new(),
        }
    }
}

/// Writes `elements` as a page object: a file holding one struct, which a test crate takes
/// in with `mod`. Elements without a selector are listed as `TODO` comments.
pub fn emit_page_object(elements: &[DiscoveredElement], options: &PageObjectOptions) -> EmitResult {
    let name = &options.struct_name;
    let url = &options.page_url;
    let located: Vec<&DiscoveredElement> =
        elements.iter().filter(|e| e.selector.is_some()).collect();
    let mut out = Lines::default();
    out.line(&format!("//! Generated with `agito codegen` from {url}."));
    out.line("//!");
    out.line("//! Add methods of your own in another `impl` block, so that generating the page");
    out.line("//! object again does not overwrite them.");
    out.line("");
    out.line("// A page object offers more than any one test uses.");
    out.line("#![allow(dead_code)]");
    out.line("");
    out.line(if located.is_empty() {
        "use agito::Page;"
    } else {
        "use agito::{Locator, Page};"
    });
    out.line("");
    out.line(&format!("/// The page at {url}."));
    out.line("#[derive(Clone)]");
    out.line(&format!("pub struct {name} {{"));
    out.line("    page: Page,");
    out.line("}");
    out.line("");
    out.line(&format!("impl {name} {{"));
    out.line("    /// The URL the page object was generated from.");
    out.line(&format!(
        "    pub const URL: &'static str = {};",
        literal(url)
    ));
    out.line("");
    out.line("    /// The page object over `page`.");
    out.line("    pub fn new(page: Page) -> Self {");
    out.line("        Self { page }");
    out.line("    }");
    out.line("");
    out.line("    /// Opens [`Self::URL`].");
    out.line("    pub async fn goto(&self) -> agito::Result<()> {");
    out.line("        self.page.goto(Self::URL).await?;");
    out.line("        Ok(())");
    out.line("    }");

    if !elements.is_empty() {
        out.line("");
        out.line("    // Locators");
    }
    for element in elements {
        let member = &element.member_name;
        let Some(selector) = &element.selector else {
            out.line("");
            out.line(&format!(
                "    // TODO: no unique selector was found for {member} ({}, element {}).",
                element.element.tag, element.element.index
            ));
            continue;
        };
        let (method, call) = locator_call("self.page", selector);
        out.line("");
        out.line(&format!("    pub fn {member}(&self) -> Locator {{"));
        out.line(&format!("        {call}"));
        out.locators.push(EmittedLocator {
            selector: selector.clone(),
            locator_method: method.to_owned(),
            line: out.count,
            page_url: url.clone(),
            fingerprint: element.fingerprint.clone(),
        });
        out.line("    }");
    }

    let forms = group_by_form(elements);
    if !forms.is_empty() {
        let mut taken: HashSet<String> = elements.iter().map(|e| e.member_name.clone()).collect();
        taken.extend(["new".to_owned(), "goto".to_owned()]);
        out.line("");
        out.line("    // Form actions");
        for form in forms {
            emit_form_action(&form, &mut taken, &mut out);
        }
    }
    out.line("}");
    EmitResult {
        source: out.text,
        locators: out.locators,
    }
}

/// The inputs of one form that can be typed into, and the button that submits it.
struct FormGroup<'a> {
    inputs: Vec<&'a DiscoveredElement>,
    submit: &'a DiscoveredElement,
}

/// The forms with something to type into and a button to submit them, in the order they
/// appear. Elements without a selector are left out.
fn group_by_form(elements: &[DiscoveredElement]) -> Vec<FormGroup<'_>> {
    type Group<'a> = (
        usize,
        Vec<&'a DiscoveredElement>,
        Option<&'a DiscoveredElement>,
    );
    let mut groups: Vec<Group> = Vec::new();
    for element in elements {
        let Some(form) = element.element.form else {
            continue;
        };
        if element.selector.is_none() {
            continue;
        }
        let at = match groups.iter().position(|(f, ..)| *f == form) {
            Some(at) => at,
            None => {
                groups.push((form, Vec::new(), None));
                groups.len() - 1
            }
        };
        let group = &mut groups[at];
        if is_fillable(&element.element) {
            group.1.push(element);
        } else if is_submit(&element.element) && group.2.is_none() {
            group.2 = Some(element);
        }
    }
    groups
        .into_iter()
        .filter_map(|(_, inputs, submit)| {
            (!inputs.is_empty())
                .then_some(())
                .and(submit)
                .map(|submit| FormGroup { inputs, submit })
        })
        .collect()
}

fn is_fillable(element: &PageElement) -> bool {
    match element.tag.as_str() {
        "textarea" => true,
        "input" => matches!(
            element
                .input_type
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref(),
            None | Some("text" | "email" | "password" | "search" | "tel" | "url" | "number")
        ),
        _ => false,
    }
}

fn is_submit(element: &PageElement) -> bool {
    let input_type = element.input_type.as_deref().map(str::to_ascii_lowercase);
    match (element.tag.as_str(), input_type.as_deref()) {
        ("button", _) => true,
        ("input", Some("submit" | "button" | "image")) => true,
        _ => element
            .role
            .as_deref()
            .is_some_and(|r| r.eq_ignore_ascii_case("button")),
    }
}

fn emit_form_action(form: &FormGroup, taken: &mut HashSet<String>, out: &mut Lines) {
    let button = &form.submit.member_name;
    let what = without_kind(button, "button");
    let method = unique(
        if what.starts_with("submit") {
            format!("{what}_form")
        } else {
            format!("submit_{what}_form")
        },
        taken,
    );
    let mut params = HashSet::new();
    let inputs: Vec<(&str, String)> = form
        .inputs
        .iter()
        .map(|input| {
            let member = input.member_name.as_str();
            let param = match without_kind(member, "input") {
                p if p != member => p,
                _ => without_kind(member, "element"),
            };
            let param = if KEYWORDS.contains(&param.as_str()) {
                format!("{param}_value")
            } else {
                param
            };
            (member, unique(param, &mut params))
        })
        .collect();
    let list = inputs
        .iter()
        .map(|(_, p)| format!("{p}: &str"))
        .collect::<Vec<_>>()
        .join(", ");
    out.line("");
    out.line(&format!(
        "    /// Fills in the form and submits it with `{button}`."
    ));
    out.line(&format!(
        "    pub async fn {method}(&self, {list}) -> agito::Result<()> {{"
    ));
    for (member, param) in &inputs {
        out.line(&format!("        self.{member}().fill({param}).await?;"));
    }
    out.line(&format!("        self.{button}().click().await"));
    out.line("    }");
}

/// A member name without its kind: `email` from `email_input`, `email_2` from
/// `email_input_2`. The name itself when it does not end with that kind.
fn without_kind(member: &str, kind: &str) -> String {
    let (name, number) = match member.rsplit_once('_') {
        Some((name, n)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
            (name, Some(n))
        }
        _ => (member, None),
    };
    match (
        name.strip_suffix(kind).and_then(|b| b.strip_suffix('_')),
        number,
    ) {
        (Some(base), None) if !base.is_empty() => base.to_owned(),
        (Some(base), Some(n)) if !base.is_empty() => format!("{base}_{n}"),
        _ => member.to_owned(),
    }
}

/// Words that cannot name a parameter.
const KEYWORDS: &[&str] = &[
    "as", "async", "await", "box", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod",
    "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true",
    "try", "type", "unsafe", "use", "where", "while", "yield", "abstract", "become", "do", "final",
    "macro", "override", "priv", "typeof", "unsized", "virtual",
];

/// The generated file, line by line, with the locators it holds.
#[derive(Default)]
struct Lines {
    text: String,
    count: usize,
    locators: Vec<EmittedLocator>,
}

impl Lines {
    fn line(&mut self, line: &str) {
        let _ = writeln!(self.text, "{line}");
        self.count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(
        member: &str,
        selector: Option<&str>,
        tag: &str,
        input_type: Option<&str>,
        form: Option<usize>,
    ) -> DiscoveredElement {
        DiscoveredElement {
            element: PageElement {
                tag: tag.into(),
                input_type: input_type.map(str::to_owned),
                form,
                ..Default::default()
            },
            selector: selector.map(str::to_owned),
            member_name: member.into(),
            fingerprint: None,
        }
    }

    fn login() -> Vec<DiscoveredElement> {
        vec![
            element(
                "email_input",
                Some("css=[name=\"email\"]"),
                "input",
                Some("email"),
                Some(0),
            ),
            element(
                "password_input",
                Some("css=#password"),
                "input",
                Some("password"),
                Some(0),
            ),
            element(
                "remember_checkbox",
                None,
                "input",
                Some("checkbox"),
                Some(0),
            ),
            element(
                "sign_in_button",
                Some("role=button[name=\"Sign in\"]"),
                "button",
                None,
                Some(0),
            ),
            element("help_link", Some("data-testid=help"), "a", None, None),
        ]
    }

    #[test]
    fn writes_a_page_object() {
        let result = emit_page_object(
            &login(),
            &PageObjectOptions {
                struct_name: "ShopLoginPage".into(),
                page_url: "https://shop.test/login".into(),
            },
        );
        let expected = r##"//! Generated with `agito codegen` from https://shop.test/login.
//!
//! Add methods of your own in another `impl` block, so that generating the page
//! object again does not overwrite them.

// A page object offers more than any one test uses.
#![allow(dead_code)]

use agito::{Locator, Page};

/// The page at https://shop.test/login.
#[derive(Clone)]
pub struct ShopLoginPage {
    page: Page,
}

impl ShopLoginPage {
    /// The URL the page object was generated from.
    pub const URL: &'static str = "https://shop.test/login";

    /// The page object over `page`.
    pub fn new(page: Page) -> Self {
        Self { page }
    }

    /// Opens [`Self::URL`].
    pub async fn goto(&self) -> agito::Result<()> {
        self.page.goto(Self::URL).await?;
        Ok(())
    }

    // Locators

    pub fn email_input(&self) -> Locator {
        self.page.locator("css=[name=\"email\"]")
    }

    pub fn password_input(&self) -> Locator {
        self.page.locator("css=#password")
    }

    // TODO: no unique selector was found for remember_checkbox (input, element 0).

    pub fn sign_in_button(&self) -> Locator {
        self.page.get_by_role("button", Some("Sign in"))
    }

    pub fn help_link(&self) -> Locator {
        self.page.get_by_test_id("help")
    }

    // Form actions

    /// Fills in the form and submits it with `sign_in_button`.
    pub async fn submit_sign_in_form(&self, email: &str, password: &str) -> agito::Result<()> {
        self.email_input().fill(email).await?;
        self.password_input().fill(password).await?;
        self.sign_in_button().click().await
    }
}
"##;
        assert_eq!(result.source, expected);
        let locators: Vec<_> = result
            .locators
            .iter()
            .map(|l| (l.locator_method.as_str(), l.line))
            .collect();
        assert_eq!(
            locators,
            [
                ("locator", 35),
                ("locator", 39),
                ("get_by_role", 45),
                ("get_by_test_id", 49)
            ]
        );
        for locator in &result.locators {
            let line = result.source.lines().nth(locator.line - 1).unwrap();
            assert!(line.starts_with("        self.page."), "{line}");
            assert_eq!(locator.page_url, "https://shop.test/login");
        }
    }

    #[test]
    fn an_empty_page_has_no_locator_import() {
        let source = emit_page_object(&[], &PageObjectOptions::default()).source;
        assert!(source.contains("use agito::Page;\n"), "{source}");
        assert!(source.contains("pub struct GeneratedPage {"), "{source}");
        assert!(!source.contains("// Locators"), "{source}");
        assert!(!source.contains("// Form actions"), "{source}");
    }

    #[test]
    fn a_form_needs_an_input_and_a_button() {
        let outside = vec![
            element("q_input", Some("css=#q"), "input", None, None),
            element("search_button", Some("css=#go"), "button", None, None),
        ];
        let source = emit_page_object(&outside, &PageObjectOptions::default()).source;
        assert!(!source.contains("// Form actions"), "{source}");
        let no_button = vec![
            element("q_input", Some("css=#q"), "input", None, Some(0)),
            element("size_dropdown", Some("css=#s"), "select", None, Some(0)),
        ];
        let source = emit_page_object(&no_button, &PageObjectOptions::default()).source;
        assert!(!source.contains("// Form actions"), "{source}");
    }

    #[test]
    fn form_methods_and_parameters_get_usable_names() {
        let elements = vec![
            element("type_input", Some("css=#t"), "input", None, Some(0)),
            element("notes_element", Some("css=#n"), "textarea", None, Some(0)),
            element("submit_button", Some("css=#s"), "button", None, Some(0)),
            element("q_input", Some("css=#q"), "input", Some("search"), Some(1)),
            element(
                "submit_button_2",
                Some("css=#s2"),
                "input",
                Some("submit"),
                Some(1),
            ),
        ];
        let source = emit_page_object(&elements, &PageObjectOptions::default()).source;
        assert!(
            source.contains(
                "pub async fn submit_form(&self, type_value: &str, notes: &str) -> agito::Result<()> {"
            ),
            "{source}"
        );
        assert!(
            source.contains("self.type_input().fill(type_value).await?;"),
            "{source}"
        );
        assert!(
            source.contains("pub async fn submit_2_form(&self, q: &str)"),
            "{source}"
        );
        assert_eq!(without_kind("email_input_2", "input"), "email_2");
        assert_eq!(without_kind("email_input", "input"), "email");
        assert_eq!(without_kind("input", "input"), "input");
        assert_eq!(without_kind("_input_3", "input"), "_input_3");
        assert_eq!(without_kind("sign_in_button", "input"), "sign_in_button");
    }

    #[test]
    fn literals_are_escaped() {
        let elements = vec![element(
            "name_input",
            Some(r#"css=[data-x="a\b"]"#),
            "input",
            None,
            None,
        )];
        let options = PageObjectOptions {
            struct_name: "P".into(),
            page_url: "https://x.test/?q=\"a\"".into(),
        };
        let source = emit_page_object(&elements, &options).source;
        assert!(
            source.contains(r#"self.page.locator("css=[data-x=\"a\\b\"]")"#),
            "{source}"
        );
        assert!(
            source.contains(r#"pub const URL: &'static str = "https://x.test/?q=\"a\"";"#),
            "{source}"
        );
    }
}
