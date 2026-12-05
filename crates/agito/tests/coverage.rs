//! JavaScript and CSS coverage, source maps and thresholds. Run with `--features integration`.
#![cfg(feature = "integration")]

mod common;

use agito::coverage::{Coverage, CoverageOptions, CoverageThresholds, LineHits, ScriptCoverage};
use agito::{Browser, ContextOptions, ErrorKind, Page, expect};
use base64::Engine;
use common::serve;

/// `greet` runs its `if` branch only when the page has a query string.
const APP_JS: &str = "function greet(name) {
  if (name) {
    return 'hi ' + name;
  }
  return 'nobody';
}
function unused() {
  return 0;
}
document.title = greet(location.search ? 'agito' : '');
";

const APP_HTML: &str = "<!doctype html><title>App</title><h1>Hi</h1><script src=/app.js></script>";

fn script<'a>(coverage: &'a Coverage, path: &str) -> &'a ScriptCoverage {
    coverage
        .scripts
        .iter()
        .find(|s| s.url.ends_with(path))
        .unwrap_or_else(|| {
            let urls: Vec<_> = coverage.scripts.iter().map(|s| &s.url).collect();
            panic!("no script {path} in {urls:?}")
        })
}

fn hits(lines: &[LineHits], line: u32) -> Option<u64> {
    lines.iter().find(|l| l.line == line).map(|l| l.hits)
}

#[agito::test]
async fn javascript_coverage_reports_branches_functions_and_lines(page: Page) -> agito::Result<()> {
    let base = serve(&[("/", 200, APP_HTML), ("/app.js", 200, APP_JS)]).await;
    page.start_coverage(CoverageOptions::default()).await?;
    assert!(page.is_counting_coverage());
    page.goto(&format!("{base}/?q")).await?;
    expect(&page).to_have_title("hi agito").await?;
    let coverage = page.stop_coverage().await?;
    assert!(!page.is_counting_coverage());

    let app = script(&coverage, "/app.js");
    assert_eq!(app.source, APP_JS);
    let functions: Vec<_> = app
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f.count))
        .collect();
    assert_eq!(functions, [("greet", 1), ("unused", 0)]);
    assert_eq!(
        hits(&app.lines, 3),
        Some(1),
        "the branch ran: {:?}",
        app.lines
    );
    assert_eq!(hits(&app.lines, 5), Some(0), "the fallthrough did not");
    assert_eq!(hits(&app.lines, 8), Some(0), "unused was not called");
    assert_eq!(hits(&app.lines, 10), Some(1));
    assert!(app.lines.iter().all(|l| l.line <= 10));
    let summary = coverage.summary();
    assert_eq!(summary.js_functions.covered, 1);
    assert!(summary.js_lines.covered < summary.js_lines.total);
    // agito's own scripts in the page are left out.
    assert!(coverage.scripts.iter().all(|s| !s.url.is_empty()));
    Ok(())
}

#[agito::test]
async fn css_coverage_reports_each_rule(page: Page) -> agito::Result<()> {
    let base = serve(&[
        (
            "/",
            200,
            "<!doctype html><link rel=stylesheet href=/app.css>\
             <link rel=stylesheet href=/unused.css><style>p { margin: 0 }\n.nowhere { margin: 1px }</style><h1>Hi</h1><p>Text</p>",
        ),
        (
            "/app.css",
            200,
            "h1 { color: red; }\n.missing { color: blue; }\n",
        ),
        ("/unused.css", 200, ".never { color: green; }\n"),
    ])
    .await;
    page.start_coverage(CoverageOptions {
        js: false,
        ..Default::default()
    })
    .await?;
    page.goto(&base).await?;
    let coverage = page.stop_coverage().await?;
    assert!(coverage.scripts.is_empty(), "JavaScript was not counted");

    let sheet = coverage
        .stylesheets
        .iter()
        .find(|s| s.url.ends_with("/app.css"))
        .expect("the linked stylesheet");
    let rules: Vec<_> = sheet
        .rules
        .iter()
        .map(|r| (&sheet.source[r.start..r.end], r.used))
        .collect();
    assert_eq!(
        rules,
        [
            ("h1 { color: red; }", true),
            (".missing { color: blue; }", false)
        ]
    );
    assert_eq!(
        sheet.lines,
        [LineHits { line: 1, hits: 1 }, LineHits { line: 2, hits: 0 }]
    );
    // A <style> element is named by its document.
    let inline = coverage
        .stylesheets
        .iter()
        .find(|s| s.source.contains(".nowhere"))
        .expect("the inline stylesheet");
    assert_eq!(inline.url, format!("{base}/"));
    // A stylesheet none of whose rules applied is there too.
    let unused = coverage
        .stylesheets
        .iter()
        .find(|s| s.url.ends_with("/unused.css"))
        .expect("the unused stylesheet");
    assert!(unused.rules.len() == 1 && !unused.rules[0].used);
    assert_eq!(coverage.summary().css_rules.covered, 2);
    assert_eq!(coverage.summary().css_rules.total, 5);
    Ok(())
}

