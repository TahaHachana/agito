//! Exposed functions and the page events the recorder builds on. Run with
//! `cargo test -p agito --features integration`.
#![cfg(feature = "integration")]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use agito::{BrowserContext, ErrorKind, Page};
use common::html;
use serde_json::{Value, json};

#[agito::test]
async fn an_exposed_function_answers_the_page(page: Page) -> agito::Result<()> {
    page.expose_function("sum", |args| async move {
        Ok(args.iter().filter_map(Value::as_f64).sum::<f64>().into())
    })
    .await?;
    // Defined in the current document, and in the ones to come.
    let total: f64 = page.evaluate("window.sum(1, 2, 3)").await?;
    assert_eq!(total, 6.0);
    page.goto(&html("<p>next</p>")).await?;
    let total: f64 = page.evaluate("window.sum(4, 5)").await?;
    assert_eq!(total, 9.0);
    Ok(())
}

#[agito::test]
async fn an_error_rejects_the_promise(page: Page) -> agito::Result<()> {
    page.expose_function("fail", |_| async {
        Err(agito::ErrorKind::Other("no such order".into()).into())
    })
    .await?;
    let message: String = page
        .evaluate("window.fail().then(() => 'resolved', e => e.message)")
        .await?;
    assert!(message.contains("no such order"), "{message}");
    Ok(())
}

#[agito::test]
async fn calls_arrive_in_the_order_the_page_made_them(page: Page) -> agito::Result<()> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    page.expose_function("log", move |args| {
        // Recorded when called, before the future runs.
        log.lock().unwrap().push(args[0].clone());
        async { Ok(Value::Null) }
    })
    .await?;
    page.evaluate::<Value>("Promise.all(Array.from({length: 50}, (_, i) => window.log(i)))")
        .await?;
    let expected: Vec<Value> = (0..50).map(Value::from).collect();
    assert_eq!(*seen.lock().unwrap(), expected);
    Ok(())
}

#[agito::test]
async fn a_name_is_exposed_once(context: BrowserContext) -> agito::Result<()> {
    let page = context.new_page().await?;
    context
        .expose_function("shared", |_| async { Ok(json!("context")) })
        .await?;
    let err = page
        .expose_function("shared", |_| async { Ok(Value::Null) })
        .await
        .unwrap_err();
    assert!(matches!(err.kind(), ErrorKind::InvalidArgument(_)), "{err}");
    // The context's function reaches pages open before it, and pages opened after.
    let answer: String = page.evaluate("window.shared()").await?;
    assert_eq!(answer, "context");
    let later = context.new_page().await?;
    later.goto(&html("<p>later</p>")).await?;
    let answer: String = later.evaluate("window.shared()").await?;
    assert_eq!(answer, "context");
    Ok(())
}

#[agito::test]
async fn frame_navigations_and_dialog_outcomes_are_reported(page: Page) -> agito::Result<()> {
    let navigated = Arc::new(Mutex::new(Vec::new()));
    let log = navigated.clone();
    page.on_frame_navigated(move |frame| {
        if frame.is_main() {
            log.lock().unwrap().push(frame.url());
        }
    });
    let outcomes = Arc::new(Mutex::new(Vec::new()));
    let log = outcomes.clone();
    page.on_dialog_closed(move |outcome| log.lock().unwrap().push(outcome.clone()));
    page.on_dialog(|d| async move {
        let _ = d.accept(Some("forty-two")).await;
    });

    let url = html("<p>one</p>");
    page.goto(&url).await?;
    assert_eq!(*navigated.lock().unwrap(), vec![url]);

    let answer: Option<String> = page.evaluate("prompt('How many?')").await?;
    assert_eq!(answer.as_deref(), Some("forty-two"));
    wait_until(|| !outcomes.lock().unwrap().is_empty()).await;
    let outcome = outcomes.lock().unwrap()[0].clone();
    assert!(outcome.accepted);
    assert_eq!(outcome.user_input, "forty-two");
    Ok(())
}

#[agito::test]
async fn close_handlers_run_once_the_page_closes(context: BrowserContext) -> agito::Result<()> {
    let page = context.new_page().await?;
    let closed = Arc::new(Mutex::new(0));
    let count = closed.clone();
    page.on_close(move || *count.lock().unwrap() += 1);
    // Closed from inside the page, as a person closing the window would.
    page.evaluate::<Value>("window.close()").await.ok();
    wait_until(|| *closed.lock().unwrap() == 1).await;
    page.close().await?;
    assert_eq!(*closed.lock().unwrap(), 1);
    Ok(())
}

async fn wait_until(done: impl Fn() -> bool) {
    for _ in 0..100 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for the condition");
}
