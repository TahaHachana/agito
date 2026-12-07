//! Runs `agito record` end to end: no one uses the window, so the test is the start page's
//! navigation, but it goes through the whole pipeline to the files on disk.
#![cfg(feature = "integration")]

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agito-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn record_writes_a_test_and_its_manifest() {
    let dir = scratch("record");
    let page = dir.join("start.html");
    std::fs::write(&page, "<!doctype html><title>Start</title><p>hi</p>").unwrap();
    let output = dir.join("tests/login.rs");

    let mut child = Command::new(env!("CARGO_BIN_EXE_agito"))
        .args(["record", "--headless", "--test-name", "logs_in", "-o"])
        .arg(&output)
        .arg("--url")
        .arg(&page)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("the agito binary runs");
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert!(line.starts_with("Recording."), "{line}");
    // Enter stops the recording.
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    let status = child.wait().unwrap();
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut stdout, &mut rest).unwrap();
    assert!(status.success(), "{rest}");
    assert!(rest.contains("Recorded 1 action to"), "{rest}");

    let source = std::fs::read_to_string(&output).unwrap();
    assert!(
        source.contains("#[agito::test]\nasync fn logs_in(page: Page)"),
        "{source}"
    );
    let url = url_of(&page);
    assert!(
        source.contains(&format!("page.goto({url:?}).await?;")),
        "{source}"
    );
    let manifest = std::fs::read_to_string(dir.join("tests/login.selectors.json")).unwrap();
    assert!(manifest.contains("\"entries\": []"), "{manifest}");

    // A second run refuses to overwrite the first.
    let again = Command::new(env!("CARGO_BIN_EXE_agito"))
        .args(["record", "--headless", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("--force"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn url_of(path: &std::path::Path) -> String {
    url::Url::from_file_path(std::path::absolute(path).unwrap())
        .unwrap()
        .into()
}

/// A browser a person started to be driven, killed when dropped.
struct RunningChrome {
    process: std::process::Child,
    profile: PathBuf,
    endpoint: String,
}

impl RunningChrome {
    fn start(url: &str) -> RunningChrome {
        let executable = agito::launch::finder::resolve(
            None,
            agito::LaunchOptions::default().executable_path.as_deref(),
        )
        .unwrap();
        let profile =
            std::env::temp_dir().join(format!("agito-record-connect-{}", std::process::id()));
        let mut process = Command::new(executable)
            .args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--no-first-run",
                "--no-sandbox",
                url,
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .stderr(Stdio::piped())
            .spawn()
            .expect("chrome starts");
        let mut lines = BufReader::new(process.stderr.take().unwrap()).lines();
        let endpoint = loop {
            let line = lines.next().expect("chrome printed its endpoint").unwrap();
            if let Some(url) = line.strip_prefix("DevTools listening on ") {
                break url.trim().to_owned();
            }
        };
        std::thread::spawn(move || lines.for_each(drop));
        RunningChrome {
            process,
            profile,
            endpoint,
        }
    }

    /// The URLs of the browser's open tabs.
    fn tabs(&self) -> Vec<String> {
        let port = self
            .endpoint
            .trim_start_matches("ws://")
            .split(['/'])
            .next()
            .unwrap()
            .to_owned();
        let targets: Vec<serde_json::Value> = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async {
                reqwest::get(format!("http://{port}/json/list"))
                    .await?
                    .json()
                    .await
            })
            .unwrap();
        targets
            .iter()
            .filter(|t| t["type"] == "page")
            .map(|t| t["url"].as_str().unwrap_or_default().to_owned())
            .collect()
    }
}

impl Drop for RunningChrome {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

#[test]
fn record_connects_to_a_running_browser_and_leaves_it_running() {
    let dir = scratch("record-connect");
    let chrome = RunningChrome::start("about:blank");
    let output = dir.join("recorded.rs");
    let page = dir.join("start.html");
    std::fs::write(&page, "<!doctype html><title>Start</title>").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_agito"))
        .args(["record", "--connect", &chrome.endpoint, "-o"])
        .arg(&output)
        .arg("--url")
        .arg(&page)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert!(line.starts_with("Recording."), "{line}");
    let url = url_of(&page);
    assert!(chrome.tabs().contains(&url), "{:?}", chrome.tabs());
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    assert!(child.wait().unwrap().success());

    assert!(std::fs::read_to_string(&output).unwrap().contains(&url));
    // The recording window is gone, the person's own tab is not.
    assert_eq!(chrome.tabs(), vec!["about:blank".to_owned()]);
    std::fs::remove_dir_all(dir).unwrap();
}
