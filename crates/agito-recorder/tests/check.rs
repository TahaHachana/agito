//! Selector checks and repairs against a real browser. Run with
//! `cargo test -p agito-recorder --features integration`.
#![cfg(feature = "integration")]

use agito::Page;
use agito_recorder::check::{
    CheckOptions, CheckStatus, Confidence, Manifests, apply_fixes, check_selectors, scan_source,
};
use agito_recorder::{Fingerprint, SelectorEntry, SelectorManifest};

/// The page when the selectors were recorded.
const BEFORE: &str = r#"<!doctype html>
<main>
  <form>
    <div><div><button class="go" type="button">Sign in</button></div></div>
    <input type="email" name="email" id="email">
    <button data-testid="save" type="button">Save</button>
    <a href="/help">Help</a>
  </form>
</main>"#;

/// The page now: the sign-in button lost its class, the email field and the save button
/// were renamed.
const AFTER: &str = r#"<!doctype html>
<main>
  <form>
    <div><div><button class="primary" type="button">Sign in</button></div></div>
    <input type="email" name="email" id="user-email">
    <button data-testid="save-changes" type="button">Save</button>
    <a href="/help">Help</a>
  </form>
</main>"#;

const TEST: &str = r##"#[agito::test]
async fn signs_in(page: Page) -> agito::Result<()> {
    page.locator("css=button.go").click().await?;
    page.locator("#email").fill("a@b.c").await?;
    page.get_by_test_id("save").click().await?;
    page.get_by_role("link", Some("Help")).click().await?;
    page.locator("button").count().await?;
    page.locator("form").locator("a").click().await?;
    page.locator("#nope").click().await?;
    Ok(())
}
"##;

const URL: &str = "https://shop.test/login";

/// A manifest for the first four calls, with fingerprints taken from the page as it was.
async fn manifest(page: &Page) -> agito::Result<SelectorManifest> {
    page.set_content(BEFORE).await?;
    let mut entries = Vec::new();
    for (line, selector, method, locate) in [
        (3, "css=button.go", "locator", "css=button.go"),
        (4, "#email", "locator", "#email"),
        (5, "data-testid=save", "get_by_test_id", "data-testid=save"),
        (
            6,
            "role=link[name=\"Help\"]",
            "get_by_role",
            "role=link[name=\"Help\"]",
        ),
    ] {
        let element = page.locator(locate).element_handle().await?;
        entries.push(SelectorEntry {
            selector: selector.into(),
            locator_method: method.into(),
            source_file: "tests/signs_in.rs".into(),
            source_line: line,
            page_url: URL.into(),
            fingerprint: Fingerprint::of(&element).await,
        });
    }
    Ok(SelectorManifest {
        version: 1,
        entries,
    })
}

