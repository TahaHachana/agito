# Checking selectors

Pages change, and selectors stop finding what they found. `agito check-selectors` reads the
tests, opens the pages they run on, and reports each locator call that no longer finds its
element. When the call was written by [`agito record`](recording.md) or
[`agito codegen`](generating-page-objects.md), it also finds the element the call meant and
suggests a new selector for it, and with `--fix` writes that selector into the test.

```sh
agito check-selectors tests
```

```text
STATUS    CALL                                               FILE:LINE                            MATCHES
--------- -------------------------------------------------- ------------------------------------ -------
BROKEN    locator("css=button.go")                           tests/login.rs:3                           0
  -> repair (high, text): locator("text=Sign in")
  -> repair (high, css): locator("css=main > form > button.primary")
HEALTHY   get_by_role("link", Some("Help"))                  tests/login.rs:4                           1
AMBIGUOUS locator("button")                                  tests/login.rs:5                           2
SKIPPED   locator("a")                                       tests/login.rs:6                           0
  -> it is called on the result of `locator`, so it searches only part of the page

Total 4  |  1 healthy  |  1 broken  |  1 ambiguous  |  1 skipped
```

The options are in the [command-line reference](../reference/cli.md#agito-check-selectors).

## What is checked

Every call to `locator`, `get_by_role`, `get_by_text`, `get_by_text_exact`, `get_by_label`,
`get_by_placeholder`, `get_by_title`, `get_by_alt_text` and `get_by_test_id` in the `.rs`
files given (`tests` by default; directories are searched, leaving out `target`), whose first
argument is a string literal. Calls inside macros such as `assert!` are found too.

Each is counted on its page, as the test makes it:

| Status | Meaning |
|---|---|
| `HEALTHY` | It matches one element |
| `BROKEN` | It matches none |
| `AMBIGUOUS` | It matches more than one: fine for a test that takes the first or counts them, a failure for one that clicks |
| `SKIPPED` | It was not checked; the line under it says why |

Some calls cannot be checked, and are skipped:

- A selector that is not a string literal (`page.locator(selector)` in a helper,
  `&format!(...)`) cannot be read without running the code. These are listed as warnings.
- A call on another locator or a frame (`form.locator("button")`,
  `page.locator("li").first().get_by_test_id("x")`) searches part of the page only.
- A selector of a plugin's strategy: the plugin is registered by the tests, which
  `check-selectors` does not run.

A `get_by_role` whose name is not `None` or `Some("...")` is checked without the name. If it
then matches nothing it is broken, since a name only narrows what it matches; otherwise it is
skipped.

## Which page

A call recorded by `agito record` or `agito codegen` is in the
[selector manifest](recording.md#the-selector-manifest) next to its file, which gives the page
it was recorded on. Those manifests (`login.selectors.json` beside `login.rs`) are read
without being asked for; `--manifest` adds others.

Calls the manifests do not list are checked on the page `--base-url` names, or skipped without
it. With neither a manifest nor `--base-url`, there is nothing to check against, and the
command says so.

## Repairs

A broken call that a manifest lists has its element's fingerprint: its tag, identifying
attributes, text and nearest ancestors. The page is searched for the element that fits it, and
how well it fits is the repair's confidence:

| Confidence | The element found |
|---|---|
| high | has the same fingerprint: only something the fingerprint leaves out changed, such as a class or its position |
| medium | is the only one with the same tag and identifying attributes (all of them, or at least three) |
| low | is the only one with the same tag and ancestors |

The new selectors come from the context's selector strategies in priority order, as when
recording, each kept only if it matches that element and nothing else, and each written as the
call to replace the broken one with: `get_by_test_id("...")` for a test id, `locator("...")`
for the rest.

## Fixing

`--fix` writes the best repair of each broken call whose confidence is high into its file,
replacing the call from its method's name to its closing parenthesis and leaving the rest of
the file as it was. Each changed file is copied to `<file>.bak` first, unless `--no-backup` is
given. The manifest entry is updated to the new selector, so the next check still finds it.

Medium and low repairs are listed but not written: the element may not be the one the test
meant, so they are for you to look at. Run `cargo fmt` afterwards if a new selector makes a
line too long.

## In CI

`--ci` makes the command fail when a selector is broken and was not fixed, and `--json` writes
the results, repairs included, to a file:

```sh
agito check-selectors tests --ci --json target/selectors.json
```

## From your own code

The checker is in `agito-recorder`, as `agito_recorder::check`:

```rust,ignore
use agito_recorder::check::{CheckOptions, Manifests, check_selectors, scan_paths};

let scanned = scan_paths(&["tests".into()])?;
let mut manifests = Manifests::new();
manifests.load(std::path::Path::new("tests/login.selectors.json"))?;
let results = check_selectors(&page, scanned.calls, &manifests, &CheckOptions::default()).await;
```

`apply_fixes` writes the repairs, and `Manifests::save` the updated manifests.
