# Command line

The `agito` command comes from the `agito-cli` crate:

```sh
cargo install agito-cli
```

Every command takes `--help`.

## agito install

Downloads [Chrome for Testing](https://developer.chrome.com/blog/chrome-for-testing) into the
browser cache, `~/.agito/browsers`, and makes it the browser agito launches.

```sh
agito install [--revision BUILD] [--path DIR]
```

| Option | Default | Meaning |
|---|---|---|
| `--revision BUILD` | `stable` | Which build: a version (`131.0.6778.85`), a milestone (`131`, its newest build), a Chromium revision (`1368529`), or a channel (`stable`, `beta`, `dev`, `canary`) |
| `--path DIR` | `~/.agito/browsers` | Install somewhere else. The launcher only looks in the default place, so point `AGITO_EXECUTABLE_PATH` at a build installed elsewhere. |
| `--channel` | `chromium` | Only `chromium` is downloaded. Chrome and Edge are found where their own installers put them. |

A build already in the cache is not downloaded again; installing it makes it the one agito
launches. Builds exist for Linux (x64 and Arm), macOS (Intel and Apple silicon) and Windows.

## agito run

Builds the tests with cargo and runs them, with sharding, retries, quarantine and reports.
See [agito run](../running/agito-run.md).

```sh
agito run [OPTIONS] [CARGO_ARGS]... [-- TEST_ARGS...]
```

| Option | Meaning |
|---|---|
| `--shard INDEX/TOTAL` | Run one of `TOTAL` disjoint parts of the suite, such as `2/4` |
| `--workers N\|auto` | Tests run at once in each binary; `auto`, the default, is one per CPU |
| `--reporter SPEC` | Write a report: `junit:PATH` or `html:PATH`. Repeatable. The console report is always shown. |
| `--retries N` | Re-run a failed test up to `N` more times; one that then passes is flaky. Default 0. |
| `--fail-on-flaky` | Fail the run if any test is flaky |
| `--quarantine FILE` | A file of full test names, one per line, whose failures do not fail the run |
| `--flaky-history FILE` | Add this run's results to a JSON history of each test's runs, failures and flaky passes |
| `--a11y off\|warn\|enforce` | Audit every page tests visit for accessibility: report violations, or also fail the tests that leave them. Overrides the configuration. |
| `--coverage` | Count code coverage in every `#[agito::test]`, print the run's total, and fail the run when it misses a threshold in the configuration |
| `--coverage-report SPEC` | Write a coverage report, turning coverage on: `html:DIR`, `cobertura:PATH` or `json:PATH`. Repeatable. Replaces the configuration's `coverage.reporters`. |

`CARGO_ARGS` go to `cargo test --no-run`: `-p`, `--workspace`, `--features`, `--release`,
`--manifest-path` and so on. `TEST_ARGS`, after `--`, select tests: name patterns,
`--exact`, `--skip PATTERN`, `--ignored` and `--include-ignored`.

The [`run` section](configuration.md#run) of `agito.config.json` sets defaults for these, which
the options override.

It exits with status 0 when every test that is not quarantined passed, and coverage, when
counted, met its thresholds.

## agito shard merge

Merges the JUnit reports of a sharded run. See [Continuous integration](../running/ci.md#sharding-over-several-machines).

```sh
agito shard merge FILES... [--expect N] [--output SPEC]...
```

| Option | Meaning |
|---|---|
| `FILES` | The shards' JUnit reports. A pattern such as `results/shard-*.xml` is expanded even when the shell does not (Windows). |
| `--expect N` | Fail unless the files are shards 1 to `N`, each exactly once |
| `--output SPEC` | Write the merged report: `junit:PATH` or `html:PATH`. Repeatable. |

It prints the combined totals and failures, and exits with a failure status when a test failed
or a shard check failed.

## agito screenshot

Saves a screenshot of a page.

```sh
agito screenshot URL [OPTIONS]
```

| Option | Default | Meaning |
|---|---|---|
| `URL` | | A URL, a local HTML file, or a host name (http for `localhost`, https otherwise) |
| `-o, --output PATH` | `screenshot.png` | Where to save it. The extension picks the format: `.png`, `.jpg`/`.jpeg` or `.webp`. |
| `--full-page` | | Capture the whole scrollable page, not only the viewport |
| `--width N`, `--height N` | 1280, 720 | The viewport, in CSS pixels |
| `--quality N` | | JPEG or WebP quality, 0 to 100 |
| `--wait-until STATE` | `load` | When the page counts as loaded: `load`, `domcontentloaded`, `networkidle` or `commit` |
| `--timeout SECONDS` | 60 | How long the page may take to load |
| `--delay SECONDS` | 0 | Wait after loading, for animations or late content |
| `--hide-banners` | | Remove cookie-consent and privacy banners first |

Scrollbars are hidden, so they do not appear in the capture. A page that answers with an HTTP
error is still captured, with a warning; one that cannot load is an error.

## agito pdf

Saves a page as a PDF. It takes the same `URL`, `--wait-until`, `--timeout`, `--delay` and
`--hide-banners` as `agito screenshot`, and:

| Option | Default | Meaning |
|---|---|---|
| `-o, --output PATH` | `output.pdf` | Where to save it |
| `--width N` | 1440 | The viewport width, which decides the page's responsive layout |
| `--landscape` | | Print in landscape |
| `--background` | | Print background colours and images, which browsers leave out of print by default |

## agito mcp

Serves a [Model Context Protocol](../mcp.md) server over stdio, so AI agents can drive a
browser. Its options are listed in [Driving a browser from an AI agent](../mcp.md#options).

```console
claude mcp add agito -- agito mcp
```

## agito record

Opens a browser window, records what you do in it, and writes an `#[agito::test]` function,
with a selector manifest next to it. See [Recording a test](../writing/recording.md).

```sh
agito record [--url URL] [-o PATH] [--test-name NAME]
```

| Option | Default | Meaning |
|---|---|---|
| `--url URL` | | The page to start on: a URL, a local HTML file, or a host name. Without it the window opens blank. |
| `-o, --output PATH` | `recorded_test.rs` | Where to write the test. The manifest goes next to it, as `<name>.selectors.json`. |
| `--force` | | Overwrite the output and its manifest if they exist |
| `--test-name NAME` | `recorded_scenario` | The generated function's name |
| `--preserve-timing` | | Wait between steps as long as you did |
| `--connect ENDPOINT` | | Record in a running browser (`ws://...`, `wss://...` or `http://host:port`), in its own profile and logins, instead of launching one |
| `--width N` | 1280 | The viewport width |
| `--height N` | 720 | The viewport height |

Press Enter in the terminal, close the window, or press Ctrl+C to stop recording.

## agito codegen

Opens pages and writes a page object for each: a struct with a `Locator` method per element
and a method per form, with a selector manifest next to it. See
[Generating page objects](../writing/generating-page-objects.md).

```sh
agito codegen [URL...] [-o DIR] [--scope SELECTOR] [--selector-priority LIST]
```

| Option | Default | Meaning |
|---|---|---|
| `URL...` | | The pages: URLs, local HTML files, or host names |
| `-o, --output DIR` | `.` | The directory to write to. Each page object goes in a file named for its struct, with `<name>.selectors.json` next to it |
| `--force` | | Overwrite page objects and manifests that exist |
| `--selector-priority LIST` | | Selector strategies to try first, comma-separated, such as `role,data-testid,text,css` |
| `--scope SELECTOR` | | Only analyze inside the element this CSS selector matches |
| `--detect-listeners` | | Also find elements made interactive by script, through their event listeners |
| `--timeout MS` | 30000 | How long to wait for each page to load |
| `--connect ENDPOINT` | | Use a running browser (`ws://...`, `wss://...` or `http://host:port`). With no URL, its active tab is analyzed |
| `--headed` | | Show the browser, and wait for Enter before analyzing each page |

Without a URL, `--connect` or `--headed` is needed.

## agito check-selectors

Finds the locator calls in Rust sources, checks that each still finds one element on its
page, and suggests repairs for those that find none from their selector manifests. See
[Checking selectors](../writing/checking-selectors.md).

```sh
agito check-selectors [PATH...] [--manifest FILE] [--base-url URL] [--fix] [--ci]
```

| Option | Default | Meaning |
|---|---|---|
| `PATH...` | `tests` | Rust files, or directories to search for them |
| `--manifest FILE` | | A selector manifest giving each recorded selector's page and element. Repeatable. The manifest next to each source file is read anyway |
| `--base-url URL` | | The page to check the calls in that no manifest lists: a URL, a local HTML file, or a host name. Without it they are skipped |
| `--fix` | | Write the high-confidence repairs into the sources, and update the manifests |
| `--no-backup` | | With `--fix`, do not copy each changed file to `<file>.bak` first |
| `--ci` | | Fail when a selector is broken and was not fixed |
| `--json FILE` | | Also write the results as JSON |
| `--timeout MS` | 30000 | How long to wait for each page to load |

Without `--ci`, it succeeds whatever it finds. With neither a manifest nor `--base-url`, it
fails, having no page to check in.

## Browser selection

`agito screenshot`, `agito pdf`, `agito mcp`, `agito record`, `agito codegen` and `agito check-selectors` launch a browser the way tests do: from
[`agito.config.json`](configuration.md) and `AGITO_*` variables, then the browser `agito
install` installed, then Chrome, Edge or Chromium.
