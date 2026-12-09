# Recording a test

`agito record` opens a browser window, watches what you do in it, and writes it down as an
`#[agito::test]` function. It is a quick way to start a test: record the steps, then add the
assertions that say what should have happened.

```sh
agito record --url https://shop.test/ -o tests/search.rs --test-name searches_for_a_lamp
```

Use the page, then press Enter in the terminal (or close the window) to stop. agito writes
the test to `tests/search.rs` and a [selector manifest](#the-selector-manifest) next to it,
`tests/search.selectors.json`. The options are in the
[command-line reference](../reference/cli.md#agito-record).

## What a recording looks like

This is a short session in the book's demo shop: empty the cart (answering the dialog that
asks to confirm), type a search and submit it.

```rust,ignore
{{#include ../../../samples/agito-samples/tests/recorded/shop.rs}}
```

The samples check this file against a fresh recording of the same session on every CI run,
and run the test in it.

## What is recorded

| You do | The test does |
|---|---|
| Open a page by typing its address | `page.goto(url)` |
| Click, right-click, double-click, click with Shift held | `click()`, `click_with(ClickOptions { .. })`, `dblclick()` |
| Type into a field | `fill(value)`, with the field's value once you stopped typing |
| Press Enter, Tab, an arrow key, or a shortcut such as Ctrl+A | `page.keyboard().press("Control+a")` |
| Choose options in a `<select>` | `select_option(&[values])` |
| Tick or untick a checkbox, pick a radio button | `check()`, `uncheck()` |
| Answer an `alert`, `confirm` or `prompt` | A dialog handler, set up before the first step, that answers the same way |
| Turn the mouse wheel | `page.mouse().wheel(dx, dy)` |
| Open a file picker | A commented-out `set_input_files`: the recorder cannot see which files you would choose |
| Click a link or submit a form | The click, then a comment saying where the page went |

A navigation that follows a click or a key press is written as a comment rather than a
`goto`, since replaying the click navigates again. With `--preserve-timing`, the test waits
between steps as long as you did, for pages that need the time.

Only the main frame of the first page is recorded: actions inside iframes and in popups are
not.

## How selectors are chosen

For each element you act on, the recorder asks the context's
[selector strategies](locators.md) for a selector, highest priority first: `data-testid`,
then text, then CSS. The first selector that matches that element and nothing else wins.
Strategies a [plugin](../extending.md) registers take part too, by their priority, so a
plugin can teach the recorder your application's conventions.

Selectors are written the idiomatic way where there is one: `get_by_test_id("go")` for a
`data-testid`, `get_by_role(...)` for a `role=` selector, and `page.locator(...)` otherwise.
When no strategy can single out the element, the step is written as a `// TODO` comment with
where you clicked.

The selector is worked out the moment you press the mouse button, while the element is still
there: a link or a submit button takes the page to its next document as soon as you let go.
A page that navigates on the press itself can still win that race; the step is then a
`// TODO`.

Recorded selectors are a starting point. CSS paths such as `main > form > label > input`
break when the layout changes; where you can, add a `data-testid` to the element, or
replace the call with a [`get_by_role` or `get_by_label`](locators.md).

## The selector manifest

The manifest lists each locator in the generated file with its line, the page it was
recorded on, and a fingerprint of the element: its tag, identifying attributes (`id`,
`name`, `role`, `data-testid`, `aria-label`, `type`, `href`), text, nearest ancestors and a
hash of them.

```json
{
  "version": 1,
  "entries": [
    {
      "selector": "text=Empty cart",
      "locatorMethod": "locator",
      "sourceFile": "tests/search.rs",
      "sourceLine": 22,
      "pageUrl": "https://shop.test/",
      "fingerprint": {
        "tagName": "button",
        "keyAttributes": { "id": "empty" },
        "visibleText": "Empty cart",
        "ancestorPath": "html > body > main",
        "hash": "…"
      }
    }
  ]
}
```

When the page changes and a selector stops matching, the fingerprint is what identifies the
element it meant. [`agito check-selectors`](checking-selectors.md) uses it to suggest a
repair, and with `--fix` writes it into the test.

## Recording in a browser you already have open

`--connect` records in a running browser instead of launching one, which keeps its logins:

```sh
chrome --remote-debugging-port=9222 &
agito record --connect http://localhost:9222 --url https://app.example.com
```

agito opens a window in the browser's own profile, so you are signed in wherever you were,
records in it, and closes it afterwards, leaving the browser running. The `--width` and
`--height` options do not apply there.

## From your own code

The recorder is a library, `agito-recorder`, for tools of your own:

```rust,ignore
use agito_recorder::{EmitOptions, Recorder, RecorderOptions, emit_test};

let recorder = Recorder::start(&page, RecorderOptions::default()).await?;
// ... someone uses the page ...
let actions = recorder.stop().await;
let test = emit_test(&actions, &EmitOptions::default());
std::fs::write("tests/recorded.rs", test.source)?;
```

`recorder.stop()` returns the recorded actions, each with its selector and fingerprint, so
you can write them in another form.
