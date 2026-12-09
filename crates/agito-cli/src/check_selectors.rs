//! `agito check-selectors`: finds the locator calls in Rust sources, checks each against
//! its page, and repairs the broken ones from their selector manifests.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agito::{ContextOptions, LaunchOptions};
use agito_recorder::check::{
    CheckOptions, CheckResult, CheckStatus, FixReport, Manifests, apply_fixes, check_selectors,
    scan_paths,
};
use anyhow::{Context, Result, bail};
use clap::Args;

#[derive(Args, Debug)]
pub struct CheckSelectorsArgs {
    /// Rust files, or directories to search for them.
    #[arg(default_value = "tests")]
    pub paths: Vec<PathBuf>,

    /// A selector manifest (*.selectors.json) giving the page and element of each recorded
    /// selector. Repeatable. The manifest next to each source file (login.selectors.json
    /// beside login.rs), as agito record and agito codegen write it, is read too.
    #[arg(long)]
    pub manifest: Vec<PathBuf>,

    /// The page to check the calls in that no manifest gives a page for: a URL, a local HTML
    /// file or a host name. Without it they are skipped.
    #[arg(long)]
    pub base_url: Option<String>,

    /// Exit with a failure when a selector is broken (and was not fixed).
    #[arg(long)]
    pub ci: bool,

    /// Also write the results as JSON to this file.
    #[arg(long)]
    pub json: Option<PathBuf>,

    /// Write the sure repairs (high confidence: the element is the one recorded) into the
    /// sources, and update the manifests to match.
    #[arg(long)]
    pub fix: bool,

    /// With --fix, do not copy each changed file to <file>.bak first.
    #[arg(long, requires = "fix")]
    pub no_backup: bool,

    /// How long to wait for each page to load, in milliseconds.
    #[arg(long, default_value_t = 30_000)]
    pub timeout: u64,
}

/// Runs the check. Returns false when --ci should fail the run.
pub async fn check(args: CheckSelectorsArgs) -> Result<bool> {
    let scanned = scan_paths(&args.paths).context("could not read the sources")?;
    for w in &scanned.warnings {
        if w.line == 0 {
            eprintln!("warning: {}: {}", w.file.display(), w.message);
        } else {
            eprintln!("warning: {}:{}: {}", w.file.display(), w.line, w.message);
        }
    }
    if scanned.calls.is_empty() {
        println!("No locator calls found. Nothing to check.");
        return Ok(true);
    }

    let mut manifests = Manifests::new();
    for path in &args.manifest {
        manifests
            .load(path)
            .with_context(|| format!("could not read the manifest {}", path.display()))?;
    }
    let mut sources: Vec<&Path> = scanned.calls.iter().map(|c| c.file.as_path()).collect();
    sources.dedup();
    manifests
        .load_beside(&sources)
        .context("could not read a selector manifest")?;
    if manifests.is_empty() && args.base_url.is_none() {
        bail!(
            "no selector manifest was found next to the sources, so there is no page to check              the calls in: give one with --manifest, or a page with --base-url"
        );
    }

    let options = CheckOptions {
        base_url: args
            .base_url
            .as_deref()
            .map(crate::capture::target_url)
            .transpose()?,
        timeout: Duration::from_millis(args.timeout),
    };
    let mut results = run_checks(scanned.calls, &manifests, &options).await?;

    let report = if args.fix {
        let report = apply_fixes(&mut results, &mut manifests, !args.no_backup);
        let updated = manifests
            .save()
            .context("could not update a selector manifest")?;
        Some((report, updated))
    } else {
        None
    };

    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    print!("{}", table(&results, color));
    if let Some((report, updated)) = &report {
        println!("{}", fix_summary(&results, report, updated, color));
    }
    if let Some(path) = &args.json {
        write_json(path, &results)?;
    }

    let broken = results
        .iter()
        .any(|r| r.status == CheckStatus::Broken && r.fixed.is_none());
    Ok(!(args.ci && broken))
}

/// Checks the calls in a headless browser.
async fn run_checks(
    calls: Vec<agito_recorder::check::LocatorCall>,
    manifests: &Manifests,
    options: &CheckOptions,
) -> Result<Vec<CheckResult>> {
    let browser = agito::launch(LaunchOptions {
        headless: true,
        ..Default::default()
    })
    .await
    .context("could not launch a browser (run `agito install` to download one)")?;
    let outcome = async {
        let page = browser.new_page(ContextOptions::default()).await?;
        Ok(check_selectors(&page, calls, manifests, options).await)
    }
    .await;
    if let Err(err) = browser.close().await {
        eprintln!("warning: the browser did not close cleanly: {err}");
    }
    outcome
}

const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const YELLOW: &str = "\x1b[33m";
const GRAY: &str = "\x1b[90m";
const RESET: &str = "\x1b[0m";