/// The generated file maps line for line onto `src/app.ts`.
const ORIGINAL: &str = "export function used() {\n  return 1;\n}\nexport function unused() {\n  return 2;\n}\nused();\n";
const GENERATED: &str =
    "function used() {\n  return 1;\n}\nfunction unused() {\n  return 2;\n}\nused();\n";
const LINE_FOR_LINE: &str = "AAAA;AACA;AACA;AACA;AACA;AACA;AACA";

#[agito::test]
async fn an_inline_source_map_carries_coverage_to_the_original(page: Page) -> agito::Result<()> {
    let map = serde_json::json!({
        "version": 3,
        "sources": ["src/app.ts"],
        "sourcesContent": [ORIGINAL],
        "mappings": LINE_FOR_LINE,
    });
    let bundle = format!(
        "{GENERATED}//# sourceMappingURL=data:application/json;charset=utf-8;base64,{}\n",
        base64::engine::general_purpose::STANDARD.encode(map.to_string())
    );
    let base = serve(&[
        (
            "/",
            200,
            "<!doctype html><script src=/assets/bundle.js></script>",
        ),
        ("/assets/bundle.js", 200, &bundle),
    ])
    .await;
    page.start_coverage(CoverageOptions::default()).await?;
    page.goto(&base).await?;
    let coverage = page.stop_coverage().await?;

    assert_eq!(
        coverage.original_files.len(),
        1,
        "{:?}",
        coverage.original_files
    );
    let original = &coverage.original_files[0];
    // Named relative to the file it maps, as the map was inline.
    assert_eq!(original.path, format!("{base}/assets/src/app.ts"));
    assert_eq!(original.source.as_deref(), Some(ORIGINAL));
    assert_eq!(
        original.generated_from,
        [format!("{base}/assets/bundle.js")]
    );
    let lines: Vec<_> = original
        .lines
        .iter()
        .map(|l| (l.line, l.hits > 0))
        .collect();
    assert_eq!(
        lines,
        [
            (1, true),
            (2, true),
            (3, true),
            (4, false),
            (5, false),
            (6, false),
            (7, true)
        ]
    );
    assert_eq!(coverage.summary().original_lines.covered, 4);
    Ok(())
}

#[agito::test]
async fn linked_source_maps_are_fetched_for_scripts_and_stylesheets(
    page: Page,
) -> agito::Result<()> {
    let js_map = serde_json::json!({
        "version": 3,
        "sourceRoot": "/src/",
        "sources": ["lib.ts"],
        "mappings": LINE_FOR_LINE,
    })
    .to_string();
    let css_map = serde_json::json!({
        "version": 3,
        "sources": ["../styles/site.scss"],
        "mappings": "AAAA;AACA",
    })
    .to_string();
    let lib = format!("{GENERATED}//# sourceMappingURL=lib.js.map\n");
    let css =
        "h1 { color: red; }\n.missing { color: blue; }\n/*# sourceMappingURL=site.css.map */\n";
    let base = serve(&[
        (
            "/",
            200,
            "<!doctype html><link rel=stylesheet href=/css/site.css><h1>Hi</h1>\
             <script src=/js/lib.js></script>",
        ),
        ("/js/lib.js", 200, &lib),
        ("/js/lib.js.map", 200, &js_map),
        ("/css/site.css", 200, css),
        ("/css/site.css.map", 200, &css_map),
    ])
    .await;
    page.start_coverage(CoverageOptions::default()).await?;
    page.goto(&base).await?;
    let coverage = page.stop_coverage().await?;

    let ts = coverage
        .original_files
        .iter()
        .find(|f| f.path == format!("{base}/src/lib.ts"))
        .unwrap_or_else(|| panic!("{:?}", coverage.original_files));
    assert_eq!(ts.source, None, "the map has no sourcesContent");
    assert_eq!(hits(&ts.lines, 1).map(|h| h > 0), Some(true));
    assert_eq!(hits(&ts.lines, 5), Some(0));

    let scss = coverage
        .original_files
        .iter()
        .find(|f| f.path == format!("{base}/styles/site.scss"))
        .unwrap_or_else(|| panic!("{:?}", coverage.original_files));
    assert_eq!(
        scss.lines,
        [LineHits { line: 1, hits: 1 }, LineHits { line: 2, hits: 0 }]
    );
    Ok(())
}

