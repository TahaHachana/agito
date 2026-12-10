//! Permissions, geolocation and HTTP credentials. Run with `--features integration`.
#![cfg(feature = "integration")]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use agito::{Browser, BrowserContext, ContextOptions, Geolocation, HttpCredentials, Page};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A server whose every page needs Basic credentials `user:pass`. Returns its origin and a
/// count of the requests it answered with `401`.
async fn serve_protected() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let refused = Arc::new(AtomicUsize::new(0));
    let count = refused.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let count = count.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                // base64("user:pass")
                let response = if request.contains("authorization: basic dxnlcjpwyxnz") {
                    let body = "<title>inside</title><p>welcome</p>";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    count.fetch_add(1, Ordering::SeqCst);
                    let body = "<title>refused</title>";
                    format!(
                        "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (origin, refused)
}

async fn context_with(browser: &Browser, options: ContextOptions) -> agito::Result<BrowserContext> {
    browser.new_context(options).await
}

#[agito::test]
async fn credentials_answer_the_servers_challenge(browser: Browser) -> agito::Result<()> {
    let (origin, _) = serve_protected().await;
    let context = context_with(
        &browser,
        ContextOptions {
            http_credentials: Some(HttpCredentials::new("user", "pass")),
            ..Default::default()
        },
    )
    .await?;
    let page = context.new_page().await?;
    let response = page.goto(&format!("{origin}/")).await?.expect("a response");
    assert_eq!(response.status(), 200);
    assert_eq!(page.title().await?, "inside");
    context.close().await
}

#[agito::test]
async fn wrong_credentials_are_tried_once_and_the_page_gets_the_401(
    browser: Browser,
) -> agito::Result<()> {
    let (origin, refused) = serve_protected().await;
    let context = context_with(
        &browser,
        ContextOptions {
            http_credentials: Some(HttpCredentials::new("user", "wrong")),
            ..Default::default()
        },
    )
    .await?;
    let page = context.new_page().await?;
    let response = page.goto(&format!("{origin}/")).await?.expect("a response");
    assert_eq!(response.status(), 401);
    assert_eq!(page.title().await?, "refused");
    // The first try without credentials, and one with the wrong ones.
    assert_eq!(refused.load(Ordering::SeqCst), 2);
    context.close().await
}

#[agito::test]
async fn credentials_for_another_origin_are_not_sent(browser: Browser) -> agito::Result<()> {
    let (origin, refused) = serve_protected().await;
    let context = context_with(
        &browser,
        ContextOptions {
            http_credentials: Some(
                HttpCredentials::new("user", "pass").for_origin("http://elsewhere.test"),
            ),
            ..Default::default()
        },
    )
    .await?;
    let page = context.new_page().await?;
    let response = page.goto(&format!("{origin}/")).await?.expect("a response");
    assert_eq!(response.status(), 401);
    assert_eq!(refused.load(Ordering::SeqCst), 1);
    context.close().await
}

#[agito::test]
async fn without_credentials_the_navigation_fails(page: Page) -> agito::Result<()> {
    let (origin, _) = serve_protected().await;
    let error = page.goto(&format!("{origin}/")).await.unwrap_err();
    assert!(
        error.to_string().contains("ERR_INVALID_AUTH_CREDENTIALS"),
        "{error}"
    );
    Ok(())
}

#[agito::test]
async fn credentials_and_routes_work_together(browser: Browser) -> agito::Result<()> {
    let (origin, _) = serve_protected().await;
    let context = context_with(
        &browser,
        ContextOptions {
            http_credentials: Some(HttpCredentials::new("user", "pass").for_origin(&origin)),
            ..Default::default()
        },
    )
    .await?;
    let page = context.new_page().await?;
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    page.route("**/", move |_route| {
        let counter = counter.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
        }
    })
    .await?;
    page.goto(&format!("{origin}/")).await?;
    assert_eq!(page.title().await?, "inside");
    assert!(
        seen.load(Ordering::SeqCst) >= 1,
        "the route saw the request"
    );

    // With the route gone, interception goes back to credentials alone.
    page.unroute_all().await?;
    page.goto(&format!("{origin}/again")).await?;
    assert_eq!(page.title().await?, "inside");
    context.close().await
}

