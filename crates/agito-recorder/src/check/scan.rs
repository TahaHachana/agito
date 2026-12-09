//! Finding the locator calls in Rust sources: `page.locator("#q")`,
//! `self.page.get_by_role("button", Some("Save"))` and the other `get_by_*` methods, with
//! where each is, so it can be checked and rewritten. A port of Motus's `SelectorParser`,
//! which read C# with Roslyn; agito reads Rust with `syn`.

use std::ops::Range;
use std::path::{Path, PathBuf};

use agito::selectors;
use serde::Serialize;
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Expr, ExprMethodCall, Lit, Token};

/// The methods whose first argument is a selector or what a selector is made from. The
/// same names on [`Page`](agito::Page), [`Frame`](agito::Frame) and
/// [`Locator`](agito::Locator).
pub const LOCATOR_METHODS: &[&str] = &[
    "locator",
    "get_by_role",
    "get_by_text",
    "get_by_text_exact",
    "get_by_label",
    "get_by_placeholder",
    "get_by_title",
    "get_by_alt_text",
    "get_by_test_id",
];

/// Methods that narrow a search to part of the page: a call made on their result is scoped
/// to it, and cannot be checked against the whole page.
const SCOPING_METHODS: &[&str] = &[
    "first",
    "last",
    "nth",
    "filter_has_text",
    "filter_has_not_text",
    "filter_has",
    "filter_has_not",
    "frame_locator",
    "content_frame",
    "frame",
    "frames",
    "frame_by_url",
    "child_frames",
    "parent_frame",
];

/// A locator call found in a source file.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocatorCall {
    /// The method: `locator`, `get_by_role`, `get_by_test_id`, ...
    pub method: String,
    /// Its first argument: the selector for `locator`, the role for `get_by_role`, the text,
    /// label or test id for the others.
    pub value: String,
    /// The accessible name passed to `get_by_role`, when it is a string literal.
    pub name: Option<String>,
    /// The call as written, from the method's name to its closing parenthesis, whitespace
    /// collapsed: `get_by_role("button", Some("Save"))`.
    pub code: String,
    /// The file it is in.
    pub file: PathBuf,
    /// The 1-based line of the method's name.
    pub line: usize,
    /// The 1-based column of the method's name, in characters.
    pub column: usize,
    /// Why the call cannot be checked as written, if it cannot.
    pub unchecked: Option<String>,
    /// With `unchecked`: the call is checked without the argument that could not be read,
    /// which can only narrow what it matches. If it then matches nothing, it is broken.
    #[serde(skip)]
    pub check_without_name: bool,
    /// The bytes of the call in its file, from the method's name to its closing
    /// parenthesis: what a repair replaces.
    #[serde(skip)]
    pub span: Range<usize>,
    /// Those bytes, as they were when the file was read.
    #[serde(skip)]
    pub text: String,
}

impl LocatorCall {
    /// The selector the call resolves, as [`Page::locator`](agito::Page::locator) takes it.
    pub fn selector(&self) -> String {
        self.selector_with(self.name.as_deref())
    }

    /// The selector without `get_by_role`'s name: what the call matches at the most.
    pub(crate) fn broadest_selector(&self) -> String {
        self.selector_with(None)
    }

    fn selector_with(&self, name: Option<&str>) -> String {
        let v = self.value.as_str();
        match self.method.as_str() {
            "get_by_role" => selectors::role_selector(v, name),
            "get_by_text" => selectors::get_by_text(v, false),
            "get_by_text_exact" => selectors::get_by_text(v, true),
            "get_by_label" => selectors::get_by_label(v, false),
            "get_by_placeholder" => selectors::get_by_attribute("placeholder", v, false),
            "get_by_title" => selectors::get_by_attribute("title", v, false),
            "get_by_alt_text" => selectors::get_by_attribute("alt", v, false),
            "get_by_test_id" => selectors::test_id_selector(v),
            _ => v.to_owned(),
        }
    }

    /// The selector as a manifest records it: `data-testid=save` for
    /// `get_by_test_id("save")`, `role=button[name="Save"]` for `get_by_role`, the
    /// argument itself for `locator`.
    pub fn manifest_selector(&self) -> String {
        match self.method.as_str() {
            "get_by_test_id" => format!("data-testid={}", self.value),
            _ => self.selector(),
        }
    }
}

