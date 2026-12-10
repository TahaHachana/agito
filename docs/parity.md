# Motus → agito parity

Tracks the port phase by phase. The decisions and the order of work are in
[roadmap.md](roadmap.md). The MVP covers phases 0-4 for Chromium: enough to write and
run real browser tests.

| Phase | Scope | Status |
|---|---|---|
| 0 | Workspace, CI, CDP codegen (`xtask`), protocol crate | Done |
| 1 | Transport: sockets (WebSocket, pipe), CDP connection, sessions, capabilities, fake socket, protocol log | Done |
| 2 | Launcher, browser finder, Browser/Context/Page/Frame, handles, input, config | Done for Chromium (see gaps) |
| 3 | Plugins, selectors, Locator + actionability, network/routing/HAR, dialogs/downloads/file chooser | Done |
| 4 | `expect` assertions, `#[agito::test]` harness, samples | MVP done (see gaps) |
| 5 | Firefox / WebDriver BiDi | Deferred until there is demand ([why](roadmap.md#phase-5-firefox--webdriver-bidi-deferred)) |
| 6 | Accessibility, performance, coverage, tracing, video | Done |
| 7 | CLI (`agito`) | Done |
| 8 | Recorder, codegen, check-selectors | Done (`check-selectors --interactive` waits for phase 10) |
| 9 | MCP server | Done |
| 10 | Visual runner | Not started |

## Ported

| Motus | agito |
|---|---|
| `CoverageCollector`, `CoverageAggregator`, `CoverageThresholds`, `Vlq`, `SourceMapParser`, `SourceMapFetcher`, `SourceMapResolver`, `CoverageRemapper`, `CoverageData` | `agito::coverage`: `page.start_coverage` / `stop_coverage`, `Coverage` (`merge`, `retain`, `retain_matching`, `summary`), `CoverageThresholds`, `to_meet_thresholds`, `ContextOptions::coverage`, `context.coverage()` |
| `CoverageSink`, `CoverageService`, the `coverage` config section, `motus run --coverage`, `CoverageConsoleReporter`, `CoverageHtmlReporter`, `CoberturaReporter` | the harness writing each test's coverage, the `coverage` section of `agito.config.json`, `agito run --coverage` / `--coverage-report html:\|cobertura:\|json:` |
| `MjpegAviWriter`, `VideoRecorder`, `RecordVideoOptions`, `IPage.StartVideoRecordingAsync` / `StopVideoRecordingAsync` | `video` (the AVI writer), `page.start_video` / `stop_video` / `video_path`, `ContextOptions::record_video` |
| `ITracing` (`Tracing.StartAsync` / `StopAsync`), `TracePackager`, `FailureTracing` | `context.start_tracing` / `stop_tracing` / `discard_tracing`, `TracingOptions`, `failure.trace` |
| `PerformanceMetricsCollector`, `PerformanceBudget`, `[PerformanceBudget]`, `ToMeetPerformanceBudgetAsync`, `ToHaveLcpBelowAsync` and the other metric assertions | `page.performance_metrics()`, `performance::PerformanceBudget`, `perf_budget(...)`, `to_meet_performance_budget`, `to_have_lcp_below` and the others |
| `MotusLauncher.LaunchAsync` / `ConnectAsync`, adopting a connected browser's open tabs | `agito::launch` / `agito::connect`, `Browser::default_context` |
| `LaunchOptions`, `ContextOptions` | same names; `Default` applies config and env |
| `BrowserFinder`, `InstalledBrowsers`, `ChromiumArgs`, `CdpEndpointPoller` | `launch::{finder, args, endpoint}` |
| `BrowserOutputDrain` | `launch::OutputTail` (stderr tail in launch errors) |
| `IBrowser` / `Browser` | `Browser` (Drop kills a launched browser and removes its temp profile) |
| `IBrowserContext` | `BrowserContext`: pages, init scripts, cookies, close |
| `IPage` | `Page`: goto/reload/back/forward, wait_for_load_state/url, evaluate, content, set_content, screenshot, pdf, viewport, console/page-error/dialog events, `get_by_*` |
| `ILocator` / `ActionabilityChecker` | `Locator`: click, dblclick, hover, focus, fill, clear, type_text, press, check/uncheck, select_option, wait_for, queries, first/last/nth, filter_has_text, filter_has_not_text, filter_has, filter_has_not, chained `locator` incl. `..` |
| `IMouse`, `IKeyboard`, `KeyDefinitions` | `Mouse`, `Keyboard` (same US layout table) |
| `IElementHandle` | `ElementHandle` |
| `IFrame`, `IPage.MainFrame` / `Frames`, out-of-process iframe adoption, frame origins | `Frame` (`page.main_frame()`, `page.frames()`, `page.frame(name)`, `frame_by_url`), plus `FrameLocator` |
| Selector strategies: css, xpath, text, data-testid, role, `_text`/`_label`/`_attr` | `selectors::*`, same prefixes and priorities |
| `IPlugin`, `IPluginContext`, `ISelectorStrategy`, `ILifecycleHook` | `plugin::{Plugin, PluginContext, LifecycleHook}`, `selectors::SelectorStrategy` |
| `[MotusPlugin]` + source-generated discovery | `#[agito::plugin]` + `inventory` |
| `Expect.That(...)` locator/page/response assertions (including `ToHaveRole`, `ToHaveAccessibleName`), `AssertionRetryHelper` | `agito::expect(...)`, same retry rules and messages |
| `MotusTestBase` + `[MotusTestClass]` retry-on-disconnect, `BrowserFixture` | `#[agito::test]` + `agito::harness` |
| `motus.config.json`, `MOTUS_*` | `agito.config.json`, `AGITO_*` (launch, context, locator, assertions, failure subsets) |
| `FailureCapture` (screenshot on failure) | `harness` (when `failure.screenshot` is set) |
| Motus.Samples (todo page object, forms) | `samples/agito-samples` |
| `NetworkManager`, `IRequest`, `IResponse` (+ body), request/response events | `network::{Request, Response}`, `page.on_request` / `on_response` / `on_request_finished` / `on_request_failed` |
| `WaitForRequestAsync` / `WaitForResponseAsync`, network idle | `page.wait_for_request` / `wait_for_response` (eager), `page.wait_for_network_idle` |
| `IRoute`, `RouteAsync` / `UnrouteAsync` on page and context | `network::Route` (`fulfill`, `continue_`, `abort`), `page.route` / `context.route`, `unroute(RouteId)`, `unroute_all` |
| `HarRecorder`, `StartHarRecordingAsync` / `StopHarRecordingAsync` | `page.start_har` / `stop_har` / `stop_har_to` |
| `IPage.Popup`, `IBrowserContext.Page`, target discovery and adoption | `page.on_popup` / `wait_for_popup` / `opener`, `context.on_page` / `wait_for_page` |
| `ILocator.SetInputFilesAsync`, `IFileChooser` | `locator.set_input_files` (paths or `FilePayload`s), `page.wait_for_file_chooser` / `on_file_chooser`, `FileChooser::set_files` |
| `motus install` (`BrowserInstaller`) | `agito install` (crate `agito-cli`), writing the markers `launch::finder` reads |
| `motus run` (`TestRunner`, `TestDiscovery`, `ShardSelector`, console, JUnit and HTML reporters, `FlakeHistoryReporter`), `[Quarantine]` | `agito run` (`crates/agito-cli/src/run`), `#[agito::test(quarantine = "reason")]`, `harness::TestRecord` |
| `motus shard merge` (`ShardMerger`) | `agito shard merge` |
| `AccessibilityAuditHook`, `AccessibilityOptions`, `motus run --a11y` | `accessibility::hook`, `AccessibilityOptions` (`ContextOptions::accessibility`), `agito run --a11y` |
| `SecurityPolicy` (reads), `McpServerHost` (stdio, HTTP), `BrowserTools` | `agito-mcp`: `policy`, `serve_stdio`, `serve_http`, `browser_attach` |
| `Motus.Mcp`: `motus mcp`, `SnapshotSerializer`, `PageSnapshotService`, `FrameCollector`, `BrowserSessionManager`, `ActionRunner`, `ActionReport`, `DialogService`, `ConsoleService`, `NetworkService`, `ToolCapabilities`, the always-available tools and the coordinate, context and routing groups | `agito-mcp`: `agito mcp`, `snapshot`, `session`, `runner`, `tab`, `routes`, `caps` and `tools` |
| `Frame.LocatorByBackendNodeId`, `BackendNodeIdSelectorStrategy` | `Frame::locator_by_backend_node_id`, `backend-node-id=` |
| `AccessibilityTreeQuery`, `AccessibilitySnapshotAsync`, the collectors, `ContrastCalculator`, `AccessibilityRuleEngine`, the nine rules, `RunAccessibilityAuditAsync`, `ToPassAccessibilityAuditAsync`, `IAccessibilityRule` | `agito::accessibility`: `page.accessibility_snapshot`, `page.audit_accessibility`, `to_pass_accessibility_audit`, `AccessibilityRule` |
| `IBrowserContext.StorageStateAsync`, `ContextOptions.StorageState` | `BrowserContext::storage_state`, `set_storage_state`, `ContextOptions::storage_state`, `agito::storage` |
| `ProtocolLog`, `ProtocolLogOptions`, `ProtocolLogFormatter`, `MOTUS_PROTOCOL_LOG` | `transport::log`, `ProtocolLogOptions`, `AGITO_PROTOCOL_LOG` |
| `motus update-protocol` (`ProtocolUpdater`, `ProtocolDiffer`) | `cargo xtask update-protocol` |
| `motus screenshot`, `motus pdf`, `BannerRemoval` | `agito screenshot`, `agito pdf`, `js/banners.js` |
| `IDownload`, `IPage.Download` | `Download` (`path`, `save_as`, `failure`, `cancel`, `delete`, `progress`), `page.wait_for_download` / `on_download` |
| `IPage.ExposeBindingAsync`, `IBrowserContext.ExposeBindingAsync` | `Page::expose_function`, `BrowserContext::expose_function` |
| `IBrowserContext.GrantPermissionsAsync` / `ClearPermissionsAsync` / `SetGeolocationAsync`, `ContextOptions.Permissions` / `Geolocation` / `HttpCredentials` | `BrowserContext::grant_permissions` / `clear_permissions` / `set_geolocation` / `geolocation`, `ContextOptions::permissions` / `geolocation` / `http_credentials`, `Geolocation`, `HttpCredentials` (`for_origin`) |
| `Motus.Recorder`: `ActionCaptureEngine`, `RecorderScript`, `InputStateMachine`, `SelectorInferenceEngine`, `CodeEmitter`, the action records | `agito-recorder`: `Recorder`, `js/recorder.js`, `capture::InputStateMachine`, `infer_selector`, `emit_test`, `Action` / `ActionKind` / `RecordedAction` |
| `DomFingerprintBuilder`, `DomFingerprint`, `SelectorManifest`, `SelectorManifestWriter` | `agito_recorder::Fingerprint`, `SelectorManifest`, `manifest_path_for` |
| `motus record` | `agito record` |
| `PageAnalysisEngine`, `PageAnalysisOptions`, `PageElementInfo`, `DiscoveredElement`, `MemberNameDeriver`, `PageClassNameDeriver`, `SelectorStrategyOrdering` | `agito_recorder::analyze_page`, `AnalysisOptions`, `PageElement`, `DiscoveredElement`, `page_struct_name`, `js/analyze.js` |
| `PomEmitter`, `PomEmitOptions`, `PomEmitResult`, `FormGrouper` | `agito_recorder::emit_page_object`, `PageObjectOptions`, `EmitResult` |
| `motus codegen` | `agito codegen` |
| MCP `generate_pom` (`CodegenTools`) | `generate_pom` |
| `SelectorParser`, `ParsedSelector`, `LocatorDispatcher` | `agito_recorder::check::scan_paths`, `scan_source`, `LocatorCall` (`selector`, `manifest_selector`) |
| `CheckSelectorsRunner`, `SelectorCheckResult`, `SelectorCheckTablePrinter` | `check::check_selectors`, `CheckResult`, `CheckStatus`, `Manifests`; the table in `agito check-selectors` |
| `FingerprintScanner`, `RepairSuggestionPipeline`, `SuggestionBuilder`, `RepairSuggestion`, `Confidence` | `check::find_repairs`, `Repair`, `Confidence` |
| `SelectorRewriter`, `RewriteReport` | `check::apply_fixes`, `FixReport` |
| `motus check-selectors` | `agito check-selectors` |

## Known gaps in the MVP

- **Not yet ported:**
  - From the page: touch input, natural mouse motion, the cursor overlay.
  - Browser pool, heartbeat, and signal handlers.
  - The harness option `launch = fn`.
- **Platforms:** Windows launches over a WebSocket port. The shared test browser is killed at
  process exit only on Unix, where it is tied to the pipe.

## Deliberate behavior differences

- An event key subscribed twice fans out to both subscribers.
- Unknown CDP enum values decode to `UnrecognizedValue`.
- Locator refinements apply in the order chained. In Motus, `HasText` and `Nth` applied to
  the final element set wherever they were written.
- `text=` matches the innermost elements containing the text, not their ancestors too.
- The pointer hit-test runs in the element's own tree, so elements inside shadow roots can be
  clicked.
- `clear_permissions` resets only its own context; Motus's reset the browser's default
  context. Grants to an origin add up, where each Motus grant replaced the origin's last.
- `set_geolocation` moves every page of the context, open and future; Motus's set the first
  page only, and failed with none open.
- HTTP credentials are sent once per request, so a wrong password gets the `401` (Motus
  answered every challenge), only to a server, not a proxy, and with `for_origin` only to
  that origin.
- `select_option` also matches by option label, and reads the selection back after setting
  every option.
- History navigations (`go_back`, `go_forward`, `reload`) wait on the committed document's
  loader, so pages restored from the back-forward cache finish immediately.
- Chrome's "Session with given id not found" and "Target closed" errors count as a lost
  browser, so the harness retries them.
- Commands pending on a session fail as soon as it detaches (`Target.detachedFromTarget`),
  as in Puppeteer, rather than when the command times out.
- Profiles left by test binaries are swept on the next launch.

- Coverage across a run is counted by the context (`ContextOptions::coverage`) rather than a
  plugin hook, and a test's own `start_coverage` takes over from it and hands counting back.
  Every page a test opens is added to its coverage; Motus's runner kept only the last page's.
  `include` and `exclude` URL patterns, a JSON report, and thresholds on JS functions and
  original lines are agito's own. `--coverage` is a flag and `--coverage-report` takes the
  specs, where Motus's `--coverage` took both.
- JS block coverage is flattened so the innermost range decides each byte: a branch that never
  ran is uncovered inside a function that did. Motus added up overlapping ranges, so a line was
  covered whenever its function ran. Blank lines are not counted, and function coverage (the
  `js_functions` threshold, which Motus reserved) is measured.
- Chrome reports only the CSS rules that applied, so agito finds the rest in the stylesheet
  text. Motus counted only reported rules, so CSS coverage read 100%. Stylesheets are named by
  URL, not by stylesheet id.
- Offsets are converted from the browser's UTF-16 to byte offsets into `source`, and source
  map columns are read as UTF-16.
- Source maps are found anywhere in a file, not only in its last 2 KB, so a large inline map is
  found. http(s) maps are fetched by the browser, with the page's cookies, rather than by an
  HTTP client. Original paths are resolved against the map's URL.
- A threshold on something not measured fails, as in Motus.

- `page.frame_locator(selector)` / `locator.content_frame()` (Playwright-style) find the iframe
  afresh on every use. Motus only offered frame objects, which go stale when an iframe is
  replaced.
- Selector strategies resolve against a `Frame` instead of a page
  (`SelectorStrategy::resolve(&self, selector, frame: &Frame, pierce)`).
- Elements in a child frame are clicked at page coordinates computed from each `<iframe>`'s
  content box up the chain, for same-process and out-of-process frames alike. Motus only
  offset out-of-process frames, relying on box models for the rest.
- `frame.wait_for_load_state` falls back to `document.readyState` for a frame whose lifecycle
  events were missed (an out-of-process iframe adopted after it loaded).

- `wait_for_request` / `wait_for_response` subscribe when called rather than when awaited,
  so the waiter can be created before the action that triggers the request.
- Route patterns use agito's globs (`*` within a path segment, `**` across). Like Motus, a
  pattern without `*` matches any URL containing it.
- `unroute` takes the `RouteId` that `route` returned, not the pattern string.
- Each page opens in its own window, so a page never becomes a hidden background tab.

- New pages attach through browser-level auto-attach and start paused, so a popup's first
  request and scripts already see the context's routes, init scripts and emulation. Motus
  discovered targets (`Target.setDiscoverTargets`) and attached after they started.

- `set_input_files` requires the input only to be attached and enabled, not visible (styled
  upload buttons hide the input); Motus waited for visibility. It also takes paths on disk,
  not only in-memory files, and clearing works (Chrome ignores an empty file list).
- `FileChooser::set_files` targets the input that opened the chooser; Motus's call named no
  element. Downloads go to a per-context directory through `Browser.setDownloadBehavior`
  (`allowAndName`), so `path`/`save_as` return the file; in Motus the path was never
  recorded.

- `agito install --revision` takes a version, a milestone, a Chromium revision or a release
  channel, and looks the build up. A revision shared by a branch's patch releases installs
  the newest of them. Motus put the value straight into the download URL, so
  only an exact version worked, and the revision number its README suggested could not.
- `agito install` also downloads for Linux on Arm. A build is extracted into a staging
  directory and renamed into place, so an interrupted install never looks installed, and a
  failed one cleans up. Motus extracted in place and then trusted any directory under the
  build's name.
- `agito install --channel chrome|edge|firefox` fails with a message rather than exiting
  successfully without installing anything. There is no legacy `.installed` marker.
- `agito screenshot` and `agito pdf`:
  - The browser comes from `agito.config.json`, `AGITO_*` and the install marker, as in a
    test. Motus read only the marker.
  - They also take a local file or a bare host name (http for localhost, https otherwise).
  - They hide scrollbars, so captures have no scrollbar strip and a full-page shot is the
    viewport's width, not the content's.
  - The screenshot format follows the output's extension, and `--quality` applies to JPEG
    and WebP. `--delay` takes fractions of a second.
  - pdf adds `--landscape` and `--background`.
  - They warn when the page answers with an HTTP error, and fail when it cannot load.
- `agito shard merge` reads JUnit only (TRX is not ported) and can also write HTML. It
  merges suites by binary across shards, reports a test found in two shards, and keeps the
  worse of its results. An empty shard writes an empty suite carrying its shard number, so
  `--expect` does not count it missing.
- `update-protocol` is `cargo xtask update-protocol`, since it rewrites the bindings in this
  repository. It verifies the package's sha512 before using it. Its diff also lists types, and
  commands, events and types whose definition changed, not only added and removed commands
  and events. It records the vendored version in `protocol/VERSION`, regenerates the bindings
  and runs `cargo check`. Motus only wrote the JSON, to the current directory by default.
- `agito run`:
  - It builds with cargo and runs the test binaries itself, so it reports plain `#[test]`s
    as well as `#[agito::test]`s, but not doctests.
  - Test names are `binary::test`, such as `agito::popups::closes`, for filters, quarantine
    lists and flaky history. Filters go after `--` and match substrings, as libtest's do.
  - `--retries` re-runs any failure, and a pass on a retry is flaky: Motus's `flake` policy.
    Its default `transient` policy, re-running only lost browsers, is what the harness
    already does inside every test, so there is no `--retry-policy`.
  - The console report is always shown; `--reporter` adds JUnit or HTML files. JUnit has a
    `<testsuite>` per binary, and the shard in `agito.shard.*` properties.
  - A crashed binary's unreported tests are re-run alone to find the one that crashed.
  - Its settings come from the `run` section of `agito.config.json`, which the options
    override; a list on the command line replaces the configured one.
  - Under plain `cargo test`, a quarantined `#[agito::test]` that fails prints a warning and
    passes.
- Accessibility audits:
  - Contrast is judged against the background actually behind the text: the element's and its
    ancestors' backgrounds, blended over the white canvas. Motus read the element's own
    `background-color`, and its colour parser dropped the alpha channel, so the transparent
    default read as black and most text on most pages failed. Text on a background image or
    gradient is skipped, as is text in a disabled control.
  - Every frame is audited, cross-origin iframes included; Motus audited the main document
    only. The page-wide rules (language, main landmark) apply to the top document only.
  - A rule sees a whole document and returns its violations, so page-wide rules need no
    first-node trick, and each duplicate id is a violation of its own. Violations carry a CSS
    selector and their frame's URL; Motus's carried no selector.
  - A plugin rule with a built-in rule's id replaces it.
  - The unlabeled-form-control rule also covers `searchbox`.
  - The audit hook fails a test in enforce mode from the test harness, under plain
    `cargo test`; Motus's needed its CLI runner. It is configured per context
    (`ContextOptions::accessibility`), so one test can differ, and keeps each violation once.
    It also audits after double clicks and checkboxes when auditing after actions.
- `to_have_role` and `to_have_accessible_name` read the element's own accessibility node.
  Motus took the first node in the element's subtree that the tree does not ignore, so a
  wrapper that is itself ignored reported a descendant's role and name. agito also accepts
  ARIA's spellings (`img`, `presentation`) where Chrome uses its own, and adds
  `to_have_accessible_description`.
- `filter_has` and `filter_has_not` apply. Motus accepted `Has` and `HasNot` in its locator
  options but never used them, so they matched everything. agito also adds
  `filter_has_not_text`.
- The protocol log keeps Motus's line format and redaction rules. It is also set by
  `launch.protocolLog` in the config file, and read with the other settings rather than on
  every launch. Several processes share a file through append mode, which is atomic per
  write, instead of Motus's cross-process mutex, which .NET's file appends needed.
- Storage state:
  - The file is Playwright's `storageState` JSON, not Motus's own serialization, and keeps each
    cookie's `SameSite` policy, which Motus dropped.
  - Local storage is restored by a page on each origin. Motus ran `localStorage.setItem` on
    the context's first page while it was still `about:blank`, so the values never reached
    their origin.
  - Only pages' own origins are saved: a cross-site iframe's storage is partitioned under the
    site embedding it, so it cannot be restored as that origin's.
- `--hide-banners` removes known consent managers by id, and anything else named for
  cookies, consent, GDPR or privacy only through its outermost fixed or sticky container.
  Motus removed every element whose class or id held one of those words (or `cc-`), which
  took out footer links, articles, and the whole page when `<body>` matched. It also cleared
  scroll locks even when it removed nothing.

- MCP server:
  - Tool calls run one at a time. Motus gated only finding the active page, assuming the
    protocol delivers calls one at a time; it does not, and the server runs a client's
    concurrent calls together, so a click could reach the page before the snapshot that
    named its ref.
  - The session holds its tabs itself, since an agito context holds pages weakly.
  - `agito mcp` drives Chromium-based browsers only; Motus also launched Firefox, where
    snapshots were unavailable.
  - Each tab keeps its own console and network logs from the moment it opens; Motus logged
    only the active tab, from when it became active.
  - Frames are matched to the iframe elements hosting them through the browser's record of
    each frame's owner. Motus compared window indexes, and when those did not settle it, took
    the first frame not yet claimed.
  - A field's typed text is folded into its value; Motus printed it twice
    (`textbox "Card" [value="4242"]: 4242`).
  - An action that navigates the page retires the refs in hand, and using one says the page
    navigated; Motus kept them, so they were resolved against the new document.
  - `audit_accessibility` audits frames too, naming each violation's `frameUrl`, and its text
    lists the violations rather than only counting them.
  - A snapshot says it found nothing addressable when nothing besides the document itself
    took a ref. Motus required no refs at all, but Chrome reports the document as focusable,
    so it always takes one and the note could not appear.
  - `evaluate` also takes statements, returning the last one's value.
  - The routing tools install one route per context, consulted for every rule, so the
    newest-rule-wins order is the table's own rather than the engine's.
  - The HTTP server offers protocol versions up to 2025-11-25, which keep sessions: under
    2026-07-28 every request would get a server, and a browser, of its own.
  - `upload_files` reads the files itself and hands the page their contents, so it works
    against a browser on another machine too.
  - Attaching adopts the browser's default context through `Browser::default_context`, which
    applies no emulation to it; `--viewport`, `--user-agent`, `--locale` and `--timezone` are
    reported as having no effect with `--connect`, besides the launch options.
  - `generate_pom` writes a Rust struct, so it takes `struct_name` (and `scope`) instead of
    Motus's `namespace` and `class_name`.

- Performance:
  - Metrics are read on demand from the browser's buffered performance entries, so there is
    no collector to enable and no script injected into every page. Motus injected observers
    when performance collection was turned on, and kept the last reading per page.
  - CLS is the worst session window (shifts under a second apart, at most five seconds), as
    browsers define it. Motus summed every shift over the page's life.
  - INP uses each interaction's full duration, up to the next paint, grouped by interaction,
    ignoring one in fifty. Motus took the largest processing time, which leaves out the paint.
    Browsers buffer only interactions of 104 ms or more, so the first input stands in below
    that.
  - Layout shifts name the elements that moved as CSS selectors; Motus gave tag names.
  - A budget comes from `#[agito::test(perf_budget(...))]` or the config, as Motus's from its
    attribute or config. Metrics are not collected after every navigation or reported per
    test; `agito run` does not report them yet.

- Tracing:
  - A trace is a per-context test timeline: `trace.json` is agito's event log (actions with
    their targets and durations, navigations, console, uncaught errors, dialogs), with
    `har.json` and screenshots after each action and navigation. Motus's `trace.json` was the
    Chrome performance timeline, which Chrome records once per browser at a time, so Motus
    serialized traces behind a browser-wide lock and parallel tests waited on one another.
    agito keeps that timeline as the opt-in `chrome-trace.json`, under the same lock.
  - The trace has a `har.json`. Motus's packager wrote one only when a HAR log was attached,
    which nothing did.
  - Screenshots are JPEG captures after each action and navigation; Motus's came from the
    timeline's screenshot category.

- Video:
  - Frames are placed at their capture times, and still moments are written as AVI's
    zero-length repeat chunks, so a video plays as long as the test took. Motus wrote frames
    as they arrived at an average rate, so a page still for seconds and then animating played
    back distorted in time. The last frame is written again at the end, so converting to MP4
    keeps the final still moment.
  - The frame size comes from the first frame's JPEG rather than the requested size.
  - Closing a context waits for its videos to be finished.
- Exposed functions return a value: the page's call resolves with what the Rust function
  returns, or rejects with its error. Motus's bindings only delivered the call. Calls reach
  their function in the order the page made them.
- `Page::on_dialog_closed`, `on_frame_navigated` and `on_close` are agito's own events, which
  the recorder needs; Motus's recorder used internal page events.

- Recorder (`agito record`, phase 8 increment A):
  - It writes an `#[agito::test]` function in Rust, not C# for MSTest, NUnit or xUnit, so
    there is no `--framework`, `--class-name` or `--namespace`; `--test-name` names the
    function. It refuses to overwrite its output without `--force`.
  - The selector is inferred when the mouse button goes down (or the first keystroke or
    change arrives), not after the action completes. Motus inferred after the click, by
    which time a link or submit button had often taken the page to its next document, and
    then hit-tested the new page at the old coordinates, recording an element the person
    never clicked. agito also never falls back to coordinates once the page has left the
    document the action happened in.
  - The fingerprint is taken when the selector is inferred, from the live element. Motus
    took it after recording stopped, by backend node id, when the element was often gone.
    Its text is the element's `textContent`; Motus stripped the tags from its outer HTML,
    which kept character references such as `&amp;` as written. The hash recipe is the same.
  - A navigation that follows an action within five seconds (a click on a link, Enter in a
    form) is written as a comment, not a `goto`, so replaying does not load the page twice.
    Motus wrote a `GotoAsync` for every navigation.
  - Dialogs are answered by one handler set up before the first action, in the order they
    were recorded. Motus added a handler at the point the dialog closed, after the action
    that opened it had already blocked on it.
  - Checkboxes, radios, selects and file inputs report through `change` only. Motus also
    recorded their `input` events, so a checkbox produced a fill as well as a check.
  - Clicks keep their button, modifiers and double clicks (`click_with`, `dblclick`), and key
    presses keep their modifiers (`Control+a`); shortcuts with Control, Alt or Meta are
    recorded even though their key types a character. Motus wrote every click as
    `ClickAsync()` and every press without modifiers, and dropped shortcuts.
  - Typing ends at a click, a key press or a change, as well as at blur and the pause.
  - Text fields edited through `contenteditable` record their text.
  - A file chooser is recorded with its input's selector, as a commented-out
    `set_input_files` to fill in; recording cannot see which files a person would pick.
    Motus recorded it with no selector.
  - The text strategy no longer makes selectors for `<select>`, `<textarea>` and `<input>`:
    their text is their options or initial value, not what a person reads. This applies to
    `SelectorStrategy::generate` everywhere.
  - Only the main frame of the first page is recorded, as in Motus.

- Page objects (`agito codegen`, phase 8 increment B):
  - It writes a Rust struct over a `Page` with a method returning a `Locator` per element
    (`email_input()`), `URL`, `new` and `goto`, and `submit_..._form(&self, ..: &str)` per
    form, in a file named for the struct (`shop_test_login_page.rs`). Motus wrote a C#
    partial class (`EmailInput` properties, `SubmitSignInFormAsync`) to `<Class>.g.cs`, so
    there is no `--namespace`. Methods of your own go in another `impl` block, as they went
    in the other half of Motus's partial class. It refuses to overwrite without `--force`.
  - Selectors from the element's own attributes (type and `name`, `name`, placeholder, a
    link's `href`, a submit button's type, `aria-label`) are tried just before the `css`
    strategy. Motus tried them only after every strategy had failed, and its CSS strategy
    always produced a positional path, so they were rarely reached.
  - Uniqueness is checked through a locator, as the generated code uses it, and a selector
    is written as `get_by_test_id` or `get_by_role` where there is one.
  - The fingerprint is read from the live element during analysis. Motus read it by backend
    node id when writing the manifest.
  - Repeated names get `_2`, `_3`, skipping names already taken; Motus could produce a name
    twice (`EmailInput2` from a repeat and from an element with id `email-input2`).
    Elements without a usable name are named for their position, so a listener-found
    element is `element7_element` rather than Motus's invalid `Element-1`.
  - Forms are numbered across the whole document, so `--scope` on a form keeps its form
    action; Motus numbered forms inside the scope only, which left out the scope itself.
  - A `--scope` that matches nothing is an error. Motus generated an empty class.
  - A `file:` URL names the struct for its file (`LoginPage`), not its whole path; a URL
    without a host, such as `data:` or `about:blank`, gives `UnknownPage`.
  - Struct names repeated within a run get a number (`ShopTestPage2`); Motus overwrote the
    first file.
  - An unknown `--selector-priority` name is an error naming the strategies there are.
    Motus ignored it.
  - `--headed` conflicts with `--connect`, and URLs given with `--connect` open in a tab of
    agito's own, closed afterwards. Motus navigated the active tab.

