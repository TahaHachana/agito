# Coming from Motus

agito is a Rust port of [Motus](https://github.com/DataficationSDK/Motus), a .NET browser
automation framework. It keeps Motus's design (CDP directly, everything built on a plugin
API) and most of its names, written as Rust rather than translated line by line.

## What maps to what

| Motus | agito |
|---|---|
| `MotusLauncher.LaunchAsync`, `ConnectAsync` | `agito::launch`, `agito::connect` |
| `IBrowser`, `IBrowserContext`, `IPage`, `IFrame`, `ILocator` | `Browser`, `BrowserContext`, `Page`, `Frame`, `Locator`: concrete types, not interfaces |
| `page.GetByRole("button", name: "Save")` | `page.get_by_role("button", Some("Save"))` |
| `await locator.ClickAsync()` | `locator.click().await?` |
| `Expect.That(locator).ToHaveTextAsync("x")` | `expect(&locator).to_have_text("x").await?` |
| `MotusTestBase`, `[MotusTestClass]` | `#[agito::test]` |
| MSTest, NUnit and xUnit adapters | Plain `cargo test` |
| `IPlugin`, `ISelectorStrategy`, `ILifecycleHook`, `[MotusPlugin]` | `Plugin`, `SelectorStrategy`, `LifecycleHook`, `#[agito::plugin]` |
| `motus.config.json`, `MOTUS_*` | `agito.config.json`, `AGITO_*` |
| `motus install`, `run`, `shard merge`, `screenshot`, `pdf`, `mcp`, `record`, `codegen` | `agito install`, `run`, `shard merge`, `screenshot`, `pdf`, `mcp`, `record`, `codegen` |
| `motus record --framework mstest` (C#) | `agito record` (an `#[agito::test]` function in Rust) |
| `motus codegen --namespace` (a C# partial class) | `agito codegen` (a Rust struct in a module of its own) |
| `page.ExposeBindingAsync(name, callback)` | `page.expose_function(name, f)`, which also returns `f`'s result to the page |
| `motus update-protocol` | `cargo xtask update-protocol`, in agito's own repository |

Motus's Roslyn analyzers are not ported: Rust covers the important ones. An unawaited future
and an unused locator are compiler warnings, and dropping the last `Browser` handle closes a
browser agito launched.

## Behaviour that differs

The full list is in [`docs/parity.md`](https://github.com/TahaHachana/agito/blob/main/docs/parity.md).
The ones most likely to matter:

- **Frame locators** (`page.frame_locator`) find their iframe on every use, so they survive it
  reloading. Motus had only frame objects, which go stale.
- **New pages start paused,** so a popup's first request already sees the context's routes,
  init scripts and emulation.
- **Locator refinements apply in the order written.** In Motus, `HasText` and `Nth` applied to
  the final set wherever they were written.
- **`set_input_files` works on hidden inputs,** and takes paths on disk as well as in-memory
  files.
- **`agito run` runs the test binaries cargo builds,** so it reports plain `#[test]`s too, and
  re-runs a single failed test. Its `--retries` is Motus's `flake` retry policy; the
  `transient` policy is what the test harness always does.
- **`agito record`** works out each selector when the mouse button goes down, so clicks on
  links and submit buttons are recorded with their element; Motus often recorded a TODO, or
  an element on the next page. It writes navigations that follow a click as comments, and
  sets up dialog answers before the actions that open them.
- **`agito codegen`** tries selectors from an element's own attributes (`name`, placeholder,
  `href`) before a CSS path, which Motus only fell back on when no strategy had a selector, so
  they were rarely used.
- **`agito check-selectors`** reads the manifest next to each test without being asked, and
  takes `--base-url` alongside manifests. `--fix` updates the manifest too, so a fixed call
  keeps its fingerprint. `--interactive`, which reviewed repairs in the visual runner, waits
  for the visual runner.
- **`agito install --revision`** takes a version, a milestone, a revision or a channel, and
  installs on Linux Arm too.

## Not ported yet

- **Firefox.** Motus drives it over WebDriver BiDi, but with large gaps of its own (no role
  locators, frames or MCP snapshots), so agito puts it off until there is demand.
- **The visual runner,** and with it `check-selectors --interactive`.
- Smaller gaps: permissions and geolocation, and touch input.

The [roadmap](https://github.com/TahaHachana/agito/blob/main/docs/roadmap.md) has the order of
work.