/// Something in a source that could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanWarning {
    /// The file.
    pub file: PathBuf,
    /// The 1-based line, or 0 for the whole file.
    pub line: usize,
    /// What was wrong.
    pub message: String,
}

/// The locator calls in some sources.
#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    /// The calls whose first argument is a string literal, in file and source order.
    pub calls: Vec<LocatorCall>,
    /// Calls that cannot be checked at all, and files that could not be read or parsed.
    pub warnings: Vec<ScanWarning>,
}

/// The locator calls in `source`, read from `file`.
pub fn scan_source(source: &str, file: &Path) -> ScanResult {
    let mut result = ScanResult::default();
    // syn skips a byte-order mark and a shebang line itself, which would shift every
    // offset after them; blanking them keeps the offsets those of `source`.
    let blanked;
    let mut text = source;
    if source.starts_with('\u{feff}') || source.starts_with("#!") {
        let mut owned = source.to_owned();
        if owned.starts_with('\u{feff}') {
            owned.replace_range(..3, "   ");
        }
        let rest = owned.trim_start();
        if rest.starts_with("#!") && !rest[2..].trim_start().starts_with('[') {
            let start = owned.len() - rest.len();
            let end = owned[start..].find('\n').map_or(owned.len(), |i| start + i);
            owned.replace_range(start..end, &" ".repeat(end - start));
        }
        blanked = owned;
        text = &blanked;
    }
    match syn::parse_str::<syn::File>(text) {
        Ok(parsed) => {
            let mut finder = Finder {
                source,
                file,
                result: &mut result,
            };
            finder.visit_file(&parsed);
            // A chain is visited from its last call back.
            result.calls.sort_by_key(|c| c.span.start);
        }
        Err(e) => result.warnings.push(ScanWarning {
            file: file.to_owned(),
            line: e.span().start().line,
            message: format!("could not parse the file: {e}"),
        }),
    }
    result
}

/// The locator calls in the `.rs` files at `paths`. A directory is searched recursively,
/// passing over `target` and hidden directories. Files are read in sorted order.
pub fn scan_paths(paths: &[PathBuf]) -> std::io::Result<ScanResult> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            collect_rust_files(path, &mut files)?;
        } else if path.exists() {
            files.push(path.clone());
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{} does not exist", path.display()),
            ));
        }
    }
    files.sort();
    files.dedup();
    let mut result = ScanResult::default();
    for file in files {
        match std::fs::read_to_string(&file) {
            Ok(source) => {
                let found = scan_source(&source, &file);
                result.calls.extend(found.calls);
                result.warnings.extend(found.warnings);
            }
            Err(e) => result.warnings.push(ScanWarning {
                file,
                line: 0,
                message: format!("could not read the file: {e}"),
            }),
        }
    }
    Ok(result)
}

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if path.is_dir() {
            if !name.starts_with('.') && name != "target" {
                collect_rust_files(&path, out)?;
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

struct Finder<'a> {
    source: &'a str,
    file: &'a Path,
    result: &'a mut ScanResult,
}

impl<'ast> Visit<'ast> for Finder<'_> {
    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        self.inspect(call);
        syn::visit::visit_expr_method_call(self, call);
    }

    // A macro's body is tokens to syn. Most that hold locator calls (assert!, format!,
    // tokio::join!) take expressions separated by commas, and some take statements.
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Ok(exprs) = mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated) {
            for expr in &exprs {
                self.visit_expr(expr);
            }
        } else if let Ok(stmts) = mac.parse_body_with(syn::Block::parse_within) {
            for stmt in &stmts {
                self.visit_stmt(stmt);
            }
        }
    }
}

