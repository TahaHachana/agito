//! Runs `agito check-selectors` end to end: a test file, its selector manifest and a page on
//! disk that changed since the selectors were recorded.
#![cfg(feature = "integration")]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Output};

use agito_recorder::{Fingerprint, SelectorEntry, SelectorManifest};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agito-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn agito(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agito"))
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .expect("the agito binary runs")
}

const TEST: &str = r##"#[agito::test]
async fn signs_in(page: Page) -> agito::Result<()> {
    page.locator("css=button.go").click().await?;
    page.get_by_text("Cancel").click().await?;
    page.locator("#gone").click().await?;
    Ok(())
}
"##;

#[test]
fn check_selectors_reports_and_fixes_broken_selectors() {
    let dir = scratch("check-selectors");
    // The sign-in button lost the class it was recorded by.
    let page = dir.join("login.html");
    std::fs::write(
        &page,
        "<!doctype html><main><form>\
         <button type=button class=primary>Sign in</button>\
         <button type=button>Cancel</button></form></main>",
    )
    .unwrap();
    let page_url = url::Url::from_file_path(&page).unwrap().to_string();
    let tests = dir.join("tests");
    std::fs::create_dir_all(&tests).unwrap();
    let source = tests.join("login.rs");
    std::fs::write(&source, TEST).unwrap();
    let manifest_path = tests.join("login.selectors.json");
    SelectorManifest {
        version: 1,
        entries: vec![SelectorEntry {
            selector: "css=button.go".into(),
            locator_method: "locator".into(),
            source_file: "tests/login.rs".into(),
            source_line: 3,
            page_url: page_url.clone(),
            fingerprint: Some(Fingerprint::new(
                "button",
                BTreeMap::from([("type".to_owned(), "button".to_owned())]),
                Some("Sign in".into()),
                "body > main > form",
            )),
        }],
    }
    .write(&manifest_path)
    .unwrap();

    // Checked, with --ci: the broken selector fails the run.
    let run = agito(&[
        "check-selectors".as_ref(),
        tests.as_os_str(),
        "--ci".as_ref(),
    ]);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(!run.status.success(), "{stdout}");
    assert!(
        stdout.contains("BROKEN    locator(\"css=button.go\")"),
        "{stdout}"
    );
    assert!(
        stdout.contains("  -> repair (high, text): locator(\"text=Sign in\")"),
        "{stdout}"
    );
    // No manifest entry gives the others a page.
    assert!(
        stdout.contains("SKIPPED   get_by_text(\"Cancel\")"),
        "{stdout}"
    );
    assert!(stdout.contains("SKIPPED   locator(\"#gone\")"), "{stdout}");
    assert!(
        stdout.contains("Total 3  |  0 healthy  |  1 broken  |  0 ambiguous  |  2 skipped"),
        "{stdout}"
    );
    assert_eq!(std::fs::read_to_string(&source).unwrap(), TEST);

    // Fixed: the source and the manifest are rewritten, and --ci passes.
    let json = dir.join("out/results.json");
    let run = agito(&[
        "check-selectors".as_ref(),
        tests.as_os_str(),
        "--ci".as_ref(),
        "--fix".as_ref(),
        "--json".as_ref(),
        json.as_os_str(),
    ]);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        stdout.contains("FIXED     locator(\"css=button.go\")"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Fixed 1 of 1 broken selector in 1 file; updated 1 manifest"),
        "{stdout}"
    );
    let fixed = std::fs::read_to_string(&source).unwrap();
    assert!(
        fixed.contains("    page.locator(\"text=Sign in\").click().await?;\n"),
        "{fixed}"
    );
    assert_eq!(
        std::fs::read_to_string(tests.join("login.rs.bak")).unwrap(),
        TEST
    );
    let manifest = SelectorManifest::read(&manifest_path).unwrap();
    assert_eq!(manifest.entries[0].selector, "text=Sign in");
    let results: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
    assert_eq!(results[0]["status"], "broken");
    assert_eq!(results[0]["fixed"], "locator(\"text=Sign in\")");
    assert_eq!(results[0]["call"]["line"], 3);
    assert_eq!(results[0]["repairs"][0]["confidence"], "high");
    assert_eq!(results[2]["status"], "skipped");

    // With the page as a base URL, the calls without a manifest entry are checked too.
    let run = agito(&[
        "check-selectors".as_ref(),
        source.as_os_str(),
        "--base-url".as_ref(),
        page.as_os_str(),
    ]);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{stdout}");
    assert!(
        stdout.contains("HEALTHY   locator(\"text=Sign in\")"),
        "{stdout}"
    );
    assert!(
        stdout.contains("HEALTHY   get_by_text(\"Cancel\")"),
        "{stdout}"
    );
    assert!(stdout.contains("BROKEN    locator(\"#gone\")"), "{stdout}");
    assert!(
        stdout.contains("no selector manifest records its element"),
        "{stdout}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_selectors_needs_a_manifest_or_a_page() {
    let dir = scratch("check-selectors-none");
    let source = dir.join("t.rs");
    std::fs::write(&source, "fn f() { page.locator(\"#a\"); }").unwrap();
    let run = agito(&["check-selectors".as_ref(), source.as_os_str()]);
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("--base-url"), "{stderr}");

    std::fs::write(&source, "fn f() {}").unwrap();
    let run = agito(&["check-selectors".as_ref(), source.as_os_str()]);
    assert!(run.status.success());
    assert!(String::from_utf8_lossy(&run.stdout).contains("No locator calls found"));
    std::fs::remove_dir_all(dir).unwrap();
}
