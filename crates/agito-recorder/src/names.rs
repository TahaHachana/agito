//! Names for generated code: a method per element, and a struct per page. Ported from Motus's
//! `MemberNameDeriver` and `PageClassNameDeriver`, writing Rust's snake_case methods rather
//! than C#'s PascalCase properties.

use std::collections::HashSet;

use crate::analysis::PageElement;

/// A method name for each element, in order: `email_input`, `sign_in_button`. Names repeat
/// with `_2`, `_3` and on appended.
pub(crate) fn member_names(elements: &[PageElement]) -> Vec<String> {
    let mut used = HashSet::new();
    elements
        .iter()
        .map(|element| {
            let name = format!("{}_{}", base_name(element), type_suffix(element));
            unique(name, &mut used)
        })
        .collect()
}

/// `name`, or `name_2`, `name_3` and on if it is taken; then marked taken.
pub(crate) fn unique(name: String, used: &mut HashSet<String>) -> String {
    let mut candidate = name.clone();
    let mut n = 1;
    while used.contains(&candidate) {
        n += 1;
        candidate = format!("{name}_{n}");
    }
    used.insert(candidate.clone());
    candidate
}

/// What the element is called: its id, else its name, label, placeholder or text, else its
/// position.
pub(crate) fn base_name(element: &PageElement) -> String {
    [
        element.id.as_deref(),
        element.name.as_deref(),
        element.aria_label.as_deref(),
        element.placeholder.as_deref(),
        element.text.as_deref().map(|t| truncate_words(t, 30)),
    ]
    .into_iter()
    .flatten()
    .map(snake_case)
    .find(|name| !name.is_empty())
    .unwrap_or_else(|| format!("element{}", element.index))
}

/// What kind of element it is, as the name's last word.
pub(crate) fn type_suffix(element: &PageElement) -> &'static str {
    let input_type = element.input_type.as_deref().map(str::to_ascii_lowercase);
    match (element.tag.as_str(), input_type.as_deref()) {
        ("select", _) => "dropdown",
        ("a", _) => "link",
        ("button", _) => "button",
        ("input", Some("checkbox")) => "checkbox",
        ("input", Some("radio")) => "radio",
        ("input", Some("submit" | "button" | "reset" | "image")) => "button",
        ("input", _) => "input",
        _ if element
            .role
            .as_deref()
            .is_some_and(|r| r.eq_ignore_ascii_case("button")) =>
        {
            "button"
        }
        _ => "element",
    }
}

/// `user_name` from `user-name`, `userName` or `User Name`. Only ASCII letters and digits
/// make it in; anything else separates words. A leading digit gets an underscore before it,
/// to make an identifier. Empty when nothing is left.
pub(crate) fn snake_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for word in words(input) {
        if !out.is_empty() {
            out.push('_');
        }
        out.push_str(&word.to_ascii_lowercase());
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// A struct name for the page at `url`: its host (without `www`) and path, in PascalCase,
/// then `Page`. `https://example.com/login` is `ExampleComLoginPage`; a `file:` URL is named
/// for its file alone, `file:///work/login.html` as `LoginPage`. A URL with neither, such as
/// `about:blank` or a `data:` URL, gives `UnknownPage`.
pub fn page_struct_name(url: &str) -> String {
    let Ok(url) = url::Url::parse(url) else {
        return "UnknownPage".into();
    };
    let mut parts: Vec<String> = Vec::new();
    if url.scheme() == "file" {
        if let Some(file) = url.path_segments().and_then(|mut s| s.next_back()) {
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            parts.push(decode(stem));
        }
    } else if let Some(host) = url.host_str() {
        parts.extend(
            host.split('.')
                .filter(|p| !p.eq_ignore_ascii_case("www"))
                .map(str::to_owned),
        );
        parts.extend(url.path_segments().into_iter().flatten().map(decode));
    }
    let mut name: String = parts.iter().map(|p| pascal_case(p)).collect();
    if name.is_empty() {
        return "UnknownPage".into();
    }
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, '_');
    }
    name.push_str("Page");
    name
}

/// The file a page object struct is written to: `ShopTestLoginPage` goes in
/// `shop_test_login_page.rs`.
pub fn page_object_file_name(struct_name: &str) -> String {
    format!("{}.rs", snake_case(struct_name).trim_start_matches('_'))
}

/// Words in PascalCase, the case of each word's other letters kept: `sign-in` is `SignIn`,
/// `myApp` is `MyApp`.
fn pascal_case(input: &str) -> String {
    input
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            let first = chars.next().expect("words are not empty");
            first.to_ascii_uppercase().to_string() + chars.as_str()
        })
        .collect()
}

/// The words of `input`: runs of ASCII letters and digits, split again where camelCase
/// starts a word (`userName`, `HTMLParser`).
fn words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    for run in input
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|r| !r.is_empty())
    {
        let chars: Vec<char> = run.chars().collect();
        let mut word = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let starts_word = i > 0
                && c.is_ascii_uppercase()
                && (chars[i - 1].is_ascii_lowercase()
                    || chars[i - 1].is_ascii_digit()
                    || chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase())
                        && chars[i - 1].is_ascii_uppercase());
            if starts_word && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            word.push(c);
        }
        words.push(word);
    }
    words
}