impl Finder<'_> {
    fn inspect(&mut self, call: &ExprMethodCall) {
        let method = call.method.to_string();
        if !LOCATOR_METHODS.contains(&method.as_str()) || call.turbofish.is_some() {
            return;
        }
        let arity = if method == "get_by_role" { 2 } else { 1 };
        if call.args.len() != arity {
            // Not agito's method, whatever it is.
            return;
        }
        let start = call.method.span();
        let line = start.start().line;
        let span = start.byte_range().start..call.paren_token.span.close().byte_range().end;
        let Some(text) = self.source.get(span.clone()) else {
            return;
        };
        let Some(value) = string_literal(&call.args[0]) else {
            self.result.warnings.push(ScanWarning {
                file: self.file.to_owned(),
                line,
                message: format!(
                    "the first argument to `{method}` is not a string literal, so the call \
                     cannot be checked"
                ),
            });
            return;
        };

        let mut found = LocatorCall {
            method: method.clone(),
            value,
            name: None,
            code: collapse_whitespace(text),
            file: self.file.to_owned(),
            line,
            column: start.start().column + 1,
            unchecked: None,
            check_without_name: false,
            span: span.clone(),
            text: text.to_owned(),
        };
        if method == "get_by_role" {
            match role_name(&call.args[1]) {
                Some(name) => found.name = name,
                None => {
                    found.unchecked = Some(
                        "the name passed to `get_by_role` is not None or Some with a string \
                         literal"
                            .to_owned(),
                    );
                    found.check_without_name = true;
                }
            }
        }
        if let Some(scope) = scope_of(&call.receiver) {
            found.unchecked = Some(format!(
                "it is called on the result of `{scope}`, so it searches only part of the page"
            ));
            found.check_without_name = false;
        }
        self.result.calls.push(found);
    }
}

/// The value of a string literal, through parentheses and `&`.
fn string_literal(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Str(s) => Some(s.value()),
            _ => None,
        },
        Expr::Paren(p) => string_literal(&p.expr),
        Expr::Group(g) => string_literal(&g.expr),
        Expr::Reference(r) => string_literal(&r.expr),
        _ => None,
    }
}

/// `get_by_role`'s name: `Some(None)` for `None`, `Some(Some(name))` for `Some("name")`,
/// `None` when it is something else.
fn role_name(expr: &Expr) -> Option<Option<String>> {
    match expr {
        Expr::Path(p) if p.path.is_ident("None") => Some(None),
        Expr::Call(call) => {
            let Expr::Path(f) = call.func.as_ref() else {
                return None;
            };
            if !f.path.is_ident("Some") || call.args.len() != 1 {
                return None;
            }
            string_literal(&call.args[0]).map(Some)
        }
        Expr::Paren(p) => role_name(&p.expr),
        Expr::Group(g) => role_name(&g.expr),
        _ => None,
    }
}

