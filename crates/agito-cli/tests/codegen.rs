//! Runs `agito codegen` end to end, from a page on disk to the page object and its manifest.
#![cfg(feature = "integration")]

use std::path::PathBuf;
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agito-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn agito(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agito"))
        .args(args)
        .output()
        .expect("the agito binary runs")
}

#[test]
fn codegen_writes_a_page_object_and_its_manifest() {
    let dir = scratch("codegen");
    let page = dir.join("login.html");
    std::fs::write(
        &page,
        "<!doctype html><title>Sign in</title><form>\
         <input name=email placeholder=Email><input type=password name=password>\
         <button>Sign in</button></form>",
    )
    .unwrap();
    let out = dir.join("pages");

    let run = agito(&[
        "codegen".as_ref(),
        page.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
    ]);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(stdout.contains("(LoginPage: 3 elements)"), "{stdout}");
    assert!(stdout.contains("(3 entries)"), "{stdout}");

    let source = std::fs::read_to_string(out.join("login_page.rs")).unwrap();
    assert!(source.contains("pub struct LoginPage {"), "{source}");
    assert!(
        source.contains(
            "pub async fn submit_sign_in_form(&self, email: &str, password: &str) -> agito::Result<()> {"
        ),
        "{source}"
    );
    let manifest = std::fs::read_to_string(out.join("login_page.selectors.json")).unwrap();
    assert!(
        manifest.contains("\"locatorMethod\": \"locator\""),
        "{manifest}"
    );
    assert!(manifest.contains("\"tagName\": \"button\""), "{manifest}");

    // A second run refuses to overwrite the first.
    let again = agito(&[
        "codegen".as_ref(),
        page.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
    ]);
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("--force"));

    // An unknown strategy is named, with the ones there are.
    let unknown = agito(&[
        "codegen".as_ref(),
        page.as_os_str(),
        "--force".as_ref(),
        "--selector-priority".as_ref(),
        "role,testid".as_ref(),
    ]);
    assert!(!unknown.status.success());
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(stderr.contains("\"testid\""), "{stderr}");
    assert!(stderr.contains("data-testid"), "{stderr}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn codegen_needs_something_to_analyze() {
    let run = agito(&["codegen".as_ref()]);
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("--connect or --headed"));
}
