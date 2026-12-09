//! Selector checks: find the locator calls in a test suite, see whether each still finds
//! one element on its page, and suggest (or make) a repair for those that find none. This is
//! `agito check-selectors`. A port of Motus's `CheckSelectorsRunner`.
//!
//! 1. [`scan_paths`] reads the calls from Rust sources with `syn`.
//! 2. [`Manifests`] holds the selector manifests `agito record` and `agito codegen` wrote:
//!    they give each recorded selector its page and its element's [`Fingerprint`].
//! 3. [`check_selectors`] opens each page and counts what each call matches. For a broken
//!    call with a fingerprint, it finds the element that fits the fingerprint and makes new
//!    selectors for it: [`Repair`]s.
//! 4. [`apply_fixes`] writes the sure repairs into the sources, and records them in the
//!    manifests.

mod repair;
mod rewrite;
mod scan;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agito::{NavigateOptions, Page, WaitUntil};
use serde::Serialize;

use crate::fingerprint::Fingerprint;
use crate::manifest::{SelectorEntry, SelectorManifest, manifest_path_for};

pub use repair::{Confidence, Repair, find_repairs};
pub use rewrite::{FixReport, apply_fixes};
pub use scan::{LOCATOR_METHODS, LocatorCall, ScanResult, ScanWarning, scan_paths, scan_source};

/// What a check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    /// The call matches one element.
    Healthy,
    /// It matches none.
    Broken,
    /// It matches more than one. A test that takes the first, or counts them, is fine.
    Ambiguous,
    /// It was not checked: see the note.
    Skipped,
}

/// The check of one locator call.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    /// What the check found.
    pub status: CheckStatus,
    /// The call.
    pub call: LocatorCall,
    /// The page it was checked in.
    pub page_url: Option<String>,
    /// How many elements it matched.
    pub match_count: usize,
    /// Replacements for a broken call, best first.
    pub repairs: Vec<Repair>,
    /// Why it was skipped, or more on what was found.
    pub note: Option<String>,
    /// The replacement [`apply_fixes`] wrote into the source.
    pub fixed: Option<String>,
    /// Why a fix could not be written.
    pub fix_error: Option<String>,
    /// The manifest entry for the call.
    #[serde(skip)]
    pub entry: Option<EntryRef>,
}

impl CheckResult {
    fn new(call: LocatorCall, status: CheckStatus) -> CheckResult {
        CheckResult {
            status,
            call,
            page_url: None,
            match_count: 0,
            repairs: Vec::new(),
            note: None,
            fixed: None,
            fix_error: None,
            entry: None,
        }
    }

    fn skipped(call: LocatorCall, note: impl Into<String>) -> CheckResult {
        CheckResult {
            note: Some(note.into()),
            ..CheckResult::new(call, CheckStatus::Skipped)
        }
    }
}

/// Where an entry is in [`Manifests`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryRef {
    manifest: usize,
    entry: usize,
}

/// Selector manifests, to look a locator call's page and fingerprint up in.
#[derive(Debug, Default)]
pub struct Manifests {
    manifests: Vec<(PathBuf, SelectorManifest)>,
    changed: Vec<bool>,
    by_key: HashMap<(String, String), Vec<EntryRef>>,
}

impl Manifests {
    /// No manifests.
    pub fn new() -> Manifests {
        Manifests::default()
    }

    /// Adds a manifest read from `path`.
    pub fn add(&mut self, path: PathBuf, manifest: SelectorManifest) {
        let index = self.manifests.len();
        for (i, entry) in manifest.entries.iter().enumerate() {
            self.by_key
                .entry((entry.selector.clone(), entry.locator_method.clone()))
                .or_default()
                .push(EntryRef {
                    manifest: index,
                    entry: i,
                });
        }
        self.manifests.push((path, manifest));
        self.changed.push(false);
    }

    /// Reads the manifest at `path` and adds it, unless it was added already.
    pub fn load(&mut self, path: &Path) -> std::io::Result<()> {
        if self.manifests.iter().any(|(p, _)| same_file(p, path)) {
            return Ok(());
        }
        let manifest = SelectorManifest::read(path)?;
        self.add(path.to_owned(), manifest);
        Ok(())
    }

    /// Adds the manifests next to `sources`, as `agito record` and `agito codegen` write
    /// them: `login.selectors.json` beside `login.rs`. Returns those it found.
    pub fn load_beside(&mut self, sources: &[&Path]) -> std::io::Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        for source in sources {
            let path = manifest_path_for(source);
            if path.is_file() && !self.manifests.iter().any(|(p, _)| same_file(p, &path)) {
                self.load(&path)?;
                found.push(path);
            }
        }
        Ok(found)
    }

    /// The paths of the manifests.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.manifests.iter().map(|(p, _)| p.as_path())
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.manifests.is_empty()
    }

    /// The entry for `call`: one with its selector and method, preferring one recorded for
    /// its file.
    pub fn find(&self, call: &LocatorCall) -> Option<EntryRef> {
        let refs = self
            .by_key
            .get(&(call.manifest_selector(), call.method.clone()))?;
        refs.iter()
            .find(|r| call.file.ends_with(&self.entry(**r).source_file))
            .or(refs.first())
            .copied()
    }

    /// The entry `r` refers to.
    pub fn entry(&self, r: EntryRef) -> &SelectorEntry {
        &self.manifests[r.manifest].1.entries[r.entry]
    }

    /// Records that the call for entry `r` now uses `repair`.
    pub fn record_fix(&mut self, r: EntryRef, repair: &Repair) {
        let entry = &mut self.manifests[r.manifest].1.entries[r.entry];
        entry.selector = repair.selector.clone();
        entry.locator_method = repair.locator_method.clone();
        self.changed[r.manifest] = true;
    }

    /// Writes the manifests that [`record_fix`](Self::record_fix) changed, and returns
    /// their paths.
    pub fn save(&mut self) -> std::io::Result<Vec<PathBuf>> {
        let mut written = Vec::new();
        for (i, (path, manifest)) in self.manifests.iter().enumerate() {
            if self.changed[i] {
                manifest.write(path)?;
                written.push(path.clone());
            }
        }
        self.changed.iter_mut().for_each(|c| *c = false);
        Ok(written)
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (a.canonicalize(), b.canonicalize()),
            (Ok(a), Ok(b)) if a == b
        )
}