#[agito::test]
async fn finds_broken_selectors_and_repairs_them(page: Page) -> agito::Result<()> {
    let manifest = manifest(&page).await?;
    page.route("https://shop.test/**", |route| async move {
        let _ = route
            .fulfill(agito::FulfillOptions {
                body: AFTER.as_bytes().to_vec(),
                content_type: Some("text/html".into()),
                ..Default::default()
            })
            .await;
    })
    .await?;

    let dir = std::env::temp_dir().join(format!("agito-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    let file = dir.join("tests/signs_in.rs");
    std::fs::write(&file, TEST).unwrap();
    let manifest_path = dir.join("tests/signs_in.selectors.json");
    manifest.write(&manifest_path).unwrap();

    let mut manifests = Manifests::new();
    assert_eq!(
        manifests.load_beside(&[file.as_path()]).unwrap(),
        std::slice::from_ref(&manifest_path)
    );
    let scanned = scan_source(TEST, &file);
    assert!(scanned.warnings.is_empty(), "{:?}", scanned.warnings);
    let options = CheckOptions {
        base_url: Some(URL.into()),
        ..Default::default()
    };
    let mut results = check_selectors(&page, scanned.calls, &manifests, &options).await;

    let statuses: Vec<(&str, CheckStatus, usize)> = results
        .iter()
        .map(|r| (r.call.code.as_str(), r.status, r.match_count))
        .collect();
    assert_eq!(
        statuses,
        [
            ("locator(\"css=button.go\")", CheckStatus::Broken, 0),
            ("locator(\"#email\")", CheckStatus::Broken, 0),
            ("get_by_test_id(\"save\")", CheckStatus::Broken, 0),
            (
                "get_by_role(\"link\", Some(\"Help\"))",
                CheckStatus::Healthy,
                1
            ),
            ("locator(\"button\")", CheckStatus::Ambiguous, 2),
            ("locator(\"form\")", CheckStatus::Healthy, 1),
            ("locator(\"a\")", CheckStatus::Skipped, 0),
            ("locator(\"#nope\")", CheckStatus::Broken, 0),
        ]
    );

    // Only the class changed, so the element is the one recorded, for sure.
    let sign_in = &results[0].repairs;
    assert_eq!(sign_in[0].selector, "text=Sign in");
    assert_eq!(sign_in[0].replacement, "locator(\"text=Sign in\")");
    assert!(sign_in.iter().all(|r| r.confidence == Confidence::High));
    // The id changed: the only input under the same ancestors, a weak match.
    let email = &results[1].repairs;
    assert_eq!(
        email[0].selector,
        "css=input[type=\"email\"][name=\"email\"]"
    );
    assert_eq!(email[0].confidence, Confidence::Low);
    // The test id changed.
    let save = &results[2].repairs;
    assert_eq!(save[0].selector, "data-testid=save-changes");
    assert_eq!(save[0].replacement, "get_by_test_id(\"save-changes\")");
    assert_eq!(save[0].confidence, Confidence::Low);
    // Checked at the base URL, but with no fingerprint to repair from.
    assert!(results[7].repairs.is_empty());
    assert!(
        results[7]
            .note
            .as_deref()
            .unwrap()
            .contains("no selector manifest"),
        "{:?}",
        results[7].note
    );
    assert!(results[6].note.as_deref().unwrap().contains("`locator`"));

    // Only the sure repair is written.
    let report = apply_fixes(&mut results, &mut manifests, false);
    assert_eq!((report.attempted, report.applied), (1, 1));
    let fixed = std::fs::read_to_string(&file).unwrap();
    assert!(
        fixed.contains("    page.locator(\"text=Sign in\").click().await?;\n"),
        "{fixed}"
    );
    assert!(fixed.contains("page.locator(\"#email\")"), "{fixed}");
    assert_eq!(
        manifests.save().unwrap(),
        std::slice::from_ref(&manifest_path)
    );
    let saved = SelectorManifest::read(&manifest_path).unwrap();
    assert_eq!(saved.entries[0].selector, "text=Sign in");

    // Checked again, the fixed call is healthy, and still has its manifest entry.
    let mut manifests = Manifests::new();
    manifests.load(&manifest_path).unwrap();
    let again = check_selectors(
        &page,
        scan_source(&fixed, &file).calls,
        &manifests,
        &options,
    )
    .await;
    assert_eq!(again[0].status, CheckStatus::Healthy);
    assert!(again[0].entry.is_some());

    std::fs::remove_dir_all(dir).unwrap();
    Ok(())
}

#[agito::test]
async fn a_page_that_does_not_open_is_skipped(page: Page) -> agito::Result<()> {
    let calls = scan_source(
        "fn f() { page.locator(\"#a\"); }",
        std::path::Path::new("t.rs"),
    )
    .calls;
    let results = check_selectors(
        &page,
        calls,
        &Manifests::new(),
        &CheckOptions {
            base_url: Some("http://127.0.0.1:1/".into()),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(results[0].status, CheckStatus::Skipped);
    let note = results[0].note.as_deref().unwrap();
    assert!(
        note.starts_with("could not open http://127.0.0.1:1/"),
        "{note}"
    );
    Ok(())
}