/// The text up to `max` characters, cut at the last space before that when there is one.
fn truncate_words(text: &str, max: usize) -> &str {
    let text = text.trim();
    let Some((cut, _)) = text.char_indices().nth(max) else {
        return text;
    };
    match text[..cut].rfind(' ') {
        Some(space) if space > 0 => &text[..space],
        _ => &text[..cut],
    }
}

/// A URL path segment with its `%xx` escapes decoded, so `sign%20in` names `SignIn`.
fn decode(segment: &str) -> String {
    url::form_urlencoded::parse(format!("x={segment}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_else(|| segment.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(tag: &str, input_type: Option<&str>) -> PageElement {
        PageElement {
            tag: tag.into(),
            input_type: input_type.map(str::to_owned),
            ..PageElement::default()
        }
    }

    #[test]
    fn the_base_name_prefers_the_id() {
        let mut e = element("input", Some("text"));
        e.id = Some("email-field".into());
        e.name = Some("email".into());
        assert_eq!(base_name(&e), "email_field");
        e.id = None;
        e.name = Some("user_name".into());
        assert_eq!(base_name(&e), "user_name");
        e.name = None;
        e.aria_label = Some("Search input".into());
        assert_eq!(base_name(&e), "search_input");
        e.aria_label = None;
        e.placeholder = Some("Enter your email".into());
        assert_eq!(base_name(&e), "enter_your_email");
        e.placeholder = None;
        e.text = Some("Sign In".into());
        assert_eq!(base_name(&e), "sign_in");
        e.text = None;
        e.index = 7;
        assert_eq!(base_name(&e), "element7");
        // Nothing usable in the text: the position names it.
        e.text = Some("登录".into());
        assert_eq!(base_name(&e), "element7");
    }

    #[test]
    fn long_text_is_cut_at_a_word() {
        let mut e = element("button", None);
        e.text = Some("Add this product to your shopping cart now".into());
        assert_eq!(base_name(&e), "add_this_product_to_your");
    }

    #[test]
    fn the_suffix_says_what_the_element_is() {
        let suffix = |tag, t| type_suffix(&element(tag, t));
        assert_eq!(suffix("input", Some("text")), "input");
        assert_eq!(suffix("input", None), "input");
        assert_eq!(suffix("input", Some("checkbox")), "checkbox");
        assert_eq!(suffix("input", Some("RADIO")), "radio");
        assert_eq!(suffix("input", Some("submit")), "button");
        assert_eq!(suffix("button", None), "button");
        assert_eq!(suffix("select", None), "dropdown");
        assert_eq!(suffix("a", None), "link");
        assert_eq!(suffix("textarea", None), "element");
        let mut div = element("div", None);
        div.role = Some("button".into());
        assert_eq!(type_suffix(&div), "button");
    }

    #[test]
    fn repeated_names_are_numbered() {
        let email = |index| {
            let mut e = element("input", Some("text"));
            e.id = Some("email".into());
            e.index = index;
            e
        };
        let mut taken = element("input", Some("text"));
        taken.id = Some("email_input_2".into());
        // `email_input_2` belongs to the fourth element; the second email takes `_3`.
        let names = member_names(&[email(0), email(1), email(2), taken]);
        assert_eq!(
            names,
            [
                "email_input",
                "email_input_2",
                "email_input_3",
                "email_input_2_input"
            ]
        );
        let names = member_names(&[email(0), {
            let mut t = element("input", Some("text"));
            t.id = Some("email_input".into());
            t
        }]);
        assert_eq!(names, ["email_input", "email_input_input"]);
    }

    #[test]
    fn snake_case_splits_words() {
        assert_eq!(snake_case("my-field_name"), "my_field_name");
        assert_eq!(snake_case("userName"), "user_name");
        assert_eq!(snake_case("HTMLParser"), "html_parser");
        assert_eq!(snake_case("Sign In"), "sign_in");
        assert_eq!(snake_case("step2Done"), "step2_done");
        assert_eq!(snake_case("123-field"), "_123_field");
        assert_eq!(snake_case(""), "");
        assert_eq!(snake_case("café au lait"), "caf_au_lait");
    }

    #[test]
    fn struct_names_come_from_the_url() {
        for (url, name) in [
            ("https://example.com/login", "ExampleComLoginPage"),
            ("https://example.com", "ExampleComPage"),
            ("https://www.example.com/about", "ExampleComAboutPage"),
            (
                "https://app.example.com/settings/profile",
                "AppExampleComSettingsProfilePage",
            ),
            ("https://dashboard.myapp.io", "DashboardMyappIoPage"),
            ("https://example.com/search?q=test", "ExampleComSearchPage"),
            ("http://localhost:3000/dashboard", "LocalhostDashboardPage"),
            (
                "https://my-app.example.com/sign-in",
                "MyAppExampleComSignInPage",
            ),
            ("https://example.com/sign%20in/", "ExampleComSignInPage"),
            ("file:///work/site/login.html", "LoginPage"),
            ("http://127.0.0.1:8080/", "_127001Page"),
            ("not-a-url", "UnknownPage"),
            ("about:blank", "UnknownPage"),
            ("data:text/html,<p>hi</p>", "UnknownPage"),
        ] {
            assert_eq!(page_struct_name(url), name, "{url}");
        }
        assert_eq!(
            page_object_file_name("ShopTestLoginPage"),
            "shop_test_login_page.rs"
        );
        assert_eq!(page_object_file_name("APIDocsPage"), "api_docs_page.rs");
        assert_eq!(page_object_file_name("_127001Page"), "127001_page.rs");
    }
}
