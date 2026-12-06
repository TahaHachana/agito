# Configuration

Settings come from three places, each overriding the one before:

1. `agito.config.json`, the first one found in the working directory or a directory above it.
   Tests run in their package's directory, so a file at the root of a workspace applies to
   every package in it.
2. `AGITO_*` environment variables.
3. Options set in code, such as [`ContextOptions`](../writing/fixtures.md#context-options) or
   [`LaunchOptions`](../scripting.md#launching).

A file that cannot be parsed is ignored with a warning, rather than failing every test.

## agito.config.json

```json
{
  "launch": {
    "headless": true,
    "channel": "chrome",
    "executablePath": null,
    "slowMo": 0,
    "timeout": 30000,
    "chromiumSandbox": false,
    "protocolLog": "target/protocol.log"
  },
  "context": {
    "viewport": { "width": 1280, "height": 720 },
    "locale": "en-US",
    "colorScheme": "light",
    "ignoreHTTPSErrors": false,
    "baseURL": "http://localhost:3000"
  },
  "locator": { "timeout": 30000 },
  "assertions": { "timeout": 10000 },
  "failure": { "screenshot": true, "trace": true, "screenshotPath": "target/agito-failures" },
  "accessibility": { "mode": "warn", "auditAfterActions": false, "skipRules": [] },
  "coverage": {
    "enabled": true,
    "exclude": ["*/vendor/*"],
    "thresholds": { "jsLines": 80 },
    "reporters": ["html:target/coverage"]
  },
  "run": {
    "cargoArgs": ["--workspace", "--features", "e2e"],
    "skip": ["slow"],
    "retries": 2,
    "quarantine": "quarantine.txt",
    "reporters": ["junit:target/junit.xml"]
  }
}
```

Every key is optional. Times are in milliseconds.

### launch

| Key | Variable | Default | Meaning |
|---|---|---|---|
| `headless` | `AGITO_HEADLESS` | `true` | Run without a window |
| `channel` | `AGITO_CHANNEL` | none | `chrome`, `edge` or `chromium`: which installed browser to prefer |
| `executablePath` | `AGITO_EXECUTABLE_PATH` | none | The browser executable to launch |
| `slowMo` | `AGITO_SLOWMO` | 0 | A pause before every command sent to the browser |
| `timeout` | `AGITO_LAUNCH_TIMEOUT` | 30000 | How long launching may take |
| `chromiumSandbox` | `AGITO_CHROMIUM_SANDBOX` | `false` | Run Chromium with its sandbox |
| `protocolLog` | `AGITO_PROTOCOL_LOG` | none | Log every protocol message to this file, or to `stderr`: see [the protocol log](../writing/flaky-tests.md#the-protocol-log) |

### context

| Key | Variable | Default | Meaning |
|---|---|---|---|
| `viewport` | | 1280 x 720 | `width` and `height` in CSS pixels |
| `locale` | `AGITO_LOCALE` | the browser's | Such as `fr-FR` |
| `colorScheme` | `AGITO_COLOR_SCHEME` | none | `light`, `dark` or `no-preference` |
| `ignoreHTTPSErrors` | `AGITO_IGNORE_HTTPS_ERRORS` | `false` | Accept invalid TLS certificates |
| `baseURL` | `AGITO_BASE_URL` | none | What relative URLs in `goto` resolve against |

### locator and assertions

| Key | Variable | Default | Meaning |
|---|---|---|---|
| `locator.timeout` | `AGITO_LOCATOR_TIMEOUT` | 30000 | How long an action waits for its element |
| `assertions.timeout` | `AGITO_ASSERTIONS_TIMEOUT` | 10000 | How long an `expect` assertion retries |

### performance

The budget `to_meet_performance_budget` checks when a test sets none: see
[Performance](../writing/performance.md#budgets). Each key is a threshold, and an unset one is
not checked.

| Key | Meaning |
|---|---|
| `lcp`, `fcp`, `ttfb`, `inp` | Largest Contentful Paint, First Contentful Paint, Time To First Byte and Interaction to Next Paint, in milliseconds |
| `cls` | Cumulative Layout Shift |
| `jsHeapSize` | The JavaScript heap in use, in bytes |
| `domNodes` | How many DOM nodes a page holds |

### accessibility

Automatic accessibility audits: see [Accessibility](../writing/accessibility.md#auditing-every-page-automatically).

| Key | Variable | Default | Meaning |
|---|---|---|---|
| `mode` | `AGITO_ACCESSIBILITY_MODE` | `off` | `off`, `warn` (report) or `enforce` (also fail tests that leave violations) |
| `auditAfterNavigation` | | `true` | Audit after each navigation |
| `auditAfterActions` | | `false` | Also audit after clicks, fills, selects and checks |
| `includeWarnings` | | `true` | Whether warnings fail a test in enforce mode, as errors do |
| `skipRules` | `AGITO_ACCESSIBILITY_SKIP_RULES` | none | Rule ids not to run; the variable takes them comma-separated |

### coverage

Code coverage in every `#[agito::test]`, added up by `agito run`: see
[Coverage across a test run](../writing/coverage.md#across-a-test-run).

| Key | Variable | Default | Meaning |
|---|---|---|---|
| `enabled` | `AGITO_COVERAGE` | `false` | Count coverage in every `#[agito::test]`; `agito run --coverage` sets it |
| `js` | | `true` | Count JavaScript |
| `css` | | `true` | Count CSS rules |
| `includeAnonymous` | | `false` | Keep scripts and stylesheets without a URL, such as `eval` code |
| `include` | | everything | URL patterns to keep, where `*` matches anything, such as `http://localhost:3000/*` |
| `exclude` | | none | URL patterns to leave out, such as `*/vendor/*` |
| `thresholds` | | none | `jsLines`, `jsFunctions`, `cssRules` and `originalLines`: the least share, from 0 to 100, the run must reach, or `agito run` fails |
| `reporters` | | none | The reports `agito run` writes: `html:DIR`, `cobertura:PATH` or `json:PATH` |
| `dir` | `AGITO_COVERAGE_DIR` | `target/agito-coverage` | Where each test writes its coverage as JSON; `agito run` sets its own |

### run

The defaults of [`agito run`](../running/agito-run.md#settings-in-agitoconfigjson). Each of its
options overrides the matching key, and a list given on the command line replaces the one
here. Paths are relative to the directory `agito run` is started from.

| Key | Option | Default | Meaning |
|---|---|---|---|
| `cargoArgs` | `CARGO_ARGS` | none | Arguments for `cargo test --no-run`, such as `["-p", "shop", "--features", "e2e"]` |
| `filter` | patterns after `--` | every test | Test name patterns: a test runs if its full name contains one |
| `skip` | `--skip` after `--` | none | Tests whose full name contains one of these do not run |
| `workers` | `--workers` | `"auto"` | Tests run at once in each binary: a number, or `"auto"` for one per CPU |
| `retries` | `--retries` | 0 | Re-run a failed test up to this many more times |
| `failOnFlaky` | `--fail-on-flaky` | `false` | Fail the run when a test is flaky |
| `quarantine` | `--quarantine` | none | A file of full test names whose failures do not fail the run |
| `flakyHistory` | `--flaky-history` | none | A JSON file that accumulates each test's runs, failures and flaky passes |
| `reporters` | `--reporter` | none | The reports to write: `junit:PATH` or `html:PATH` |

`--shard` has no key, since each machine of a sharded run takes its own. Accessibility
audits and coverage have their own sections.

### failure

| Key | Variable | Default | Meaning |
|---|---|---|---|
| `screenshot` | `AGITO_FAILURES_SCREENSHOT` | `false` | Save a screenshot of the page when an `#[agito::test]` fails |
| `screenshotPath` | `AGITO_FAILURES_SCREENSHOT_PATH` | `target/agito-failures` | Where to save them, relative to the test's working directory |
| `trace` | `AGITO_FAILURES_TRACE` | `false` | [Trace](../writing/tracing.md) every `#[agito::test]`, keeping the trace of each that fails |
| `tracePath` | `AGITO_FAILURES_TRACE_PATH` | `target/agito-failures` | Where to save the traces |

## Other variables

| Variable | Meaning |
|---|---|
| `AGITO_MAX_CONTEXTS` | How many contexts a test binary keeps open at once (default 4), which limits how many browser tests run in parallel |
| `AGITO_RESULTS_DIR` | Where `#[agito::test]` writes its per-test results; `agito run` sets it |

Boolean variables accept `1`, `true`, `yes` and `on`, or `0`, `false`, `no` and `off`.
