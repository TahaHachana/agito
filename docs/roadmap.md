# Roadmap: porting Motus to Rust

agito is a port of Motus, a .NET browser automation and testing framework of about 54k lines.
Motus drives Chromium over the Chrome DevTools Protocol (CDP) and Firefox over WebDriver BiDi,
with no driver process in between. Every built-in feature (selector strategies, lifecycle
hooks, wait conditions, reporters) registers through the same plugin API third parties use.

The goal is a port written as idiomatic Rust rather than translated line by line, delivered
in phases. Parity with Motus is the destination, but the order of work puts first what makes
agito usable by others. This document records the decisions and that order.
[parity.md](parity.md) tracks the details: what maps to what, known gaps, and deliberate
behavior differences.

## Decisions

- **Scope:** parity in phases, ordered by what makes agito usable by others rather than by
  phase number (see [Order of work](#order-of-work)). Each phase ends green in CI.
- **Test integration:** an `#[agito::test]` attribute that runs under plain `cargo test`. The
  Motus MSTest, NUnit and xUnit adapters are not ported.
- **Analyzers:** the Roslyn analyzers are not ported. Rust covers the important ones:
  - Futures are `#[must_use]`, so an unawaited call warns (MOT001).
  - `Locator` is `#[must_use]`, so an unused locator warns (MOT005).
  - Dropping the last `Browser` handle kills a browser agito launched (MOT004).
  - The rest (fixed sleeps, fragile selectors, legacy prefixes, unwaited navigations) are
    documentation, or a later optional lint.
- **Protocols:** CDP for Chromium browsers. Firefox over WebDriver BiDi (phase 5) is deferred
  until there is demand for it; see [Phase 5](#phase-5-firefox--webdriver-bidi-deferred) for
  why.
- **Recorder and codegen output:** Rust code.
- **Configuration:** agito's own names only: `agito.config.json` and `AGITO_*` variables, with
  no fallback to Motus's files.
- **Toolchain:** edition 2024, a recent stable Rust (`rust-version` in `Cargo.toml`).
- **License:** MIT, as Motus.

## Architecture as built

1. **CDP is the internal language.** The engine speaks CDP method names through a `Session`
   trait: `send_raw`, plus a typed `send` and `subscribe` on `dyn Session`. Firefox, when it
   comes, plugs in behind the same trait through a CDP-to-BiDi translation layer, as in Motus.
   `Capabilities` plus `capabilities::require*` give clear errors for features a transport
   lacks.
2. **Generated protocol types are actually used.** `cargo xtask codegen` turns the vendored
   `browser_protocol.json` and `js_protocol.json` into checked-in serde types
   (`crates/agito-protocol/src/cdp`). Each command implements `Command` and each event
   implements `Event`. Motus generated bindings too, but the engine never used them; it
   hand-wrote about 237 records instead. CI fails when the bindings are stale.
   `protocol/VERSION` records the `devtools-protocol` npm release vendored, and
   `cargo xtask update-protocol` moves to another.
3. **Concrete handles, no abstractions crate.**
   - `Browser`, `BrowserContext`, `Page`, `Frame`, `Locator`, `ElementHandle`, `Request`,
     `Response`, `Route`, `Download` and `FileChooser` are cheap, `Arc`-backed handles.
   - `Frame` is just a page and a frame id; the page owns the frame table, so there are no
     reference cycles.
   - Plugin traits (`Plugin`, `SelectorStrategy`, `LifecycleHook`) are object-safe
     `async_trait`s. The built-in selectors register through the same `PluginContext`.
4. **Concurrency.**
   - Everything runs on tokio. Each connection has one receive loop.
   - Pending commands wait on a oneshot channel, with a 60s timeout. Once the connection
     drops, later commands fail at once.
   - Each event subscription gets its own unbounded channel. One channel can serve several
     event names, which keeps their wire order.
   - `#[agito::test]` runs every test on one process-wide runtime, so a browser shared by a
     test binary outlives any single test.
5. **New pages start paused.**
   - Browser-level `Target.setAutoAttach` with `waitForDebuggerOnStart` attaches every new page
     before it runs, whether it came from `new_page` or a popup.
   - agito applies the context's emulation, init scripts and routes in one ordered batch that
     ends by resuming the page.
   - Each page opens in its own window, so no page is ever a hidden background tab, which
     would not render.
6. **Frames.**
   - Out-of-process iframes are auto-attached per page, and their sessions are tracked
     alongside the page's own.
   - Pointer actions compute page coordinates from each `<iframe>`'s content box up the chain.
   - `FrameLocator` finds its iframe again on every use, so it survives reloads.
7. **Errors.** A single `agito::Error` wraps an `ErrorKind` that mirrors Motus's exception
   hierarchy. `Error::is_browser_lost()` is the one check the test harness retries on.
8. **Plugin discovery.** `#[agito::plugin]` registers a plugin at link time through
   `inventory`. Plugins can also be passed explicitly in `LaunchOptions::plugins`.
9. **Injected JavaScript.** The page scripts live in `crates/agito/js/*.js`, loaded with
   `include_str!`. They are ported from Motus with fixes, which parity.md lists.
10. **Launching.**
    - On Unix the launcher uses `--remote-debugging-pipe`, with fds 3 and 4 wired through
      `/bin/sh` rather than unsafe code, so the browser dies with the process. Elsewhere it
      uses a WebSocket port.
    - Chromium runs with `--no-sandbox` by default, as Playwright does. CI runners, containers
      and downloaded browsers often cannot start its sandbox.
    - Temporary profiles are removed on close. Profiles left by crashed test binaries are swept
      on the next launch.

## Workspace

```
crates/
  agito-protocol/   generated CDP types (+ BiDi types in phase 5)
  agito/            the engine: transport, launch, browser/context/page/frame, locator,
                    selectors, input, network, files, plugins, expect, config, harness
  agito-macros/     #[agito::test], #[agito::plugin]
  agito-mcp/        the MCP server behind `agito mcp`
  agito-recorder/   recording: action capture, selector inference, test emission, manifests
  agito-cli/        the `agito` binary: install, screenshot, pdf, run, shard merge, mcp,
                    record
samples/
  agito-samples/    page objects and tests ported from Motus.Samples
xtask/              cargo xtask codegen [--check], cargo xtask update-protocol
scripts/publish.sh  release: checks, package, publish in order, tag
```

Planned crate: `agito-runner`, for the visual runner.

The test harness lives in `agito::harness`, not in a separate `agito-test` crate as first
planned. That way the attribute can be used as `#[agito::test]`.

## Phases

| Phase | Scope | Status |
|---|---|---|
| 0 | Workspace, CI, protocol codegen | Done (0.1.0) |
| 1 | Transport: sockets, CDP connection, sessions, capabilities, fake socket, protocol log | Done |
| 2 | Launch and connect, browser/context/page, frames, input, handles, config | Done for Chromium |
| 3 | Plugins, selectors, locators, network/routing/HAR, dialogs, popups, uploads, downloads | Done |
| 4 | `expect`, `#[agito::test]`, samples | Done; smaller gaps remain |
| 5 | Firefox over WebDriver BiDi | Deferred until there is demand |
| 6 | Accessibility, performance, coverage, tracing, video | Done |
| 7 | CLI | Done |
| 8 | Recorder, codegen, check-selectors | Done; `check-selectors --interactive` comes with phase 10 |
| 9 | MCP server | Done |
| 10 | Visual runner | Not started |

Releases: 0.1.0 covered phases 0-4 (MVP); 0.2.0 added iframes and network; 0.3.0 added
popups, uploads and downloads, the CLI (phase 7), the protocol update and the book; 0.4.0
added the MCP server (phase 9), phase 6's audits and artifacts, and `agito run` settings in
`agito.config.json`.

### Order of work

The priority is making agito usable by others, so the work goes in this order rather than by
phase number:

1. **Ship 0.3.0, with documentation.** Done. The book (`book/`) is written and deploys to GitHub
   Pages from `main`. Merge the CLI work, check that `agito run` and `agito install` pass CI on
   macOS and Windows (until now they have only run on Linux), and release, including the first
   `agito-cli`. CI's browser tests run through `agito run`, so it is exercised on every
   push, and its JUnit and HTML reports are kept as an artifact.
2. **The gaps users hit first:** done. Storage state (reusing a login), the `has` /
   `has_not` filters, the protocol log, and the role and accessible-name assertions.
3. **Phase 6's accessibility layer:** done. Audits (`page.audit_accessibility`,
   `to_pass_accessibility_audit`), the automatic audit hook with warn and enforce modes, and
   `agito run --a11y`. The accessibility tree next serves the snapshot format the MCP server
   reproduces.
4. **Phase 9, the MCP server:** done. In increments:
   - A, done: the `agito-mcp` crate and `agito mcp` over stdio, the snapshot format with
     refs, and the core tools (navigation, snapshot, screenshot, element actions, waits,
     `evaluate`, tabs, `browser_status`).
   - B, done: action reports and the settle wait, dialogs, console and network logs, frames
     (frame-prefixed refs, `frame_list`, `frame_select`), `audit_accessibility` and
     `handle_dialog`. `get_performance` came with phase 6's performance metrics, and
     `generate_pom` with phase 8's code generation.
   - C, done: the `--caps` groups: coordinates, contexts and routing. Recording follows
     tracing and video.
   - D, done: streamable HTTP with a bearer token, client roots for `upload_files`, and
     `--connect` / `browser_attach` on `Browser::default_context`. The output directory
     came with the recording group, in phase 6's increment C.
5. **The rest of phase 6:** done. Performance, tracing and video, then coverage in two
   increments:
   - A, done: collection (`page.start_coverage` / `stop_coverage`), merging, source-map
     remapping and thresholds (`to_meet_thresholds`).
   - B, done: coverage in the harness and `agito.config.json`, `agito run --coverage` with
     its console, HTML and Cobertura reports, and thresholds failing the run.

   Then phases 8 and 10.
6. **Phase 8,** in increments:
   - A, done: the `agito-recorder` crate. Action capture (the injected script, reporting
     through `Page::expose_function`, and the input state machine), selector inference,
     DOM fingerprints, Rust test emission and the selector manifest, and `agito record`.
     The engine gained exposed functions and the `on_frame_navigated`, `on_dialog_closed`
     and `on_close` events on the way.
   - B, done: page analysis, the page-object emitter and `agito codegen`, and the MCP
     `generate_pom` tool. The engine gained `ElementHandle::event_listener_types` for
     `--detect-listeners`.
   - C, done: `agito check-selectors`: find the locator calls with `syn`, check them against
     live pages, suggest repairs from the manifests' fingerprints, and write the sure ones by
     span-based rewrites. Its `--interactive` review waits for the visual runner.
7. **Phase 5, Firefox,** when someone needs it.

Parked unless CI shows it: Chrome for Testing 158 sometimes crashes during a run (SIGTRAP,
about once in 50-100 runs of the `browser` test binary). The harness relaunches the browser
and re-runs the affected tests, at about 10s per crash. What triggers it is not known.

### Remaining in phases 1-4

The first four items are step 2 of the [order of work](#order-of-work).

- **Context state:** permissions, geolocation and HTTP credentials. Storage state (to reuse a
  login) and exposed functions are done.
- **Input:** touch, natural mouse motion, and the cursor overlay.
- **Browser management:** a browser pool, a heartbeat that notices frozen browsers, and
  signal handlers.
- **Connecting:** done. `Browser::default_context` takes over the tabs already open in a
  browser agito connects to.
- **Harness options:** `launch = fn`. `perf_budget(...)` and failure tracing are done.
- **Windows:** killing the shared test browser at process exit.

### Phase 5: Firefox / WebDriver BiDi (deferred)

Deferred because Motus's own Firefox support is a basic tier, so porting it costs a lot for
little. Its BiDi layer (about 2,800 lines) registers 42 CDP commands, 19 of them no-ops, against
roughly 100 the engine uses, and is tested by 32 integration tests. By Motus's own docs, on
Firefox:

- `GetByRole` and everything else built on the accessibility tree throws `NotSupported`.
- `page.Frames` holds only the main frame.
- MCP snapshots are unavailable, so agents fall back to screenshots and coordinates.
- Coverage is empty and focus emulation does not apply.
- Typing presses keys off the US layout one by one, and keys such as CapsLock throw.
- `motus install --channel firefox` downloads only on Windows.

The plan, when it comes:

- Port `BiDiTransport` and `BiDiSession`.
- Port the CDP-to-BiDi translation registry (about 23 real translations) and the event map.
- Port the script-value and key conversions.
- Port `FirefoxArgs`, the profile manager and the stderr endpoint reader.
- Port the Firefox-tagged integration tests.
- Features without a BiDi equivalent (the accessibility tree, coverage, tracing) report
  `NotSupported` through the capability guards.

### Phase 6: audits and artifacts

- **Accessibility:**
  - Done: the accessibility-tree query (`page.accessibility_snapshot`), the collectors, the
    WCAG contrast calculator, the nine rules and `page.audit_accessibility` across a page's
    frames, `to_pass_accessibility_audit`, and custom rules through plugins.
  - Done too: the audit hook, which audits after navigations and actions in warn or enforce
    mode with skippable rules, set in `agito.config.json`; the harness failing an
    `#[agito::test]` in enforce mode; and `agito run --a11y` reporting violations.
- **Performance:** done. `page.performance_metrics()` reads buffered entries on demand, so
  no collector needs installing; budgets from code, the test attribute or the config; and the
  LCP/FCP/TTFB/CLS/INP assertions.
- **Coverage:** done.
  - `page.start_coverage` / `stop_coverage` count JS by block (V8's precise coverage, with
    execution counts, functions and lines) and CSS by rule. Out-of-process iframes are
    counted, and counting spans navigations.
  - Source maps are read from `data:` URLs, fetched by the browser over http(s), or read
    from disk, and coverage is carried through them to the original files, line by line.
  - `Coverage::merge`, `retain`, `CoverageThresholds` and `to_meet_thresholds`.
  - Across a test run: `ContextOptions::coverage` counts every page of a context, which
    the harness turns on from the `coverage` section of `agito.config.json`, writing each
    test's coverage, filtered by URL patterns, for `agito run --coverage` to add up. The
    runner prints each file and the totals, writes HTML, Cobertura and JSON reports, and
    fails the run on a missed threshold.
  - Left for later: merging the coverage of a sharded run (each shard can write
    `json:<path>` today), and workers.
- **Tracing:** done, as a per-context test timeline rather than Motus's Chrome performance
  trace, which Chrome allows once per browser at a time: `trace.json` is agito's event log,
  with `har.json` and screenshots, and the Chrome timeline is the opt-in `chrome-trace.json`.
  Failure tracing (`failure.trace`) is in the harness and `agito run`'s reports.
- **Video:** done. Screencast frames written by an MJPEG/AVI writer that keeps real time,
  per page or for every page of a context.

### Phase 7: CLI (`agito`)

- **`install`:** done for Chrome for Testing. `--revision` takes a version, milestone,
  Chromium revision or channel. It writes the `~/.agito/browsers` markers the launcher reads.
  Installing Firefox comes with phase 5.
- **`screenshot` and `pdf`:** done.
- **`update-protocol`:** done, as `cargo xtask update-protocol` rather than an `agito`
  subcommand. It rewrites the bindings checked into this repository, so it only works in an
  agito checkout; the published CLI would have nothing to act on. It fetches a
  `devtools-protocol` release from npm, checks its sha512, shows what changed per domain
  (commands, events and types added, removed or redefined), regenerates the bindings and runs
  `cargo check`. `--dry-run` only shows the differences.
- **`run`:** first increment done.
  - It builds with `cargo test --no-run --message-format json`, then runs the test binaries
    itself, as cargo-nextest does, rather than running `cargo test`. That ties each result
    to its binary, lets a failed test be re-run alone, and makes a shard an exact list of
    tests. Binaries run with cargo's working directory, `CARGO_MANIFEST_DIR` and library
    path. Doctests are not run, as in nextest.
  - Results come from libtest's output, for every test. `#[agito::test]`s also write a JSON
    record when `AGITO_RESULTS_DIR` is set, which adds durations, messages, the failure
    screenshot and quarantine.
  - When a binary dies, the tests it left unreported are re-run one at a time, so the crash
    is pinned on the test that caused it.
  - Done: filters, `--shard`, `--workers`, `--retries` (a pass on a retry is flaky),
    `--quarantine <file>` and `#[agito::test(quarantine = "reason")]`, `--fail-on-flaky`,
    `--flaky-history`, console, JUnit and HTML reports, and `--coverage` with its
    console, HTML, Cobertura and JSON reports.
  - Done: `run` settings in `agito.config.json`, which the options override.
- **`shard merge`:** done. It merges the shards' JUnit reports by test, checks with
  `--expect N` that shards 1 to N are each there once, and writes JUnit or HTML. The JUnit
  report keeps what a merge reads back as properties (shard, quarantine, attempts), and an
  empty shard writes an empty suite so its shard is on record.
- Motus's TRX reporter is not ported, since TRX is a .NET format.

### Phase 8: recorder and codegen

- Ports from Motus:
  - action capture: the injected script, the binding channel and the input state machine
  - selector inference, using the registered strategies in priority order
  - page analysis
- **`agito record`** emits an `#[agito::test]` function.
- **`agito codegen`** emits a page-object struct with `Locator` accessors and form helpers.
- Both write a selector manifest with DOM fingerprints.
- **`check-selectors`** finds selector literals in Rust sources with `syn`, checks them
  against live pages, and fixes them by span-based rewrites.

### Phase 9: MCP server

- `agito-mcp`, built on `rmcp`.
- Ports every Motus tool and the opt-in `--caps` groups: coordinates, recording, contexts,
  routing.
- Ports the accessibility snapshot format exactly: ref rules, folding, frame-prefixed refs.
- Ports the session, dialog, console and network services and the security policy.
- Transports:
  - stdio
  - streamable HTTP, with a browser per MCP session and a bearer token. It refuses a
    non-loopback address without a token.
- `agito mcp` takes the same flags as `motus mcp`.

### Phase 10: visual runner

- An axum server with WebSocket and embedded static assets, replacing Motus's Blazor UI.
- Views:
  - a test explorer (from `cargo test -- --list`)
  - a live browser view, streamed from tests
  - a timeline and step debugger
  - console and coverage panels
  - visual regression (pixel diff)
  - trace viewer, JUnit viewer, and interactive selector repair

## Testing

- **Unit tests** run against `agito::testing::FakeSocket` (feature `testing`), with no
  browser.
- **Integration tests** drive a real Chrome or Chromium behind the `integration` feature:

  ```
  cargo test -p agito -p agito-samples -p agito-cli -p agito-mcp \
    --features agito/integration,agito-samples/integration,agito-cli/integration,agito-mcp/integration
  ```

  Pages come from `set_content`, `data:` URLs, and a small local HTTP server in
  `crates/agito/tests/common`. Cross-origin iframes use `localhost` against `127.0.0.1`,
  which Chrome treats as different sites.
- **CI** runs formatting, clippy, the codegen check and unit tests on Linux, macOS and
  Windows, then the browser tests on Linux.
- **Not ported:** Motus's DLL-isolation fixtures, analyzer tests, and test-framework adapter
  tests.

## Verification per phase

- Unit tests, browser tests, clippy with `-D warnings`, and the codegen check all pass.
- New browser tests pass several runs in a row before merging. Flaky tests get a root cause,
  not a retry.
- parity.md is updated: the mapping table, gaps and behavior differences.
- Later phases add end-to-end checks:
  - `agito run` producing JUnit and HTML reports for the samples
  - `agito record` and `agito codegen` output that compiles and passes
  - `agito mcp` driven by an MCP client against fixture pages
