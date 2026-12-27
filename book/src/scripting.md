# Scripting a browser

agito is not only for tests. Outside `#[agito::test]` you launch the browser yourself, inside
your own tokio runtime. This example, from agito's repository, saves a screenshot of a page:

```rust,ignore
{{#include ../../crates/agito/examples/screenshot.rs}}
```

Its dependencies are agito and tokio:

```toml
[dependencies]
agito = "0.4"
tokio = { version = "1", features = ["full"] }
```

## Launching

`agito::launch(LaunchOptions::default())` starts a browser. The defaults come from
[`agito.config.json`](reference/configuration.md) and `AGITO_*` variables; change any of
them in code:

| Field | Default | Sets |
|---|---|---|
| `headless` | `true` | Whether the browser has a window |
| `channel` | none | Which installed browser to use: `Chrome`, `Edge` or `Chromium` |
| `executable_path` | none | A browser executable to use instead |
| `args` | none | Extra command-line switches |
| `ignore_default_args` | none | agito's default switches to leave out |
| `slow_mo` | 0 | A pause before every command |
| `timeout` | 30s | How long launching may take |
| `user_data_dir` | a temporary profile | A profile directory to keep between runs |
| `downloads_path` | none | Where downloads go |
| `chromium_sandbox` | `false` | Run Chromium with its sandbox |
| `plugins` | none | [Plugins](extending.md) to load into every context |
| `protocol_log` | none | Log every protocol message: see [the protocol log](writing/flaky-tests.md#the-protocol-log) |

The browser closes when `browser.close()` is called or the last handle to it is dropped, and
its temporary profile is removed.

`browser.new_page(options)` opens a page in a new context. For several pages that share
cookies, open a context with `browser.new_context(options)` and pages in it with
`context.new_page()`.

## Connecting to a running browser

`agito::connect` attaches to a browser started elsewhere, with `--remote-debugging-port`:

```rust,ignore
let browser = agito::connect("http://127.0.0.1:9222", agito::ConnectOptions::default()).await?;
let page = browser.new_page(Default::default()).await?;
// ...
browser.disconnect().await?; // leaves the browser running
```

It takes the `http://host:port` address or a direct `ws://` or `wss://` endpoint. `new_page` and `new_context`
work in contexts agito creates, isolated from what the browser already had open.

For a hosted Chromium browser, pass its authorized `wss://` CDP endpoint directly, rather than
an HTTP discovery URL. TLS uses trusted system roots and verifies the certificate; no certificate
bypass is needed. For example, [Cloudbrowser's connection guide](https://cloudbrowser.tv/docs/connections)
describes obtaining a CDP WebSocket URL. Treat it like a password: supply `AGITO_CDP_ENDPOINT`
from a secret store, never commit it or include it in shared logs. Use only a disposable browser
you control. This small connection smoke test uses synthetic content, closes its own context and
disconnects, without navigating to a real site:

```rust,ignore
{{#include ../../crates/agito/examples/hosted_chromium.rs}}
```

From the repository, run `cargo run -p agito --example hosted_chromium` with
`AGITO_CDP_ENDPOINT` and `AGITO_FIXTURE_OUTPUT` (a local PNG path) set in the process environment.
After disconnecting, revoke temporary access and stop or pause the remote browser yourself if it
is no longer needed.

To drive what is already open instead, such as a signed-in profile, adopt the browser's own
default context:

```rust,ignore
let context = browser.default_context(Default::default()).await?;
let tab = &context.pages()[0]; // the tabs already open, as they are
// ...
context.close().await?; // lets go of the context; its windows stay open
```

Nothing is emulated on an adopted context's pages (viewport, user agent, locale and the like
are left as the browser has them), its downloads are not redirected, and closing it lets go of
it rather than closing anything.

## Calling Rust from the page

`expose_function` makes a Rust function callable from the page's JavaScript, as
`window.name(...)`. The call returns a promise that resolves with what the function returns,
or rejects with its error:

```rust,ignore
page.expose_function("sha256", |args| async move {
    let text = args[0].as_str().unwrap_or_default().to_owned();
    Ok(my_hash(&text).into())
}).await?;
let digest: String = page.evaluate("window.sha256('hello')").await?;
```

Arguments arrive as JSON values. The function is defined in the current document and in
every document the page loads afterwards; `context.expose_function` defines it in every page
of a context. Calls reach the function in the order the page made them. This is how
[`agito record`](writing/recording.md) hears about the clicks and keystrokes in a page.

## From the command line

For one-off captures there is no need to write code:

```sh
agito screenshot example.com -o page.png --full-page --hide-banners
agito pdf report.html -o report.pdf --background
```

Both take a URL, a local HTML file or a bare host name, and wait for the page to load.
`--hide-banners` removes cookie-consent dialogs first. See the [command
reference](reference/cli.md#agito-screenshot) for every option.