/// Reads the position the page reports, or the error's name.
const READ_POSITION: &str = "new Promise(resolve => navigator.geolocation.getCurrentPosition(\
    p => resolve([p.coords.latitude, p.coords.longitude, p.coords.accuracy]),\
    e => resolve(e.code === 1 ? 'denied' : 'error ' + e.message),\
    { timeout: 5000 }))";

async fn position(page: &Page) -> agito::Result<Vec<f64>> {
    page.evaluate(READ_POSITION).await
}

#[agito::test]
async fn geolocation_and_its_permission_come_from_the_options(
    browser: Browser,
) -> agito::Result<()> {
    let context = context_with(
        &browser,
        ContextOptions {
            permissions: vec!["geolocation".into()],
            geolocation: Some(Geolocation {
                latitude: 48.8584,
                longitude: 2.2945,
                accuracy: 10.0,
            }),
            ..Default::default()
        },
    )
    .await?;
    serve_blank(&context).await?;
    let page = context.new_page().await?;
    page.goto("https://maps.test/").await?;
    assert_eq!(position(&page).await?, [48.8584, 2.2945, 10.0]);
    context.close().await
}

#[agito::test]
async fn set_geolocation_moves_open_pages_and_new_ones(
    context: BrowserContext,
    page: Page,
) -> agito::Result<()> {
    serve_blank(&context).await?;
    context.grant_permissions(&["geolocation"], None).await?;
    page.goto("https://maps.test/").await?;
    context
        .set_geolocation(Some(Geolocation::new(51.5007, -0.1246)))
        .await?;
    assert_eq!(position(&page).await?, [51.5007, -0.1246, 0.0]);
    assert_eq!(
        context.geolocation(),
        Some(Geolocation::new(51.5007, -0.1246))
    );

    let later = context.new_page().await?;
    later.goto("https://maps.test/").await?;
    assert_eq!(position(&later).await?, [51.5007, -0.1246, 0.0]);
    Ok(())
}

/// Answers every `https://maps.test` and `https://other.test` request with an empty page.
async fn serve_blank(context: &BrowserContext) -> agito::Result<()> {
    context
        .route("https://*.test/**", |route| async move {
            let _ = route.fulfill(agito::FulfillOptions::html("")).await;
        })
        .await?;
    Ok(())
}

async fn permission_state(page: &Page, name: &str) -> agito::Result<String> {
    page.evaluate_with(
        "async (name) => (await navigator.permissions.query({ name })).state",
        &name,
    )
    .await
}

#[agito::test]
async fn permissions_are_granted_per_origin_added_to_and_cleared(
    context: BrowserContext,
    page: Page,
) -> agito::Result<()> {
    serve_blank(&context).await?;
    context
        .grant_permissions(&["geolocation"], Some("https://maps.test/"))
        .await?;
    // A second grant for the origin adds to the first.
    context
        .grant_permissions(&["notifications"], Some("https://maps.test"))
        .await?;
    page.goto("https://maps.test/").await?;
    assert_eq!(permission_state(&page, "geolocation").await?, "granted");
    assert_eq!(permission_state(&page, "notifications").await?, "granted");

    let other = context.new_page().await?;
    other.goto("https://other.test/").await?;
    assert_ne!(permission_state(&other, "geolocation").await?, "granted");

    context.clear_permissions().await?;
    assert_ne!(permission_state(&page, "geolocation").await?, "granted");
    Ok(())
}

#[agito::test]
async fn bad_permissions_and_positions_are_refused_up_front(
    browser: Browser,
    context: BrowserContext,
) -> agito::Result<()> {
    let error = browser
        .new_context(ContextOptions {
            permissions: vec!["teleport".into()],
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("unknown permission `teleport`"),
        "{error}"
    );

    let error = context
        .set_geolocation(Some(Geolocation::new(91.0, 0.0)))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("latitude 91"), "{error}");
    assert_eq!(context.geolocation(), None);
    Ok(())
}
