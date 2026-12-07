//! The recorder against a real browser. Input comes from agito's own mouse and keyboard,
//! which the browser treats as a person's. Run with
//! `cargo test -p agito-recorder --features integration`.
#![cfg(feature = "integration")]

use std::time::Duration;

use agito::Page;
use agito_recorder::{
    ActionKind, CaptureOptions, EmitOptions, RecordedAction, Recorder, RecorderOptions, emit_test,
};

const FORM: &str = r#"<!doctype html>
<title>Shop</title>
<main>
  <form onsubmit="event.preventDefault(); document.querySelector('#out').textContent = 'sent'">
    <input id="q" name="q" placeholder="Search">
    <select id="colour"><option value="red">Red</option><option value="blue">Blue</option></select>
    <label><input type="checkbox" id="gift"> Gift wrap</label>
    <button data-testid="go">Go</button>
  </form>
  <p id="out"></p>
  <button onclick="this.textContent = confirm('Sure?') ? 'yes' : 'no'">Ask</button>
</main>"#;

fn options() -> RecorderOptions {
    RecorderOptions {
        capture: CaptureOptions {
            fill_debounce_ms: 200,
            ..Default::default()
        },
        ..Default::default()
    }
}

async fn open(page: &Page) -> agito::Result<()> {
    page.route("https://shop.test/**", |route| async move {
        let _ = route
            .fulfill(agito::FulfillOptions {
                body: FORM.as_bytes().to_vec(),
                content_type: Some("text/html".into()),
                ..Default::default()
            })
            .await;
    })
    .await?;
    Ok(())
}

fn kinds(actions: &[RecordedAction]) -> Vec<&ActionKind> {
    actions.iter().map(|a| &a.action.kind).collect()
}

#[agito::test]
async fn records_what_a_person_does(page: Page) -> agito::Result<()> {
    open(&page).await?;
    let recorder = Recorder::start(&page, options()).await?;
    page.goto("https://shop.test/").await?;

    page.locator("#q").click().await?;
    page.keyboard().type_text("lamp").await?;
    page.wait_for_timeout(Duration::from_millis(400)).await;
    page.locator("#colour").select_option(&["blue"]).await?;
    page.locator("#gift").click().await?;
    page.get_by_test_id("go").click().await?;
    page.wait_for_timeout(Duration::from_millis(200)).await;

    let actions = recorder.stop().await;
    let kinds = kinds(&actions);
    assert!(
        matches!(kinds[0], ActionKind::Navigate { url } if url == "https://shop.test/"),
        "{kinds:#?}"
    );
    let selectors: Vec<_> = actions
        .iter()
        .filter_map(|a| a.selector.as_deref())
        .collect();
    assert!(
        kinds.contains(&&ActionKind::Fill {
            value: "lamp".into()
        }),
        "{kinds:#?}"
    );
    assert!(
        kinds.contains(&&ActionKind::Select {
            values: vec!["blue".into()]
        }),
        "{kinds:#?}"
    );
    assert!(
        kinds.contains(&&ActionKind::Check { checked: true }),
        "{kinds:#?}"
    );
    // The test id outranks CSS.
    assert!(selectors.contains(&"data-testid=go"), "{selectors:?}");
    assert!(selectors.contains(&"#q"), "{selectors:?}");
    assert!(selectors.contains(&"#colour"), "{selectors:?}");
    let go = actions
        .iter()
        .find(|a| a.selector.as_deref() == Some("data-testid=go"))
        .unwrap();
    let fingerprint = go
        .fingerprint
        .as_ref()
        .expect("the button was fingerprinted");
    assert_eq!(fingerprint.tag_name, "button");
    assert_eq!(fingerprint.visible_text.as_deref(), Some("Go"));
    assert_eq!(fingerprint.ancestor_path, "body > main > form");

    let test = emit_test(&actions, &EmitOptions::default());
    assert!(
        test.source
            .contains(r#"page.goto("https://shop.test/").await?;"#),
        "{}",
        test.source
    );
    assert!(
        test.source
            .contains(r##"page.locator("#q").fill("lamp").await?;"##),
        "{}",
        test.source
    );
    assert!(
        test.source
            .contains(r#"page.get_by_test_id("go").click().await?;"#),
        "{}",
        test.source
    );
    Ok(())
}

#[agito::test]
async fn replaying_the_recording_does_the_same(page: Page) -> agito::Result<()> {
    open(&page).await?;
    let recorder = Recorder::start(&page, options()).await?;
    page.goto("https://shop.test/").await?;
    page.locator("#q").click().await?;
    page.keyboard().type_text("mug").await?;
    page.keyboard().press("Enter").await?;
    page.wait_for_timeout(Duration::from_millis(200)).await;
    let actions = recorder.stop().await;
    agito::expect(&page.locator("#out"))
        .to_have_text("sent")
        .await?;

    // Each recorded selector finds its element again in a fresh copy of the page.
    page.goto("https://shop.test/").await?;
    for action in &actions {
        if let Some(selector) = &action.selector {
            assert_eq!(page.locator(selector).count().await?, 1, "{selector}");
        }
    }
    Ok(())
}

#[agito::test]
async fn records_the_answer_to_a_dialog(page: Page) -> agito::Result<()> {
    open(&page).await?;
    let recorder = Recorder::start(&page, options()).await?;
    page.goto("https://shop.test/").await?;
    // The person: answers the dialog after a moment. Had the recorder answered it first
    // (or let agito dismiss it), this answer would come too late and the page say "no".
    page.on_dialog(|dialog| async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _ = dialog.accept(None).await;
    });
    page.get_by_role("button", Some("Ask")).click().await?;
    agito::expect(&page.get_by_role("button", Some("yes")))
        .to_be_visible()
        .await?;

    let actions = recorder.stop().await;
    assert!(
        actions.iter().any(|a| a.action.kind
            == ActionKind::Dialog {
                dialog_type: "confirm".into(),
                accepted: true,
                prompt_text: None
            }),
        "{:#?}",
        kinds(&actions)
    );
    let source = emit_test(&actions, &EmitOptions::default()).source;
    assert!(source.contains("(true, None),"), "{source}");
    Ok(())
}
