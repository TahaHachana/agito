# Coverage

agito counts which JavaScript runs and which CSS rules apply while a test uses a page, and
carries that back through source maps to the files you wrote.

```rust,ignore
use agito::coverage::CoverageOptions;

page.start_coverage(CoverageOptions::default()).await?;
page.goto("https://shop.test/").await?;
page.get_by_role("button", Some("Add to cart")).click().await?;
let coverage = page.stop_coverage().await?;

let summary = coverage.summary();
println!("JS lines {}, functions {}", summary.js_lines, summary.js_functions);
println!("CSS rules {}", summary.css_rules);
```

Start before navigating: code that ran before `start_coverage` is not counted.

## What is counted

| | From | Unit |
|---|---|---|
| `scripts` | V8's precise block coverage | ranges with execution counts, functions, lines |
| `stylesheets` | the browser's rule-usage tracking | style rules, used or not |
| `original_files` | source maps | lines |

- **JavaScript** is counted by block, so a branch that never ran is uncovered even inside a
  function that did. Each `ScriptCoverage` has its `source`, its `ranges` (in order, without
  overlaps, each with how many times it ran), its `functions` with their call counts, and its
  `lines`.
- **CSS** reports every style rule of each stylesheet, and whether it applied to some element.
  Rules inside `@media`, `@supports` and the other grouping rules count, and so do nested
  rules. `@font-face` and `@keyframes` hold no style rules.
- **Lines** are the lines that hold code. A line's `hits` is the highest count of the code on
  it, so a line is covered when any of it ran. Blank lines do not count.

Offsets are byte offsets into the file's `source`, so `&script.source[r.start..r.end]` is the
code a range covers.

A `<style>` element or an inline `<script>` is named by its document's URL. A script with no
URL at all, such as `eval` code or the scripts agito itself runs in the page, is left out
unless `include_anonymous` is set:

```rust,ignore
page.start_coverage(CoverageOptions {
    css: false,              // JavaScript only
    include_anonymous: true, // keep eval code too
    ..Default::default()
})
.await?;
```

## Source maps

When a script or stylesheet ends with a `sourceMappingURL` comment, its coverage is also
carried back to the files the map points into, as `original_files`. Each original line takes
the highest count of the generated code mapped to it.

- A map in a `data:` URL is read in place.
- A map over http(s) is fetched by the browser, with the page's cookies.
- A map next to a page opened from disk (`file:`) is read from disk.

An original file's `path` is a URL where it can be resolved: relative paths are resolved
against the map's `sourceRoot` and the map's own URL. Paths that are URLs already, such as
`webpack:///src/cart.ts`, stay as they are. `source` holds the file's text when the map
includes it (`sourcesContent`). A map that cannot be fetched or read is skipped, and the
generated file is still reported. Index maps, the ones with `sections`, are not supported.

## Adding runs up

`Coverage::merge` adds another coverage in. Scripts and stylesheets are matched by URL and
text, and original files by path. Counts are added up, and a rule is used if it was in either:

```rust,ignore
let mut total = Coverage::default();
for url in ["https://shop.test/", "https://shop.test/cart"] {
    page.start_coverage(CoverageOptions::default()).await?;
    page.goto(url).await?;
    total.merge(page.stop_coverage().await?);
}
```

`retain` keeps only the files you care about:

```rust,ignore
total.retain(|url| url.starts_with("https://shop.test/"));
```

A `Coverage` serializes with serde, so runs can be written out and merged later.

## Thresholds

`CoverageThresholds` sets the least share, from 0 to 100, that each total must reach:

```rust,ignore
use agito::coverage::CoverageThresholds;
use agito::expect;

expect(&total).to_meet_thresholds(&CoverageThresholds {
    js_lines: Some(80.0),
    js_functions: Some(70.0),
    css_rules: Some(50.0),
    ..CoverageThresholds::none()
})?;
```

`original_lines` sets a threshold on the original files. The assertion checks once, since a
coverage does not change, and lists each threshold missed:

```text
Assertion to_meet_thresholds failed. Expected: js.lines >= 80%, css.rules >= 50%.
Received: css.rules >= 50%: 3/9 (33.3%) (below).
```

A threshold on something not measured fails: a CSS threshold when no stylesheet was counted
usually means coverage was not collected as intended. `thresholds.checks(&summary)` returns
each check without failing.

## Across a test run

To know what a whole suite covers, let every test count, rather than starting and stopping
coverage in each. `agito run --coverage` does that and reports the run's total (see
[agito run](../running/agito-run.md#coverage)):

```sh
agito run --coverage --coverage-report html:target/coverage
```

With coverage on, each `#[agito::test]`'s context counts every page it opens, from when the
page opens until it closes, including popups. When the test ends its coverage is filtered by
the `include` and `exclude` patterns of the [`coverage` configuration](../reference/configuration.md#coverage)
and written as JSON, which `agito run` adds up. Under plain `cargo test`, `"enabled": true`
(or `AGITO_COVERAGE=1`) has each test write its file to `target/agito-coverage`, where
`Coverage::merge` can add them up.

A test that calls `start_coverage` itself still can: what the context counted so far is kept,
the test's own run takes over until `stop_coverage`, and then the context counts again. The
test's run is in the total too.

Outside the harness, `ContextOptions::coverage` does the same for any context, and
`context.coverage()` returns the total of the pages counted so far. A page is added when it
closes, so read it after closing the context:

```rust,ignore
let context = browser
    .new_context(ContextOptions {
        coverage: Some(CoverageOptions::default()),
        ..Default::default()
    })
    .await?;
let page = context.new_page().await?;
page.goto("https://shop.test/").await?;
context.close().await?;
let coverage = context.coverage();
```

A page that closes itself, such as a popup calling `window.close()`, is gone before its
coverage can be read, and is not counted. Neither is code a popup runs before agito attaches
to it.

## Limits

- **Navigations:** counting spans a page's navigations, cross-site ones included. A script
  the browser has already let go of when coverage stops may be missing, such as one from a
  document navigated away from.
- **Out-of-process iframes:** cross-site iframes are counted while they stay attached. Code
  one runs while it loads can run before counting starts there, so it may be missed.
- **Workers:** service workers and web workers are not counted.
- **Debugger:** `debugger` statements do not pause the page while coverage stops.