- Selector checks (`agito check-selectors`, phase 8 increment C):
  - It takes files and directories (default `tests`) rather than a glob, and reads Rust with
    `syn`: calls to `locator` and the `get_by_*` methods whose first argument is a string
    literal, including those inside macros that take expressions or statements. A call on
    another locator or a frame is skipped, since it searches part of the page only; Motus
    checked it against the whole page.
  - Manifests next to the sources are read without `--manifest`, which may be repeated, and
    `--base-url` gives a page to the calls no manifest lists, alongside manifests. Motus took
    one manifest or a base URL. An entry recorded for the call's own file is preferred when
    two manifests list the same selector.
  - Results are in source order, skipped calls included. A selector of an unknown strategy
    (a plugin's) is skipped, not broken.
  - The element is searched for among those sharing the fingerprint's test id, id or name,
    then among every element with its tag, so a changed test id or id still finds it; Motus
    searched the first group only, up to 20 elements. The weaker matches (attributes,
    ancestors) are used only when one element fits, and the element is read again before
    repairs are made for it.
  - Repairs come from the context's strategies, with attribute selectors before the CSS
    strategy as in codegen, and are written as `get_by_test_id`, `get_by_role` or
    `locator` calls. The fallback is used only when it matches one element.
  - `--fix` replaces the call's bytes, from the method name to the closing parenthesis, and
    checks they are unchanged first; it updates the manifest entry to the new selector.
    Backups are `<file>.bak`, as in Motus.
  - `--interactive` is not ported: it needs the visual runner (phase 10).

- The MCP output directory confines writes as Motus's does; the `recording` group writes a
  trace's own network log rather than the page's HAR recording, so the two run side by side.

## Inherited as-is

- `receives_events` accepts a hit on any descendant of the target's parent, so an element
  directly under `<body>` is never reported as covered.