/// The method in `receiver`'s chain that scopes a call made on it to part of the page.
fn scope_of(receiver: &Expr) -> Option<String> {
    let mut expr = receiver;
    loop {
        expr = match expr {
            Expr::MethodCall(call) => {
                let method = call.method.to_string();
                if LOCATOR_METHODS.contains(&method.as_str())
                    || SCOPING_METHODS.contains(&method.as_str())
                {
                    return Some(method);
                }
                &call.receiver
            }
            Expr::Try(e) => &e.expr,
            Expr::Await(e) => &e.base,
            Expr::Field(e) => &e.base,
            Expr::Paren(e) => &e.expr,
            Expr::Group(e) => &e.expr,
            Expr::Reference(e) => &e.expr,
            _ => return None,
        };
    }
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() && !out.ends_with('(') && !word.starts_with(')') {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(source: &str) -> ScanResult {
        scan_source(source, Path::new("tests/login.rs"))
    }

    fn codes(result: &ScanResult) -> Vec<&str> {
        result.calls.iter().map(|c| c.code.as_str()).collect()
    }

    #[test]
    fn finds_the_locator_calls() {
        let source = r##"
use agito::Page;

#[agito::test]
async fn signs_in(page: Page) -> agito::Result<()> {
    page.locator("#email").fill("a@b.c").await?;
    page.get_by_test_id("sign-in").click().await?;
    page.get_by_role("button", Some("Save")).click().await?;
    page.get_by_role("link", None).click().await?;
    page.get_by_text_exact("Done").wait_for().await?;
    Ok(())
}
"##;
        let result = scan(source);
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        assert_eq!(
            codes(&result),
            [
                "locator(\"#email\")",
                "get_by_test_id(\"sign-in\")",
                "get_by_role(\"button\", Some(\"Save\"))",
                "get_by_role(\"link\", None)",
                "get_by_text_exact(\"Done\")",
            ]
        );
        let first = &result.calls[0];
        assert_eq!((first.line, first.column), (6, 10));
        assert_eq!(&source[first.span.clone()], "locator(\"#email\")");
        assert_eq!(first.selector(), "#email");

        let test_id = &result.calls[1];
        assert_eq!(test_id.selector(), "[data-testid=\"sign-in\"]");
        assert_eq!(test_id.manifest_selector(), "data-testid=sign-in");

        let role = &result.calls[2];
        assert_eq!(role.name.as_deref(), Some("Save"));
        assert_eq!(role.selector(), "role=button[name=\"Save\"]");
        assert_eq!(role.manifest_selector(), "role=button[name=\"Save\"]");
        assert_eq!(role.broadest_selector(), "role=button");
        assert_eq!(result.calls[3].selector(), "role=link");
        assert_eq!(result.calls[4].selector(), "_text=\"Done\"s");
    }

    #[test]
    fn reads_page_objects_and_macros() {
        let source = r##"
impl LoginPage {
    pub fn email(&self) -> Locator {
        self.page.locator(r#"css=[name="email"]"#)
    }
}
fn check(page: &Page) {
    assert!(matches(page.locator("#a")), "{}", page.get_by_label("Name").count());
    let v = vec![page.get_by_title("Help")];
}
"##;
        let result = scan(source);
        assert_eq!(
            codes(&result),
            [
                "locator(r#\"css=[name=\"email\"]\"#)",
                "locator(\"#a\")",
                "get_by_label(\"Name\")",
                "get_by_title(\"Help\")",
            ]
        );
        assert_eq!(result.calls[0].value, "css=[name=\"email\"]");
    }

    #[test]
    fn warns_about_selectors_it_cannot_read() {
        let source = r##"
fn helper(page: &Page, selector: &str) {
    page.locator(selector);
    page.locator(&format!("#{}", 1));
    page.get_by_role("button", name);
    other.locator("a", 1);
    page.locator::<X>("a");
}
"##;
        let result = scan(source);
        assert_eq!(codes(&result), ["get_by_role(\"button\", name)"]);
        let role = &result.calls[0];
        assert!(role.unchecked.is_some());
        assert!(role.check_without_name);
        let lines: Vec<usize> = result.warnings.iter().map(|w| w.line).collect();
        assert_eq!(lines, [3, 4]);
        assert!(result.warnings[0].message.contains("`locator`"));
    }

    #[test]
    fn calls_on_a_narrower_locator_are_not_checked() {
        let source = r##"
async fn f(page: &Page) -> agito::Result<()> {
    page.locator("form").locator("button")?.click().await?;
    page.locator("li").first().get_by_test_id("x")?;
    page.frame_locator("iframe").locator("a");
    page.main_frame().locator("#ok");
    Ok(())
}
"##;
        let result = scan(source);
        let unchecked: Vec<(&str, bool)> = result
            .calls
            .iter()
            .map(|c| (c.code.as_str(), c.unchecked.is_some()))
            .collect();
        assert_eq!(
            unchecked,
            [
                ("locator(\"form\")", false),
                ("locator(\"button\")", true),
                ("locator(\"li\")", false),
                ("get_by_test_id(\"x\")", true),
                ("locator(\"a\")", true),
                ("locator(\"#ok\")", false),
            ]
        );
        assert!(
            result.calls[1]
                .unchecked
                .as_deref()
                .unwrap()
                .contains("`locator`")
        );
        assert!(!result.calls[1].check_without_name);
    }

    #[test]
    fn offsets_count_bytes_from_the_start_of_the_file() {
        let source = "\u{feff}// é ü\nfn f() { page.locator(\"#ü\"); }\n";
        let result = scan(source);
        let call = &result.calls[0];
        assert_eq!(&source[call.span.clone()], "locator(\"#ü\")");
        assert_eq!(call.line, 2);

        let shebang = "#!/usr/bin/env run-cargo-script\nfn f() { page.locator(\"#a\"); }\n";
        let result = scan(shebang);
        assert_eq!(&shebang[result.calls[0].span.clone()], "locator(\"#a\")");
    }

    #[test]
    fn a_file_that_does_not_parse_is_a_warning() {
        let result = scan("fn f( {");
        assert!(result.calls.is_empty());
        assert_eq!(result.warnings.len(), 1);
        assert!(result.warnings[0].message.starts_with("could not parse"));
    }
}
