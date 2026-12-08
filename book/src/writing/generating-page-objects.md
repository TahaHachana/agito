# Generating page objects

`agito codegen` opens a page, finds what can be clicked, typed into or chosen on it, and
writes a [page object](page-objects.md) for it: a struct with a method returning a
`Locator` for each element, and a method for each form that fills it in and submits it.

```sh
agito codegen https://shop.test/login -o tests/pages
```

This writes `tests/pages/shop_test_login_page.rs`, holding `ShopTestLoginPage`, and a
[selector manifest](recording.md#the-selector-manifest) next to it,
`tests/pages/shop_test_login_page.selectors.json`. Several pages can be given at once, each
getting a file of its own. The options are in the
[command-line reference](../reference/cli.md#agito-codegen).

## What a page object looks like

This is the one generated for the book's demo shop's sign-in page:

```rust,ignore
{{#include ../../../samples/agito-samples/tests/generated/shop_test_login_page.rs}}
```

A test takes it in as a module and uses it:

```rust,ignore
#[path = "pages/shop_test_login_page.rs"]
mod shop_test_login_page;

use shop_test_login_page::ShopTestLoginPage;

#[agito::test]
async fn signs_in(page: Page) -> agito::Result<()> {
    let login = ShopTestLoginPage::new(page.clone());
    login.goto().await?;
    login.submit_sign_in_form("ada@example.com", "secret").await?;
    expect(&page.get_by_role("status", None))
        .to_have_text("Welcome, ada@example.com")
        .await
}
```

The samples check the file above against a fresh generation on every CI run, and sign in
through it.

## What is found

The elements are inputs (but hidden ones), buttons, selects, text areas, links and elements
with `role="button"`, leaving out disabled ones, in document order, all in the main frame.

Each method is named for the element's `id`, else its `name`, `aria-label`, placeholder or
text, followed by what it is: `_input`, `_button`, `_checkbox`, `_radio`, `_dropdown`,
`_link` or `_element`. A name that repeats gets `_2`, `_3` and on.

A form gets a `submit_..._form` method when it has a field to type into and a button: it
takes a `&str` for each text, email, password, search, telephone, URL or number input and each
text area, fills them in, and clicks the button. Checkboxes and selects are left for the test
to set through their own methods.

The struct is named for the URL's host and path, `ShopTestLoginPage` for
`https://shop.test/login`; a local file is named for the file alone.

## How selectors are chosen

As in [recording](recording.md#how-selectors-are-chosen), the context's selector strategies
are asked in priority order, `data-testid` first, plugins' included, and the first selector
matching the element and nothing else wins. Before falling back on a CSS path, which breaks
when the layout changes, a selector from the element's own attributes is tried: its type and
`name`, `name` alone, its placeholder, a link's `href`, a submit button's type, or its
`aria-label`.

`--selector-priority` puts some strategies first, for an application whose test ids are not
the best handle:

```sh
agito codegen https://app.example.com --selector-priority text,data-testid
```

An element no selector could single out is listed as a `// TODO` comment in the struct.

## Narrowing it down, and finding more

- `--scope ".modal"` only looks inside the first element the CSS selector matches: a dialog,
  a form, a panel.
- `--detect-listeners` also finds elements that script made interactive: a `<div>` with a
  pointer cursor or a `tabindex`, and a click, key or input listener of its own. Listeners a
  framework attaches higher up the page, as React does, are not seen.

## Pages that need a person first

`--headed` shows the browser and waits for Enter before analyzing each page, so you can sign
in, open a menu or fill in a step first. With no URL, the window opens blank and you open
the page yourself.

`--connect` uses a browser that is already running, with its logins:

```sh
chrome --remote-debugging-port=9222 &
agito codegen --connect http://localhost:9222
```

With no URL, the browser's active tab is analyzed as it is. URLs given open in a tab of
agito's own, which is closed afterwards.

## Generating again

agito will not overwrite a page object without `--force`. Keep the methods you add to a page
object in an `impl` block of your own, in another file, so the generated one can be replaced
when the page changes:

```rust,ignore
impl ShopTestLoginPage {
    pub async fn sign_in_as_ada(&self) -> agito::Result<()> {
        self.submit_sign_in_form("ada@example.com", "secret").await
    }
}
```

## From your own code

The generator is part of the `agito-recorder` library:

```rust,ignore
use agito_recorder::{
    AnalysisOptions, PageObjectOptions, analyze_page, emit_page_object, page_struct_name,
};

let elements = analyze_page(&page, &AnalysisOptions::default()).await?;
let generated = emit_page_object(
    &elements,
    &PageObjectOptions {
        struct_name: page_struct_name(&page.url()),
        page_url: page.url(),
    },
);
std::fs::write("tests/pages/login.rs", generated.source)?;
```

Each element `analyze_page` returns carries what was read from the page, its selector, its
method name and its fingerprint, so you can write them in another form. AI agents get the
same through the MCP server's [`generate_pom` tool](../mcp.md#generating-page-objects).
