use agito::{ConnectOptions, ContextOptions, ScreenshotOptions};

#[tokio::main]
async fn main() -> agito::Result<()> {
    let endpoint = std::env::var("AGITO_CDP_ENDPOINT").expect("set AGITO_CDP_ENDPOINT");
    let browser = agito::connect(&endpoint, ConnectOptions::default()).await?;
    assert!(!browser.owns_process());
    let context = browser.new_context(ContextOptions::default()).await?;
    let page = context.new_page().await?;
    page.set_content(r#"<main><h1>Owned Agito fixture</h1><button id="go" onclick="document.querySelector('#result').textContent='Done'">Start</button><output id="result">Waiting</output></main>"#).await?;
    page.get_by_role("button", Some("Start")).click().await?;
    assert_eq!(
        page.locator("#result").text_content().await?.as_deref(),
        Some("Done")
    );
    let png = page.screenshot(ScreenshotOptions::default()).await?;
    println!(
        "Chrome: {}, screenshot bytes: {}",
        browser.version(),
        png.len()
    );
    let out = std::env::var("AGITO_FIXTURE_OUTPUT").expect("set AGITO_FIXTURE_OUTPUT");
    std::fs::write(out, png).unwrap();
    context.close().await?;
    browser.disconnect().await?;
    Ok(())
}
