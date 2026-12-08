//! Generated with `agito codegen` from https://shop.test/login.
//!
//! Add methods of your own in another `impl` block, so that generating the page
//! object again does not overwrite them.

// A page object offers more than any one test uses.
#![allow(dead_code)]

use agito::{Locator, Page};

/// The page at https://shop.test/login.
#[derive(Clone)]
pub struct ShopTestLoginPage {
    page: Page,
}

impl ShopTestLoginPage {
    /// The URL the page object was generated from.
    pub const URL: &'static str = "https://shop.test/login";

    /// The page object over `page`.
    pub fn new(page: Page) -> Self {
        Self { page }
    }

    /// Opens [`Self::URL`].
    pub async fn goto(&self) -> agito::Result<()> {
        self.page.goto(Self::URL).await?;
        Ok(())
    }

    // Locators

    pub fn email_input(&self) -> Locator {
        self.page.locator("css=input[type=\"email\"][name=\"email\"]")
    }

    pub fn password_input(&self) -> Locator {
        self.page.locator("css=input[type=\"password\"][name=\"password\"]")
    }

    pub fn remember_checkbox(&self) -> Locator {
        self.page.locator("css=input[type=\"checkbox\"][name=\"remember\"]")
    }

    pub fn account_dropdown(&self) -> Locator {
        self.page.locator("css=[name=\"account\"]")
    }

    pub fn sign_in_button(&self) -> Locator {
        self.page.locator("css=#login > button")
    }

    // Form actions

    /// Fills in the form and submits it with `sign_in_button`.
    pub async fn submit_sign_in_form(&self, email: &str, password: &str) -> agito::Result<()> {
        self.email_input().fill(email).await?;
        self.password_input().fill(password).await?;
        self.sign_in_button().click().await
    }
}
