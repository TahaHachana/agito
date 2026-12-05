//! Two tests that each run one branch of the same page's script, for
//! `agito run --coverage`.
#![cfg(feature = "browser")]

use agito::Page;

/// `pick` has six lines of code: calling it with `true` runs five, with `false` four, and
/// both runs together cover it all. One of the two CSS rules applies.
const PAGE: &str = "data:text/html,<title>coverage</title>\
    <style>.used { color: red } .unused { color: blue }</style>\
    <p class=used>hi</p>\
    <script>\nfunction pick(a) {\n  if (a) {\n    return 1;\n  }\n  return 2;\n}\n</script>";

#[agito::test]
async fn takes_one_branch(page: Page) -> agito::Result<()> {
    page.goto(PAGE).await?;
    assert_eq!(page.evaluate::<u32>("pick(true)").await?, 1);
    Ok(())
}

#[agito::test]
async fn takes_the_other_branch(page: Page) -> agito::Result<()> {
    page.goto(PAGE).await?;
    assert_eq!(page.evaluate::<u32>("pick(false)").await?, 2);
    Ok(())
}
