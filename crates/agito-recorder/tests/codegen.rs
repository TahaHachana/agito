//! Page analysis and page objects against a real browser. Run with
//! `cargo test -p agito-recorder --features integration`.
#![cfg(feature = "integration")]

use agito::{ErrorKind, Page};
use agito_recorder::{
    AnalysisOptions, DiscoveredElement, PageObjectOptions, analyze_page, emit_page_object,
    page_struct_name,
};

const PAGE: &str = r#"<!doctype html>
<title>Sign in</title>
<header><a href="/help">Help</a></header>
<main>
  <form id="login">
    <label>Email <input type="email" name="email"></label>
    <label>Password <input type="password" id="pw"></label>
    <input type="hidden" name="csrf" value="x">
    <label><input type="checkbox" name="remember"> Remember me</label>
    <select name="account"><option>Personal</option><option>Business</option></select>
    <button data-testid="sign-in">Sign in</button>
  </form>
  <button disabled>Disabled</button>
  <div id="card" tabindex="0">A card</div>
  <span id="decor" style="cursor: pointer">Only looks clickable</span>
</main>
<section class="dialog"><button>Close</button></section>
<script>document.querySelector('#card').addEventListener('click', () => {});</script>"#;

async fn open(page: &Page) -> agito::Result<()> {
    page.route("https://shop.test/**", |route| async move {
        let _ = route
            .fulfill(agito::FulfillOptions {
                body: PAGE.as_bytes().to_vec(),
                content_type: Some("text/html".into()),
                ..Default::default()
            })
            .await;
    })
    .await?;
    page.goto("https://shop.test/login").await?;
    Ok(())
}

fn summary(found: &[DiscoveredElement]) -> Vec<(&str, Option<&str>)> {
    found
        .iter()
        .map(|e| (e.member_name.as_str(), e.selector.as_deref()))
        .collect()
}

#[agito::test]
async fn finds_the_interactive_elements(page: Page) -> agito::Result<()> {
    open(&page).await?;
    let found = analyze_page(&page, &AnalysisOptions::default()).await?;
    assert_eq!(
        summary(&found),
        [
            ("help_link", Some("text=Help")),
            (
                "email_input",
                Some("css=input[type=\"email\"][name=\"email\"]")
            ),
            ("pw_input", Some("#pw")),
            (
                "remember_checkbox",
                Some("css=input[type=\"checkbox\"][name=\"remember\"]")
            ),
            ("account_dropdown", Some("css=[name=\"account\"]")),
            ("sign_in_button", Some("data-testid=sign-in")),
            ("close_button", Some("text=Close")),
        ]
    );
    // Each selector finds its element, which the fingerprint describes.
    for element in &found {
        let selector = element.selector.as_deref().unwrap();
        assert_eq!(page.locator(selector).count().await?, 1, "{selector}");
        let fingerprint = element.fingerprint.as_ref().expect("a fingerprint");
        assert_eq!(fingerprint.tag_name, element.element.tag);
    }
    assert_eq!(found[1].element.form, Some(0));
    assert_eq!(found[0].element.form, None);

    let emitted = emit_page_object(
        &found,
        &PageObjectOptions {
            struct_name: page_struct_name(&page.url()),
            page_url: page.url(),
        },
    );
    assert!(
        emitted.source.contains("pub struct ShopTestLoginPage {"),
        "{}",
        emitted.source
    );
    assert!(
        emitted.source.contains(
            "pub async fn submit_sign_in_form(&self, email: &str, pw: &str) -> agito::Result<()> {"
        ),
        "{}",
        emitted.source
    );
    assert_eq!(emitted.locators.len(), 7);
    Ok(())
}

#[agito::test]
async fn options_change_what_is_found(page: Page) -> agito::Result<()> {
    open(&page).await?;

    // Only inside the scope.
    let scoped = analyze_page(
        &page,
        &AnalysisOptions {
            scope: Some("#login".into()),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(scoped.len(), 5);
    assert!(scoped.iter().all(|e| e.element.form == Some(0)));

    // CSS before text: the link is found by its position instead.
    let css_first = analyze_page(
        &page,
        &AnalysisOptions {
            selector_priority: vec!["CSS".into()],
            scope: Some("header".into()),
            ..Default::default()
        },
    )
    .await?;
    let selector = css_first[0].selector.as_deref().unwrap();
    assert!(selector.starts_with("css="), "{selector}");

    // An element made interactive by a listener of its own; the one that only looks it is
    // left out.
    let with_listeners = analyze_page(
        &page,
        &AnalysisOptions {
            detect_event_listeners: true,
            ..Default::default()
        },
    )
    .await?;
    let names: Vec<&str> = with_listeners
        .iter()
        .map(|e| e.member_name.as_str())
        .collect();
    assert!(names.contains(&"card_element"), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with("decor")), "{names:?}");
    assert_eq!(with_listeners.len(), 8);

    // A scope that matches nothing is an error, not an empty page.
    let err = analyze_page(
        &page,
        &AnalysisOptions {
            scope: Some("#missing".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err.kind(), ErrorKind::InvalidArgument(m) if m.contains("#missing")),
        "{err}"
    );
    Ok(())
}
