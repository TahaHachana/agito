use agito::{Browser, BrowserContext, ConnectOptions, ContextOptions, ScreenshotOptions};

type ExampleResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::main]
async fn main() -> ExampleResult {
    let endpoint = std::env::var("AGITO_CDP_ENDPOINT")?;
    let output = std::env::var("AGITO_FIXTURE_OUTPUT")?;
    let browser = agito::connect(&endpoint, ConnectOptions::default()).await?;

    let outcome = match browser.new_context(ContextOptions::default()).await {
        Ok(context) => {
            let outcome = capture(&browser, &context, &output).await;
            let cleanup = context.close().await;
            outcome.and(cleanup.map_err(Into::into))
        }
        Err(error) => Err(error.into()),
    };
    let disconnect = browser.disconnect().await;
    outcome.and(disconnect.map_err(Into::into))
}

async fn capture(browser: &Browser, context: &BrowserContext, output: &str) -> ExampleResult {
    let page = context.new_page().await?;
    page.set_content(r#"<main><h1>Agito connection test</h1><button id="go" onclick="document.querySelector('#result').textContent='Done'">Start</button><output id="result">Waiting</output></main>"#).await?;
    page.get_by_role("button", Some("Start")).click().await?;
    let result = page.locator("#result").text_content().await?;
    if result.as_deref() != Some("Done") {
        return Err(std::io::Error::other("the fixture button did not finish").into());
    }
    let png = page.screenshot(ScreenshotOptions::default()).await?;
    println!(
        "Chrome: {}, screenshot bytes: {}",
        browser.version(),
        png.len()
    );
    std::fs::write(output, png)?;
    Ok(())
}