#[agito::test]
async fn anonymous_scripts_are_kept_on_request(page: Page) -> agito::Result<()> {
    let base = serve(&[("/", 200, "<!doctype html><title>x</title>")]).await;
    page.start_coverage(CoverageOptions {
        include_anonymous: true,
        css: false,
        ..Default::default()
    })
    .await?;
    page.goto(&base).await?;
    let _: i64 = page
        .evaluate("(function anonymousWork() { return 6 * 7; })()")
        .await?;
    let coverage = page.stop_coverage().await?;
    assert!(
        coverage
            .scripts
            .iter()
            .any(|s| s.url.is_empty() && s.source.contains("anonymousWork")),
        "{:?}",
        coverage.scripts.iter().map(|s| &s.url).collect::<Vec<_>>()
    );
    Ok(())
}

#[agito::test]
async fn runs_merge_and_meet_thresholds(page: Page) -> agito::Result<()> {
    let base = serve(&[("/", 200, APP_HTML), ("/app.js", 200, APP_JS)]).await;
    let mut runs = Vec::new();
    // One visit takes the branch, the other the fallthrough.
    for url in [format!("{base}/?q"), format!("{base}/")] {
        page.start_coverage(CoverageOptions::default()).await?;
        page.goto(&url).await?;
        runs.push(page.stop_coverage().await?);
    }
    let first = runs[0].clone();
    let mut total = Coverage::default();
    for run in runs {
        total.merge(run);
    }
    assert_eq!(total.scripts.len(), 1);
    let app = script(&total, "/app.js");
    assert_eq!(hits(&app.lines, 3), Some(1));
    assert_eq!(hits(&app.lines, 5), Some(1));
    assert_eq!(app.functions[0].count, 2, "greet ran on both visits");
    assert!(total.summary().js_lines.covered > first.summary().js_lines.covered);

    let thresholds = CoverageThresholds {
        js_lines: Some(50.0),
        ..CoverageThresholds::none()
    };
    expect(&total).to_meet_thresholds(&thresholds)?;

    let strict = CoverageThresholds {
        js_functions: Some(100.0),
        css_rules: Some(10.0),
        ..CoverageThresholds::none()
    };
    let err = expect(&total).to_meet_thresholds(&strict).unwrap_err();
    let ErrorKind::Assertion(failure) = err.kind() else {
        panic!("{err}")
    };
    assert!(
        failure
            .message
            .contains("js.functions >= 100%: 1/2 (50.0%) (below)")
            && failure
                .message
                .contains("css.rules >= 10%: nothing measured"),
        "{}",
        failure.message
    );
    Ok(())
}

#[agito::test]
async fn a_debugger_statement_does_not_stop_the_page(page: Page) -> agito::Result<()> {
    let base = serve(&[(
        "/",
        200,
        "<!doctype html><script>window.ticks = 0; \
         setInterval(() => { window.ticks++; debugger; }, 5);</script>",
    )])
    .await;
    page.start_coverage(CoverageOptions::default()).await?;
    page.goto(&base).await?;
    let coverage = page.stop_coverage().await?;
    assert!(!coverage.scripts.is_empty());
    let before: i64 = page.evaluate("window.ticks").await?;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let after: i64 = page.evaluate("window.ticks").await?;
    assert!(after > before, "the page kept running: {before} -> {after}");
    Ok(())
}

#[agito::test]
async fn out_of_process_iframes_are_counted(page: Page) -> agito::Result<()> {
    // The outer page is served from 127.0.0.1 and embeds the same server as localhost.
    let base = serve(&[
        (
            "/",
            200,
            r#"<!doctype html><iframe id=f></iframe>
            <script>document.getElementById('f').src = 'http://localhost:' + location.port + '/inner';</script>"#,
        ),
        ("/inner", 200, "<!doctype html><button id=b onclick=clicked()>Go</button><script src=/inner.js></script>"),
        ("/inner.js", 200, "function clicked() {\n  document.body.dataset.clicked = 'yes';\n}\n"),
    ])
    .await;
    page.start_coverage(CoverageOptions::default()).await?;
    page.goto(&base).await?;
    let frame = page.frame_locator("#f");
    // Code the iframe runs while loading may be missed, as it can run before counting starts
    // there; a click comes after.
    frame.locator("#b").click().await?;
    expect(&frame.locator("body[data-clicked=yes]"))
        .to_be_attached()
        .await?;
    let coverage = page.stop_coverage().await?;
    let inner = script(&coverage, "/inner.js");
    assert!(inner.url.starts_with("http://localhost:"), "{}", inner.url);
    assert_eq!(inner.functions[0].name, "clicked");
    assert!(inner.functions[0].count >= 1);
    Ok(())
}