/// How [`check_selectors`] works.
#[derive(Debug, Clone)]
pub struct CheckOptions {
    /// The page to check calls in that no manifest entry gives a page for. Without one,
    /// they are skipped.
    pub base_url: Option<String>,
    /// How long to wait for each page to load.
    pub timeout: Duration,
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            base_url: None,
            timeout: Duration::from_secs(30),
        }
    }
}

/// Checks each call in the page its manifest entry names, or `options.base_url`, using
/// `page` to open them. Results are in the order of `calls`.
pub async fn check_selectors(
    page: &Page,
    calls: Vec<LocatorCall>,
    manifests: &Manifests,
    options: &CheckOptions,
) -> Vec<CheckResult> {
    let mut results: Vec<CheckResult> = Vec::with_capacity(calls.len());
    // The pages to open, in the order first needed, with the calls to check in each.
    let mut pages: Vec<(String, Vec<usize>)> = Vec::new();
    for call in calls {
        if call.unchecked.is_some() && !call.check_without_name {
            let note = call.unchecked.clone().unwrap_or_default();
            results.push(CheckResult::skipped(call, note));
            continue;
        }
        let entry = manifests.find(&call);
        let url = entry
            .map(|r| manifests.entry(r).page_url.clone())
            .or_else(|| options.base_url.clone());
        let Some(url) = url else {
            results.push(CheckResult::skipped(
                call,
                "no selector manifest gives its page, and no base URL was given",
            ));
            continue;
        };
        let mut result = CheckResult::new(call, CheckStatus::Skipped);
        result.entry = entry;
        result.page_url = Some(url.clone());
        match pages.iter_mut().find(|(u, _)| *u == url) {
            Some((_, indices)) => indices.push(results.len()),
            None => pages.push((url, vec![results.len()])),
        }
        results.push(result);
    }

    for (url, indices) in pages {
        if let Err(e) = open(page, &url, options.timeout).await {
            for i in indices {
                results[i].note = Some(format!("could not open {url}: {e}"));
            }
            continue;
        }
        for i in indices {
            let fingerprint = results[i]
                .entry
                .and_then(|r| manifests.entry(r).fingerprint.clone());
            check_one(page, &mut results[i], fingerprint.as_ref()).await;
        }
    }
    results
}

/// Opens `url` and gives its scripts a moment to render.
async fn open(page: &Page, url: &str, timeout: Duration) -> agito::Result<()> {
    page.goto_with(
        url,
        NavigateOptions {
            wait_until: WaitUntil::Load,
            timeout: Some(timeout),
            ..Default::default()
        },
    )
    .await?;
    // A page that keeps the network busy is checked as it is.
    let _ = page
        .wait_for_load_state(WaitUntil::NetworkIdle, Some(Duration::from_secs(5)))
        .await;
    Ok(())
}

async fn check_one(page: &Page, result: &mut CheckResult, fingerprint: Option<&Fingerprint>) {
    let call = &result.call;
    let as_written = call.unchecked.is_none();
    let selector = if as_written {
        call.selector()
    } else {
        call.broadest_selector()
    };
    let count = match page.locator(&selector).count().await {
        Ok(n) => n,
        Err(e) => {
            let message = e.to_string();
            if message.contains("No selector strategy registered") {
                result.note = Some(format!(
                    "{message} (a plugin's strategy is not known outside the tests)"
                ));
            } else {
                result.status = CheckStatus::Broken;
                result.note = Some(format!("the selector failed: {message}"));
            }
            return;
        }
    };
    result.match_count = count;

    if !as_written {
        // Without the name, the call matches at least what it matches with it.
        let why = call.unchecked.clone().unwrap_or_default();
        if count == 0 {
            result.status = CheckStatus::Broken;
            result.note = Some(format!(
                "it matches nothing even without the name ({why}); no repair is suggested, \
                 since one would drop the name"
            ));
        } else {
            result.note = Some(format!(
                "{why}; without the name it matches {count}, so it cannot be checked as written"
            ));
        }
        return;
    }

    result.status = match count {
        0 => CheckStatus::Broken,
        1 => CheckStatus::Healthy,
        _ => CheckStatus::Ambiguous,
    };
    if result.status == CheckStatus::Broken {
        match fingerprint {
            Some(fingerprint) => {
                result.repairs = find_repairs(page, fingerprint).await;
                if result.repairs.is_empty() {
                    result.note =
                        Some("no element on the page fits the recorded fingerprint".to_owned());
                }
            }
            None if result.entry.is_none() => {
                result.note = Some(
                    "no selector manifest records its element, so no repair can be suggested"
                        .to_owned(),
                );
            }
            None => {}
        }
    }
}