const STATUS_WIDTH: usize = 9;
const CALL_WIDTH: usize = 50;
const LOCATION_WIDTH: usize = 36;

fn paint(color: bool, code: &str, text: &str) -> String {
    if color {
        format!("{code}{text}{RESET}")
    } else {
        text.to_owned()
    }
}

/// The results as a table, a row per call with its repairs and notes under it, then the
/// totals.
fn table(results: &[CheckResult], color: bool) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{:<STATUS_WIDTH$} {:<CALL_WIDTH$} {:<LOCATION_WIDTH$} MATCHES\n",
        "STATUS", "CALL", "FILE:LINE"
    ));
    out.push_str(&format!(
        "{} {} {} -------\n",
        "-".repeat(STATUS_WIDTH),
        "-".repeat(CALL_WIDTH),
        "-".repeat(LOCATION_WIDTH)
    ));
    for r in results {
        let (label, code) = match (r.fixed.is_some(), r.status) {
            (true, _) => ("FIXED", GREEN),
            (_, CheckStatus::Healthy) => ("HEALTHY", GREEN),
            (_, CheckStatus::Broken) => ("BROKEN", RED),
            (_, CheckStatus::Ambiguous) => ("AMBIGUOUS", YELLOW),
            (_, CheckStatus::Skipped) => ("SKIPPED", GRAY),
        };
        let location = format!("{}:{}", r.call.file.display(), r.call.line);
        out.push_str(&format!(
            "{} {:<CALL_WIDTH$} {:<LOCATION_WIDTH$} {:>7}\n",
            paint(color, code, &format!("{label:<STATUS_WIDTH$}")),
            truncate(&r.call.code, CALL_WIDTH),
            truncate_start(&location, LOCATION_WIDTH),
            r.match_count
        ));
        for repair in &r.repairs {
            let line = format!(
                "  -> repair ({}, {}): {}",
                format!("{:?}", repair.confidence).to_lowercase(),
                repair.strategy,
                repair.replacement
            );
            out.push_str(&paint(color, GRAY, &line));
            out.push('\n');
        }
        if let Some(fixed) = &r.fixed {
            out.push_str(&paint(color, GREEN, &format!("  -> fixed: {fixed}")));
            out.push('\n');
        }
        if let Some(error) = &r.fix_error {
            out.push_str(&paint(color, YELLOW, &format!("  -> not fixed: {error}")));
            out.push('\n');
        }
        if let Some(note) = &r.note {
            out.push_str(&paint(color, GRAY, &format!("  -> {note}")));
            out.push('\n');
        }
    }
    let count = |s: CheckStatus| results.iter().filter(|r| r.status == s).count();
    out.push('\n');
    out.push_str(&format!(
        "Total {}  |  {}  |  {}  |  {}  |  {}\n",
        results.len(),
        paint(
            color,
            GREEN,
            &format!("{} healthy", count(CheckStatus::Healthy))
        ),
        paint(
            color,
            RED,
            &format!("{} broken", count(CheckStatus::Broken))
        ),
        paint(
            color,
            YELLOW,
            &format!("{} ambiguous", count(CheckStatus::Ambiguous))
        ),
        paint(
            color,
            GRAY,
            &format!("{} skipped", count(CheckStatus::Skipped))
        ),
    ));
    out
}

fn fix_summary(
    results: &[CheckResult],
    report: &FixReport,
    updated: &[PathBuf],
    color: bool,
) -> String {
    let broken = results
        .iter()
        .filter(|r| r.status == CheckStatus::Broken)
        .count();
    let mut line = format!(
        "Fixed {} of {broken} broken {} in {}",
        report.applied,
        if broken == 1 { "selector" } else { "selectors" },
        plural(report.files.len(), "file", "files"),
    );
    if !updated.is_empty() {
        line.push_str(&format!(
            "; updated {}",
            plural(updated.len(), "manifest", "manifests")
        ));
    }
    if report.applied < broken {
        line.push_str(". Only high-confidence repairs are written; apply the others by hand.");
    }
    paint(color, GREEN, &line)
}

fn write_json(path: &Path, results: &[CheckResult]) -> Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("could not create {}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(results)?;
    std::fs::write(path, json + "\n").with_context(|| format!("could not write {}", path.display()))
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let kept: String = text.chars().take(width - 1).collect();
    format!("{kept}…")
}

/// Keeps the end, where the file name and line are.
fn truncate_start(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        return text.to_owned();
    }
    let kept: String = text.chars().skip(count - (width - 1)).collect();
    format!("…{kept}")
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_to_fit() {
        assert_eq!(truncate("abcdef", 6), "abcdef");
        assert_eq!(truncate("abcdefg", 6), "abcde…");
        assert_eq!(truncate_start("tests/a/b/login.rs:12", 12), "…login.rs:12");
    }
}