#[agito::test]
async fn counting_spans_a_cross_site_navigation(page: Page) -> agito::Result<()> {
    let base = serve(&[
        ("/a", 200, "<!doctype html><script src=/a.js></script>"),
        ("/a.js", 200, "document.title = 'a';\n"),
        ("/b", 200, "<!doctype html><script src=/b.js></script>"),
        ("/b.js", 200, "document.title = 'b';\n"),
    ])
    .await;
    let port = base.rsplit(':').next().unwrap();
    page.start_coverage(CoverageOptions::default()).await?;
    page.goto(&format!("{base}/a")).await?;
    expect(&page).to_have_title("a").await?;
    page.goto(&format!("http://localhost:{port}/b")).await?;
    expect(&page).to_have_title("b").await?;
    let coverage = page.stop_coverage().await?;
    let b = script(&coverage, "/b.js");
    assert_eq!(hits(&b.lines, 1), Some(1));
    Ok(())
}

#[agito::test]
async fn coverage_starts_once_and_stops_once(page: Page) -> agito::Result<()> {
    let err = page.stop_coverage().await.unwrap_err();
    assert!(err.to_string().contains("not being counted"), "{err}");
    page.start_coverage(CoverageOptions::default()).await?;
    let err = page
        .start_coverage(CoverageOptions::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already"), "{err}");
    page.stop_coverage().await?;
    let err = page
        .start_coverage(CoverageOptions {
            js: false,
            css: false,
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("at least one"), "{err}");
    Ok(())
}

fn counting() -> ContextOptions {
    ContextOptions {
        coverage: Some(CoverageOptions::default()),
        ..Default::default()
    }
}

#[agito::test]
async fn a_context_counts_every_page_and_adds_them_up(browser: Browser) -> agito::Result<()> {
    let base = serve(&[("/", 200, APP_HTML), ("/app.js", 200, APP_JS)]).await;
    let context = browser.new_context(counting()).await?;
    let first = context.new_page().await?;
    first.goto(&format!("{base}/?q")).await?;
    expect(&first).to_have_title("hi agito").await?;
    // The context's counting is its own: the page is free for `start_coverage`.
    assert!(!first.is_counting_coverage());
    first.close().await?;
    assert_eq!(
        hits(&script(&context.coverage(), "/app.js").lines, 3),
        Some(1),
        "a closed page is added at once"
    );

    let second = context.new_page().await?;
    second.goto(&base).await?;
    expect(&second).to_have_title("nobody").await?;
    context.close().await?;

    let total = context.coverage();
    let app = script(&total, "/app.js");
    assert_eq!(
        hits(&app.lines, 3),
        Some(1),
        "the branch ran on the first page"
    );
    assert_eq!(
        hits(&app.lines, 5),
        Some(1),
        "the fallthrough on the second"
    );
    assert_eq!(hits(&app.lines, 10), Some(2));
    let greet = app.functions.iter().find(|f| f.name == "greet").unwrap();
    assert_eq!(greet.count, 2);

    let plain = browser.new_context(ContextOptions::default()).await?;
    plain.new_page().await?.goto(&base).await?;
    plain.close().await?;
    assert!(plain.coverage().is_empty(), "off unless asked for");
    Ok(())
}

#[agito::test]
async fn start_coverage_takes_over_from_the_context_and_hands_back(
    browser: Browser,
) -> agito::Result<()> {
    let base = serve(&[("/", 200, APP_HTML), ("/app.js", 200, APP_JS)]).await;
    let context = browser.new_context(counting()).await?;
    let page = context.new_page().await?;
    page.goto(&base).await?;

    page.start_coverage(CoverageOptions::default()).await?;
    assert!(page.is_counting_coverage());
    page.goto(&format!("{base}/?q")).await?;
    expect(&page).to_have_title("hi agito").await?;
    let mine = page.stop_coverage().await?;
    assert!(!page.is_counting_coverage());
    let app = script(&mine, "/app.js");
    assert_eq!(hits(&app.lines, 3), Some(1));
    assert_eq!(
        hits(&app.lines, 5),
        Some(0),
        "the first visit was the context's"
    );
    let error = page.stop_coverage().await.unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::InvalidArgument(_)),
        "{error}"
    );

    // Counting is back with the context.
    page.goto(&base).await?;
    expect(&page).to_have_title("nobody").await?;
    context.close().await?;
    let total = context.coverage();
    let app = script(&total, "/app.js");
    assert_eq!(
        hits(&app.lines, 3),
        Some(1),
        "the caller's run is in the total"
    );
    assert_eq!(hits(&app.lines, 5), Some(2), "before and after it too");
    Ok(())
}
