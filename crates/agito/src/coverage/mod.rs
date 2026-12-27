//! Code coverage: which JavaScript ran and which CSS rules applied while a page was used.
//!
//! [`Page::start_coverage`] starts counting, and [`Page::stop_coverage`] returns a
//! [`Coverage`]:
//!
//! - **JavaScript** comes from V8's precise block coverage, so a branch that never ran is
//!   uncovered even inside a function that did. Each script reports its ranges with their
//!   execution counts, the functions it holds, and its lines.
//! - **CSS** comes from the browser's rule-usage tracking: each style rule either applied to
//!   some element or did not.
//! - **Original files**: when a script or stylesheet names a source map, by a
//!   `sourceMappingURL` comment, its coverage is also carried back to the files the map points
//!   into, line by line. Maps are read from `data:` URLs, fetched by the browser over http(s)
//!   with the page's cookies, or read from disk for `file:` pages.
//!
//! A line counts when it holds code; blank lines do not. Its hits are the highest count of
//! the code on it, so a line is covered when any of it ran. Offsets are byte offsets into the
//! file's `source`.
//!
//! Coverages from several pages or tests add up with [`Coverage::merge`], and
//! [`CoverageThresholds`] sets the percentages a run must reach, checked with
//! [`expect`](crate::expect())'s [`to_meet_thresholds`](crate::expect::CoverageAssertions::to_meet_thresholds).
//!
//! A context counts every page it opens when [`ContextOptions::coverage`] is set, and adds
//! each page's coverage up as the page closes: [`BrowserContext::coverage`] returns the total.
//! This is how `#[agito::test]` counts coverage when the `coverage` section of
//! `agito.config.json` enables it, and how `agito run --coverage` reports on a whole run.
//!
//! [`ContextOptions::coverage`]: crate::ContextOptions::coverage
//! [`BrowserContext::coverage`]: crate::BrowserContext::coverage
//!
//! Scripts without a URL, such as `eval` code and the scripts agito itself runs in the page,
//! are left out unless [`CoverageOptions::include_anonymous`] is set. Counting spans the
//! page's navigations, but a script the browser has let go of by the time coverage stops,
//! such as one from a document navigated away from, may be missing. Out-of-process iframes
//! are counted too, while they stay attached. Workers are not.

mod css;
mod ranges;
mod source_map;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use agito_protocol::cdp::{
    css as cdp_css, debugger as cdp_debugger, dom as cdp_dom, network as cdp_network,
    profiler as cdp_profiler,
};
use futures::FutureExt;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{Error, Result};
use crate::page::Page;
use crate::transport::{EventStream, Session};

use source_map::SourceMap;

/// The variable naming the directory `#[agito::test]` writes each test's coverage to.
/// `agito run` sets it.
pub const DIR_ENV: &str = "AGITO_COVERAGE_DIR";

/// What [`Page::start_coverage`] counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageOptions {
    /// Count JavaScript. Default: `true`.
    pub js: bool,
    /// Count CSS rules. Default: `true`.
    pub css: bool,
    /// Keep scripts and stylesheets that have no URL, such as `eval` code, scripts agito runs
    /// in the page, and constructed stylesheets. Default: `false`.
    pub include_anonymous: bool,
}

impl Default for CoverageOptions {
    fn default() -> Self {
        Self {
            js: true,
            css: true,
            include_anonymous: false,
        }
    }
}

/// A run of bytes in a file and how many times it ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageRange {
    /// Where the range starts: a byte offset into the file's source.
    pub start: usize,
    /// Where it ends, exclusive.
    pub end: usize,
    /// How many times it ran; 0 means never.
    pub count: u64,
}

/// One line of a file and how many times its code ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineHits {
    /// The line number, from 1.
    pub line: u32,
    /// The highest count of the code on the line; 0 means none of it ran.
    pub hits: u64,
}

/// A function in a script and how many times it was called.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionCoverage {
    /// Its name; empty for an anonymous function.
    pub name: String,
    /// Where it starts, as a byte offset into the script's source.
    pub start: usize,
    /// Where it ends, exclusive.
    pub end: usize,
    /// How many times it was called.
    pub count: u64,
}

/// How a script was covered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptCoverage {
    /// The script's URL: its file, or for an inline script the document's.
    pub url: String,
    /// The script's text.
    pub source: String,
    /// The script's code in order, without overlaps, each run with its count. Code outside
    /// every range was never compiled, such as a function nothing called.
    pub ranges: Vec<CoverageRange>,
    /// The script's functions, without the script's own top level.
    pub functions: Vec<FunctionCoverage>,
    /// The lines that hold code.
    pub lines: Vec<LineHits>,
}

/// A CSS rule and whether it applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleUsage {
    /// Where the rule starts, selector included: a byte offset into the stylesheet's source.
    pub start: usize,
    /// Where its body ends, exclusive.
    pub end: usize,
    /// Whether it applied to some element.
    pub used: bool,
}

/// How a stylesheet was covered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StylesheetCoverage {
    /// The stylesheet's URL: its file, or for a `<style>` element the document's.
    pub url: String,
    /// The stylesheet's text.
    pub source: String,
    /// Its style rules, in order.
    pub rules: Vec<RuleUsage>,
    /// The lines that hold rules, with 1 hit for a line of a rule that applied.
    pub lines: Vec<LineHits>,
}

/// How an original file, one a source map points to, was covered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OriginalFileCoverage {
    /// The file's path as the source map names it, resolved to a URL where it can be.
    pub path: String,
    /// The file's text, where the source map includes it.
    pub source: Option<String>,
    /// The lines generated code maps to.
    pub lines: Vec<LineHits>,
    /// The URLs of the scripts and stylesheets generated from it.
    pub generated_from: Vec<String>,
}

/// How much of something was covered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    /// How many there are.
    pub total: usize,
    /// How many were covered.
    pub covered: usize,
}

impl Totals {
    /// The share covered, from 0 to 100, or `None` when there is nothing to cover.
    pub fn percent(&self) -> Option<f64> {
        (self.total > 0).then_some(self.covered as f64 * 100.0 / self.total as f64)
    }

    fn add(&mut self, other: Totals) {
        self.total += other.total;
        self.covered += other.covered;
    }

    fn of_lines(lines: &[LineHits]) -> Self {
        Self {
            total: lines.len(),
            covered: lines.iter().filter(|l| l.hits > 0).count(),
        }
    }
}

impl fmt::Display for Totals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.percent() {
            Some(p) => write!(f, "{}/{} ({p:.1}%)", self.covered, self.total),
            None => write!(f, "0/0"),
        }
    }
}

/// Totals across a [`Coverage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageSummary {
    /// Lines of JavaScript, as the browser ran it.
    pub js_lines: Totals,
    /// JavaScript functions.
    pub js_functions: Totals,
    /// CSS style rules.
    pub css_rules: Totals,
    /// Lines of the original files source maps point to.
    pub original_lines: Totals,
}

/// The coverage of one or more pages: what [`Page::stop_coverage`] returns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// Each script, by URL and text.
    pub scripts: Vec<ScriptCoverage>,
    /// Each stylesheet, by URL and text.
    pub stylesheets: Vec<StylesheetCoverage>,
    /// Each original file source maps point to, by path.
    pub original_files: Vec<OriginalFileCoverage>,
}

impl Coverage {
    /// Totals across every file.
    pub fn summary(&self) -> CoverageSummary {
        let mut summary = CoverageSummary::default();
        for script in &self.scripts {
            summary.js_lines.add(Totals::of_lines(&script.lines));
            summary.js_functions.add(Totals {
                total: script.functions.len(),
                covered: script.functions.iter().filter(|f| f.count > 0).count(),
            });
        }
        for sheet in &self.stylesheets {
            summary.css_rules.add(Totals {
                total: sheet.rules.len(),
                covered: sheet.rules.iter().filter(|r| r.used).count(),
            });
        }
        for file in &self.original_files {
            summary.original_lines.add(Totals::of_lines(&file.lines));
        }
        summary
    }

    /// Adds `other` in. The same script or stylesheet, the same URL with the same text, has
    /// its counts added up; a rule is used if it was in either. Original files are matched by
    /// path.
    ///
    /// ```no_run
    /// # async fn example(first: agito::Page, second: agito::Page) -> agito::Result<()> {
    /// let mut total = first.stop_coverage().await?;
    /// total.merge(second.stop_coverage().await?);
    /// println!("{}", total.summary().js_lines);
    /// # Ok(()) }
    /// ```
    pub fn merge(&mut self, other: Coverage) {
        for script in other.scripts {
            match self
                .scripts
                .iter_mut()
                .find(|s| s.url == script.url && s.source == script.source)
            {
                Some(mine) => merge_script(mine, script),
                None => self.scripts.push(script),
            }
        }
        for sheet in other.stylesheets {
            match self
                .stylesheets
                .iter_mut()
                .find(|s| s.url == sheet.url && s.source == sheet.source)
            {
                Some(mine) => merge_stylesheet(mine, sheet),
                None => self.stylesheets.push(sheet),
            }
        }
        for file in other.original_files {
            match self.original_files.iter_mut().find(|f| f.path == file.path) {
                Some(mine) => merge_original(mine, file),
                None => self.original_files.push(file),
            }
        }
    }

    /// Keeps only the scripts, stylesheets and original files whose URL or path `keep`
    /// accepts, such as the application's own and not third-party ones.
    ///
    /// ```no_run
    /// # fn example(mut coverage: agito::coverage::Coverage) {
    /// coverage.retain(|url| url.starts_with("https://shop.test/"));
    /// # }
    /// ```
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.scripts.retain(|s| keep(&s.url));
        self.stylesheets.retain(|s| keep(&s.url));
        self.original_files.retain(|f| keep(&f.path));
    }

    /// Keeps the files whose URL or path matches one of `include` (or every file, when
    /// `include` is empty) and none of `exclude`. In a pattern, `*` matches any run of
    /// characters, `/` included, and everything else matches itself.
    ///
    /// ```
    /// # fn example(mut coverage: agito::coverage::Coverage) {
    /// coverage.retain_matching(&["http://localhost:*".into()], &["*/vendor/*".into()]);
    /// # }
    /// ```
    pub fn retain_matching(&mut self, include: &[String], exclude: &[String]) {
        self.retain(|url| {
            (include.is_empty() || include.iter().any(|p| matches_pattern(p, url)))
                && !exclude.iter().any(|p| matches_pattern(p, url))
        });
    }

    /// Whether nothing was counted.
    pub fn is_empty(&self) -> bool {
        self.scripts.is_empty() && self.stylesheets.is_empty() && self.original_files.is_empty()
    }
}

/// Whether `text` matches `pattern`, where `*` matches any run of characters.
fn matches_pattern(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        // No `*`: the whole text must be the pattern.
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

fn merge_script(mine: &mut ScriptCoverage, other: ScriptCoverage) {
    mine.ranges = ranges::sum([&mine.ranges[..], &other.ranges[..]]);
    for function in other.functions {
        match mine
            .functions
            .iter_mut()
            .find(|f| f.start == function.start && f.end == function.end && f.name == function.name)
        {
            Some(f) => f.count += function.count,
            None => mine.functions.push(function),
        }
    }
    mine.functions
        .sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
    mine.lines = ranges::lines(&mine.source, &mine.ranges);
}

fn merge_stylesheet(mine: &mut StylesheetCoverage, other: StylesheetCoverage) {
    for rule in other.rules {
        match mine
            .rules
            .iter_mut()
            .find(|r| r.start == rule.start && r.end == rule.end)
        {
            Some(r) => r.used |= rule.used,
            None => mine.rules.push(rule),
        }
    }
    mine.rules.sort_by_key(|r| (r.start, r.end));
    mine.lines = stylesheet_lines(&mine.source, &mine.rules);
}

fn merge_original(mine: &mut OriginalFileCoverage, other: OriginalFileCoverage) {
    if mine.source.is_none() {
        mine.source = other.source;
    }
    for line in other.lines {
        match mine.lines.binary_search_by_key(&line.line, |l| l.line) {
            Ok(i) => mine.lines[i].hits += line.hits,
            Err(i) => mine.lines.insert(i, line),
        }
    }
    for url in other.generated_from {
        if !mine.generated_from.contains(&url) {
            mine.generated_from.push(url);
        }
    }
}

/// A stylesheet's rules as ranges: 1 for a rule that applied, 0 for one that did not.
fn rule_ranges(rules: &[RuleUsage]) -> Vec<CoverageRange> {
    ranges::flatten(
        rules
            .iter()
            .map(|r| CoverageRange {
                start: r.start,
                end: r.end,
                count: u64::from(r.used),
            })
            .collect(),
    )
}

fn stylesheet_lines(source: &str, rules: &[RuleUsage]) -> Vec<LineHits> {
    ranges::lines(source, &rule_ranges(rules))
}

/// The percentages a [`Coverage`] must reach. A threshold left `None` is not checked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageThresholds {
    /// The least share of JavaScript lines covered, from 0 to 100.
    pub js_lines: Option<f64>,
    /// The least share of JavaScript functions called.
    pub js_functions: Option<f64>,
    /// The least share of CSS rules used.
    pub css_rules: Option<f64>,
    /// The least share of original-file lines covered.
    pub original_lines: Option<f64>,
}

/// One threshold checked against a [`CoverageSummary`].
#[derive(Debug, Clone, PartialEq)]
pub struct ThresholdCheck {
    /// What was measured: `js.lines`, `js.functions`, `css.rules` or `original.lines`.
    pub metric: &'static str,
    /// The least share allowed.
    pub threshold: f64,
    /// What was measured.
    pub actual: Totals,
    /// Whether the share reached the threshold. With nothing to measure it did not: a
    /// threshold on coverage that was never collected fails.
    pub passed: bool,
}

impl fmt::Display for ThresholdCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verdict = if self.passed { "ok" } else { "below" };
        if self.actual.total == 0 {
            write!(
                f,
                "{} >= {}%: nothing measured ({verdict})",
                self.metric, self.threshold
            )
        } else {
            write!(
                f,
                "{} >= {}%: {} ({verdict})",
                self.metric, self.threshold, self.actual
            )
        }
    }
}

impl CoverageThresholds {
    /// No thresholds.
    pub fn none() -> Self {
        Self::default()
    }

    /// Whether no threshold is set.
    pub fn is_empty(&self) -> bool {
        self.checks(&CoverageSummary::default()).is_empty()
    }

    /// Each threshold that is set, checked against `summary`.
    pub fn checks(&self, summary: &CoverageSummary) -> Vec<ThresholdCheck> {
        [
            ("js.lines", self.js_lines, summary.js_lines),
            ("js.functions", self.js_functions, summary.js_functions),
            ("css.rules", self.css_rules, summary.css_rules),
            (
                "original.lines",
                self.original_lines,
                summary.original_lines,
            ),
        ]
        .into_iter()
        .filter_map(|(metric, threshold, actual)| {
            let threshold = threshold?;
            Some(ThresholdCheck {
                metric,
                threshold,
                actual,
                passed: actual.percent().is_some_and(|p| p >= threshold),
            })
        })
        .collect()
    }
}

/// Coverage being counted on a page.
pub(crate) struct Run {
    options: CoverageOptions,
    sessions: Vec<Counting>,
    /// Started by the page's context, for [`ContextOptions::coverage`], rather than by
    /// [`Page::start_coverage`].
    ///
    /// [`ContextOptions::coverage`]: crate::ContextOptions::coverage
    automatic: bool,
}

/// Coverage being counted in one session: the page's or an out-of-process iframe's.
struct Counting {
    session: Arc<dyn Session>,
    /// `CSS.styleSheetAdded`, which names each stylesheet; read when coverage stops.
    sheets: Option<EventStream>,
}

impl Page {
    /// Starts counting which JavaScript runs and which CSS rules apply, until
    /// [`stop_coverage`](Self::stop_coverage). Code that ran before this is not counted, so
    /// start before navigating. See [`coverage`](crate::coverage).
    ///
    /// ```no_run
    /// # async fn example(page: agito::Page) -> agito::Result<()> {
    /// use agito::coverage::CoverageOptions;
    ///
    /// page.start_coverage(CoverageOptions::default()).await?;
    /// page.goto("https://shop.test/").await?;
    /// page.get_by_role("button", Some("Add to cart")).click().await?;
    /// let coverage = page.stop_coverage().await?;
    /// println!("JS lines {}", coverage.summary().js_lines);
    /// # Ok(()) }
    /// ```
    pub async fn start_coverage(&self, options: CoverageOptions) -> Result<()> {
        // What the context was counting so far is added to its total, and counting is
        // handed over to the caller until `stop_coverage`.
        self.collect_automatic_coverage().await;
        self.start_run(options, false).await
    }

    /// Starts a run, the caller's or the context's.
    async fn start_run(&self, options: CoverageOptions, automatic: bool) -> Result<()> {
        if !options.js && !options.css {
            return Err(Error::invalid_argument(
                "coverage needs at least one of `js` and `css`",
            ));
        }
        {
            let mut run = self.inner.coverage.lock().unwrap();
            if run.is_some() {
                return Err(Error::invalid_argument(
                    "coverage is already being counted on this page",
                ));
            }
            // In place before the sessions start, so an iframe adopted meanwhile is counted.
            *run = Some(Run {
                options: options.clone(),
                sessions: Vec::new(),
                automatic,
            });
        }
        let main = self.main_frame().session();
        match start_on(&main, &options).await {
            Ok(counting) => self.add_counting(counting),
            Err(e) => {
                *self.inner.coverage.lock().unwrap() = None;
                return Err(e);
            }
        }
        let children: Vec<_> = self
            .inner
            .state
            .lock()
            .unwrap()
            .child_sessions
            .values()
            .cloned()
            .collect();
        for child in children {
            self.start_coverage_on(child).await;
        }
        Ok(())
    }

    /// Stops counting and returns the coverage since
    /// [`start_coverage`](Self::start_coverage), with source maps resolved.
    pub async fn stop_coverage(&self) -> Result<Coverage> {
        let run = {
            let mut slot = self.inner.coverage.lock().unwrap();
            if slot.as_ref().is_none_or(|run| run.automatic) {
                return Err(Error::invalid_argument(
                    "coverage is not being counted on this page",
                ));
            }
            slot.take().expect("checked above")
        };
        let coverage = self.finish_run(run).await?;
        // The context counts what the caller did too, and takes counting back.
        if let Some(options) = self.inner.context.options().coverage.clone() {
            self.inner.context.add_coverage(coverage.clone());
            if !self.is_closed() {
                self.start_automatic_coverage(options).await;
            }
        }
        Ok(coverage)
    }

    /// Stops a run and reads what it counted, with source maps resolved.
    async fn finish_run(&self, run: Run) -> Result<Coverage> {
        let mut collected = Collected::default();
        for (i, counting) in run.sessions.into_iter().enumerate() {
            match collect(counting, &run.options, &mut collected).await {
                Ok(()) => {}
                // The page's own session failing is an error; an iframe gone is not.
                Err(e) if i == 0 => return Err(e),
                Err(e) => tracing::debug!(error = %e, "coverage of an iframe was lost"),
            }
        }
        Ok(self.resolve_maps(collected).await)
    }

    /// Starts the counting [`ContextOptions::coverage`] asks for, on a page the context just
    /// opened or one the caller handed counting back on.
    ///
    /// [`ContextOptions::coverage`]: crate::ContextOptions::coverage
    pub(crate) async fn start_automatic_coverage(&self, options: CoverageOptions) {
        if let Err(e) = self.start_run(options, true).await
            && !e.is_browser_lost()
        {
            tracing::warn!(error = %e, "coverage could not start on a page");
        }
    }

    /// Stops the context's counting on this page, if it is counting, and adds what it
    /// counted to the context's total. Called before the page closes.
    pub(crate) async fn collect_automatic_coverage(&self) {
        let run = {
            let mut slot = self.inner.coverage.lock().unwrap();
            if !slot.as_ref().is_some_and(|run| run.automatic) {
                return;
            }
            slot.take().expect("checked above")
        };
        match self.finish_run(run).await {
            Ok(coverage) => self.inner.context.add_coverage(coverage),
            Err(e) if e.is_browser_lost() => {}
            Err(e) => tracing::warn!(error = %e, "the coverage of a page could not be read"),
        }
    }

    /// Whether [`start_coverage`](Self::start_coverage) is counting on this page. Counting
    /// the context does on its own, for [`ContextOptions::coverage`], does not count here.
    ///
    /// [`ContextOptions::coverage`]: crate::ContextOptions::coverage
    pub fn is_counting_coverage(&self) -> bool {
        self.inner
            .coverage
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|run| !run.automatic)
    }

    /// Starts counting in an out-of-process iframe's session, if coverage is being counted.
    pub(crate) async fn start_coverage_on(&self, session: Arc<dyn Session>) {
        let options = match &*self.inner.coverage.lock().unwrap() {
            Some(run) => run.options.clone(),
            None => return,
        };
        match start_on(&session, &options).await {
            Ok(counting) => self.add_counting(counting),
            Err(e) => {
                tracing::debug!(error = %e, "coverage could not start in an iframe");
            }
        }
    }

    fn add_counting(&self, counting: Counting) {
        if let Some(run) = &mut *self.inner.coverage.lock().unwrap() {
            run.sessions.push(counting);
        }
    }

    /// Reads each file's source map and carries its coverage to the original files.
    async fn resolve_maps(&self, collected: Collected) -> Coverage {
        let mut maps: HashMap<String, Option<Arc<SourceMap>>> = HashMap::new();
        let mut coverage = Coverage::default();
        for (script, reference) in collected.scripts {
            if let Some(map) = self.source_map(&script.url, reference, &mut maps).await {
                for file in source_map::remap(&script.source, &script.ranges, &map, &script.url) {
                    coverage.merge(Coverage {
                        original_files: vec![file],
                        ..Default::default()
                    });
                }
            }
            coverage.merge(Coverage {
                scripts: vec![script],
                ..Default::default()
            });
        }
        for (sheet, reference) in collected.stylesheets {
            if let Some(map) = self.source_map(&sheet.url, reference, &mut maps).await {
                let ranges = rule_ranges(&sheet.rules);
                for file in source_map::remap(&sheet.source, &ranges, &map, &sheet.url) {
                    coverage.merge(Coverage {
                        original_files: vec![file],
                        ..Default::default()
                    });
                }
            }
            coverage.merge(Coverage {
                stylesheets: vec![sheet],
                ..Default::default()
            });
        }
        coverage
    }

    /// The source map `reference` names for the file at `url`, read once per map.
    async fn source_map(
        &self,
        url: &str,
        reference: Option<String>,
        maps: &mut HashMap<String, Option<Arc<SourceMap>>>,
    ) -> Option<Arc<SourceMap>> {
        let reference = reference?;
        let base = Url::parse(url).ok();
        let map_url = if reference.starts_with("data:") {
            None
        } else {
            Some(base.as_ref()?.join(&reference).ok()?)
        };
        let key = map_url.as_ref().map_or(reference.clone(), Url::to_string);
        if let Some(map) = maps.get(&key) {
            return map.clone();
        }
        let text = match &map_url {
            None => source_map::decode_data_url(&reference),
            Some(map_url) => self.fetch_source_map(map_url, base.as_ref()).await,
        };
        let map = text.and_then(|text| {
            // A map in a data: URL names its files relative to the file it maps.
            match SourceMap::parse(&text, map_url.as_ref().or(base.as_ref())) {
                Ok(map) => Some(Arc::new(map)),
                Err(e) => {
                    tracing::debug!(map = %key, error = %e, "a source map could not be read");
                    None
                }
            }
        });
        maps.insert(key, map.clone());
        map
    }

    /// Fetches a source map: through the browser for http(s), so it has the page's cookies,
    /// or from disk for a file the page itself was loaded from disk.
    async fn fetch_source_map(&self, map_url: &Url, asset: Option<&Url>) -> Option<String> {
        match map_url.scheme() {
            "http" | "https" => {
                let session = self.main_frame().session();
                let loaded = session
                    .send(&cdp_network::LoadNetworkResourceParams {
                        frame_id: Some(self.main_frame().id().to_owned()),
                        url: map_url.to_string(),
                        options: cdp_network::LoadNetworkResourceOptions {
                            disable_cache: false,
                            include_credentials: true,
                        },
                    })
                    .await
                    .ok()?
                    .resource;
                let status = loaded.http_status_code.unwrap_or(200.0);
                let handle = loaded.stream.filter(|_| loaded.success)?;
                let body = crate::transport::read_stream(&session, handle).await.ok();
                if !(200.0..300.0).contains(&status) {
                    return None;
                }
                String::from_utf8(body?).ok()
            }
            "file" if asset.is_some_and(|a| a.scheme() == "file") => {
                tokio::fs::read_to_string(map_url.to_file_path().ok()?)
                    .await
                    .ok()
            }
            _ => None,
        }
    }
}

/// Starts counting in one session.
async fn start_on(session: &Arc<dyn Session>, options: &CoverageOptions) -> Result<Counting> {
    // Subscribed first: enabling CSS announces every stylesheet already there.
    let sheets = options
        .css
        .then(|| session.subscribe(&["CSS.styleSheetAdded"]));
    if options.js {
        session.send(&cdp_profiler::EnableParams::default()).await?;
        session
            .send(&cdp_profiler::StartPreciseCoverageParams {
                call_count: Some(true),
                detailed: Some(true),
                allow_triggered_updates: Some(false),
            })
            .await?;
    }
    if options.css {
        session.send(&cdp_dom::EnableParams::default()).await?;
        session.send(&cdp_css::EnableParams::default()).await?;
        session
            .send(&cdp_css::StartRuleUsageTrackingParams::default())
            .await?;
    }
    Ok(Counting {
        session: session.clone(),
        sheets,
    })
}

/// Files read from the sessions, each with the source map it names, before maps are read.
#[derive(Default)]
struct Collected {
    scripts: Vec<(ScriptCoverage, Option<String>)>,
    stylesheets: Vec<(StylesheetCoverage, Option<String>)>,
}

/// Stops counting in one session and reads what it counted.
async fn collect(
    counting: Counting,
    options: &CoverageOptions,
    collected: &mut Collected,
) -> Result<()> {
    let session = &counting.session;
    if options.js {
        // The debugger gives scripts' text. Enabled only now, and told not to pause, so a
        // `debugger` statement never stops the page.
        session.send(&cdp_debugger::EnableParams::default()).await?;
        let _ = session
            .send(&cdp_debugger::SetSkipAllPausesParams { skip: true })
            .await;
        let taken = session
            .send(&cdp_profiler::TakePreciseCoverageParams::default())
            .await;
        if let Ok(taken) = &taken {
            for script in &taken.result {
                if script.url.is_empty() && !options.include_anonymous {
                    continue;
                }
                let source = match session
                    .send(&cdp_debugger::GetScriptSourceParams {
                        script_id: script.script_id.clone(),
                    })
                    .await
                {
                    Ok(source) => source.script_source,
                    Err(e) => {
                        tracing::debug!(url = %script.url, error = %e, "a script's text could not be read");
                        continue;
                    }
                };
                let reference = source_map::find_reference(&source).map(str::to_owned);
                collected
                    .scripts
                    .push((script_coverage(script, source), reference));
            }
        }
        let _ = session
            .send(&cdp_profiler::StopPreciseCoverageParams::default())
            .await;
        let _ = session.send(&cdp_profiler::DisableParams::default()).await;
        let _ = session.send(&cdp_debugger::DisableParams::default()).await;
        taken?;
    }
    if options.css {
        let usage = session
            .send(&cdp_css::StopRuleUsageTrackingParams::default())
            .await;
        // Every stylesheet the rules come from was announced before the answer arrived.
        let mut headers = HashMap::new();
        if let Some(mut sheets) = counting.sheets {
            while let Some(Some(event)) = sheets.next().now_or_never() {
                if let Ok(added) =
                    serde_json::from_value::<cdp_css::StyleSheetAddedEvent>(event.params)
                {
                    headers.insert(added.header.style_sheet_id.clone(), added.header);
                }
            }
        }
        if let Ok(usage) = &usage {
            // Every page stylesheet, including those where no rule applied, which the
            // browser's usage leaves out.
            let mut by_sheet: HashMap<&str, Vec<&cdp_css::RuleUsage>> = headers
                .values()
                .filter(|h| h.origin == cdp_css::StyleSheetOrigin::Regular)
                .map(|h| (h.style_sheet_id.as_str(), Vec::new()))
                .collect();
            for rule in &usage.rule_usage {
                by_sheet.entry(&rule.style_sheet_id).or_default().push(rule);
            }
            for (id, rules) in by_sheet {
                let header = headers.get(id);
                let url = header.map(|h| h.source_url.clone()).unwrap_or_default();
                if url.is_empty() && !options.include_anonymous {
                    continue;
                }
                let source = match session
                    .send(&cdp_css::GetStyleSheetTextParams {
                        style_sheet_id: id.to_owned(),
                    })
                    .await
                {
                    Ok(text) => text.text,
                    Err(e) => {
                        tracing::debug!(url = %url, error = %e, "a stylesheet's text could not be read");
                        continue;
                    }
                };
                let reference = header
                    .and_then(|h| h.source_map_url.clone())
                    .filter(|u| !u.is_empty())
                    .or_else(|| source_map::find_reference(&source).map(str::to_owned));
                collected
                    .stylesheets
                    .push((stylesheet_coverage(url, source, &rules), reference));
            }
        }
        let _ = session.send(&cdp_css::DisableParams::default()).await;
        let _ = session.send(&cdp_dom::DisableParams::default()).await;
        usage?;
    }
    Ok(())
}

fn offset(offsets: &ranges::Utf16Offsets, units: f64) -> usize {
    offsets.byte(units.max(0.0) as usize)
}

fn script_coverage(script: &cdp_profiler::ScriptCoverage, source: String) -> ScriptCoverage {
    let offsets = ranges::Utf16Offsets::new(&source);
    let byte = |units: i64| offsets.byte(usize::try_from(units).unwrap_or(0));
    let mut raw = Vec::new();
    let mut functions = Vec::new();
    for function in &script.functions {
        for r in &function.ranges {
            raw.push(CoverageRange {
                start: byte(r.start_offset),
                end: byte(r.end_offset),
                count: u64::try_from(r.count).unwrap_or(0),
            });
        }
        let Some(extent) = function.ranges.first() else {
            continue;
        };
        let (start, end) = (byte(extent.start_offset), byte(extent.end_offset));
        // The script's own top level is reported as a nameless function spanning it all.
        if function.function_name.is_empty() && start == 0 && end == source.len() {
            continue;
        }
        functions.push(FunctionCoverage {
            name: function.function_name.clone(),
            start,
            end,
            count: u64::try_from(extent.count).unwrap_or(0),
        });
    }
    functions.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
    functions.dedup_by(|a, b| a.start == b.start && a.end == b.end && a.name == b.name);
    let ranges = ranges::flatten(raw);
    let lines = ranges::lines(&source, &ranges);
    ScriptCoverage {
        url: script.url.clone(),
        source,
        ranges,
        functions,
        lines,
    }
}

fn stylesheet_coverage(
    url: String,
    source: String,
    rules: &[&cdp_css::RuleUsage],
) -> StylesheetCoverage {
    let offsets = ranges::Utf16Offsets::new(&source);
    // The browser reports the rules that applied; the rest are found in the text.
    let mut all: Vec<RuleUsage> = css::style_rules(&source)
        .into_iter()
        .map(|(start, end)| RuleUsage {
            start,
            end,
            used: false,
        })
        .collect();
    for reported in rules {
        let start = offset(&offsets, reported.start_offset);
        match all.iter_mut().find(|r| r.start == start) {
            Some(rule) => rule.used |= reported.used,
            // A rule the scan missed still counts.
            None => all.push(RuleUsage {
                start,
                end: offset(&offsets, reported.end_offset),
                used: reported.used,
            }),
        }
    }
    let mut rules = all;
    rules.sort_by_key(|r| (r.start, r.end));
    rules.dedup_by(|a, b| {
        let same = a.start == b.start && a.end == b.end;
        if same {
            b.used |= a.used;
        }
        same
    });
    let lines = stylesheet_lines(&source, &rules);
    StylesheetCoverage {
        url,
        source,
        rules,
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(matches_pattern("http://a/x.js", "http://a/x.js"));
        assert!(!matches_pattern("http://a/x.js", "http://a/x.jsx"));
        assert!(matches_pattern(
            "http://localhost:*",
            "http://localhost:8080/app.js"
        ));
        assert!(matches_pattern(
            "*/vendor/*",
            "http://a/static/vendor/lib.js"
        ));
        assert!(!matches_pattern("*/vendor/*", "http://a/static/app.js"));
        assert!(matches_pattern("*.css", "http://a/site.css"));
        assert!(!matches_pattern("*.css", "http://a/site.css.map"));
        assert!(matches_pattern("*", ""));
        // A suffix may not reuse what a middle part matched.
        assert!(!matches_pattern("*ab*ba", "xaba"));
        assert!(matches_pattern("*ab*ba", "xabba"));
    }

    #[test]
    fn retain_matching_includes_then_excludes() {
        let mut coverage = Coverage {
            scripts: vec![
                script("http://app/main.js", Vec::new(), Vec::new()),
                script("http://app/vendor/lib.js", Vec::new(), Vec::new()),
                script("https://cdn.example/x.js", Vec::new(), Vec::new()),
            ],
            ..Default::default()
        };
        coverage.retain_matching(&["http://app/*".into()], &["*/vendor/*".into()]);
        let urls: Vec<&str> = coverage.scripts.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(urls, ["http://app/main.js"]);
        coverage.retain_matching(&[], &[]);
        assert_eq!(coverage.scripts.len(), 1);
    }

    fn script(
        url: &str,
        ranges: Vec<CoverageRange>,
        functions: Vec<FunctionCoverage>,
    ) -> ScriptCoverage {
        let source = "function a() {\n  return 1;\n}\nfunction b() {\n  return 2;\n}\n".to_owned();
        let lines = ranges::lines(&source, &ranges);
        ScriptCoverage {
            url: url.into(),
            source,
            ranges,
            functions,
            lines,
        }
    }

    fn function(name: &str, start: usize, end: usize, count: u64) -> FunctionCoverage {
        FunctionCoverage {
            name: name.into(),
            start,
            end,
            count,
        }
    }

    #[test]
    fn merging_adds_counts_and_ors_rules() {
        // Two runs of one script: the first called `a`, the second `b`.
        let (split, len) = (29, 58);
        let first = Coverage {
            scripts: vec![script(
                "http://x/app.js",
                vec![
                    CoverageRange {
                        start: 0,
                        end: split,
                        count: 1,
                    },
                    CoverageRange {
                        start: split,
                        end: len,
                        count: 0,
                    },
                ],
                vec![function("a", 0, split, 1), function("b", split, len, 0)],
            )],
            stylesheets: vec![StylesheetCoverage {
                url: "http://x/app.css".into(),
                source: "a{}\nb{}\n".into(),
                rules: vec![
                    RuleUsage {
                        start: 0,
                        end: 3,
                        used: true,
                    },
                    RuleUsage {
                        start: 4,
                        end: 7,
                        used: false,
                    },
                ],
                lines: Vec::new(),
            }],
            original_files: Vec::new(),
        };
        let mut second = first.clone();
        second.scripts[0].ranges = vec![
            CoverageRange {
                start: 0,
                end: split,
                count: 0,
            },
            CoverageRange {
                start: split,
                end: len,
                count: 1,
            },
        ];
        second.scripts[0].functions =
            vec![function("a", 0, split, 0), function("b", split, len, 1)];
        second.stylesheets[0].rules[1].used = true;

        let mut total = first.clone();
        total.merge(second);
        assert_eq!(total.scripts.len(), 1);
        assert_eq!(
            total.scripts[0].ranges,
            vec![CoverageRange {
                start: 0,
                end: len,
                count: 1
            }]
        );
        let summary = total.summary();
        assert_eq!(
            summary.js_functions,
            Totals {
                total: 2,
                covered: 2
            }
        );
        assert_eq!(
            summary.js_lines,
            Totals {
                total: 6,
                covered: 6
            }
        );
        assert_eq!(
            summary.css_rules,
            Totals {
                total: 2,
                covered: 2
            }
        );

        assert_eq!(
            first.summary().js_lines,
            Totals {
                total: 6,
                covered: 3
            }
        );
        assert_eq!(first.summary().js_functions.percent(), Some(50.0));
    }

    #[test]
    fn different_text_at_one_url_stays_apart() {
        let mut a = Coverage {
            scripts: vec![script("http://x/", Vec::new(), Vec::new())],
            ..Default::default()
        };
        let mut b = a.clone();
        b.scripts[0].source = "other();".into();
        a.merge(b);
        assert_eq!(a.scripts.len(), 2, "two inline scripts of one document");
    }

    #[test]
    fn original_files_merge_by_path() {
        let file = |lines: Vec<LineHits>, from: &str| OriginalFileCoverage {
            path: "src/cart.ts".into(),
            source: None,
            lines,
            generated_from: vec![from.into()],
        };
        let mut a = Coverage {
            original_files: vec![file(
                vec![LineHits { line: 1, hits: 1 }, LineHits { line: 3, hits: 0 }],
                "a.js",
            )],
            ..Default::default()
        };
        a.merge(Coverage {
            original_files: vec![file(
                vec![LineHits { line: 2, hits: 0 }, LineHits { line: 3, hits: 2 }],
                "b.js",
            )],
            ..Default::default()
        });
        let merged = &a.original_files[0];
        assert_eq!(
            merged.lines,
            vec![
                LineHits { line: 1, hits: 1 },
                LineHits { line: 2, hits: 0 },
                LineHits { line: 3, hits: 2 },
            ]
        );
        assert_eq!(merged.generated_from, ["a.js", "b.js"]);
        assert_eq!(
            a.summary().original_lines,
            Totals {
                total: 3,
                covered: 2
            }
        );
    }

    #[test]
    fn retain_filters_by_url() {
        let mut c = Coverage {
            scripts: vec![
                script("https://shop.test/app.js", Vec::new(), Vec::new()),
                script("https://cdn.test/lib.js", Vec::new(), Vec::new()),
            ],
            ..Default::default()
        };
        c.retain(|u| u.starts_with("https://shop.test/"));
        assert_eq!(c.scripts.len(), 1);
    }

    #[test]
    fn thresholds_check_what_is_set() {
        let summary = CoverageSummary {
            js_lines: Totals {
                total: 10,
                covered: 8,
            },
            css_rules: Totals {
                total: 4,
                covered: 1,
            },
            ..Default::default()
        };
        let thresholds = CoverageThresholds {
            js_lines: Some(80.0),
            css_rules: Some(50.0),
            js_functions: Some(10.0),
            ..CoverageThresholds::none()
        };
        let checks = thresholds.checks(&summary);
        assert_eq!(checks.len(), 3);
        assert!(checks[0].passed, "80% meets 80%");
        assert!(!checks[1].passed, "nothing measured fails");
        assert_eq!(
            checks[1].to_string(),
            "js.functions >= 10%: nothing measured (below)"
        );
        assert!(!checks[2].passed);
        assert_eq!(
            checks[2].to_string(),
            "css.rules >= 50%: 1/4 (25.0%) (below)"
        );
        assert!(CoverageThresholds::none().is_empty());
        assert!(!thresholds.is_empty());
    }

    #[test]
    fn v8_coverage_becomes_ranges_functions_and_lines() {
        let source =
            "function used() { if (x) { never(); } }\nfunction unused() {}\nused();\n".to_owned();
        let at = |s: &str| source.find(s).unwrap() as i64;
        let range = |start: i64, end: i64, count: i64| cdp_profiler::CoverageRange {
            start_offset: start,
            end_offset: end,
            count,
        };
        let block = at("{ never");
        let script = cdp_profiler::ScriptCoverage {
            script_id: "1".into(),
            url: "http://x/a.js".into(),
            functions: vec![
                cdp_profiler::FunctionCoverage {
                    function_name: String::new(),
                    ranges: vec![range(0, source.len() as i64, 1)],
                    is_block_coverage: true,
                },
                cdp_profiler::FunctionCoverage {
                    function_name: "used".into(),
                    ranges: vec![
                        range(0, at("\nfunction unused"), 1),
                        range(block, block + 12, 0),
                    ],
                    is_block_coverage: true,
                },
                cdp_profiler::FunctionCoverage {
                    function_name: "unused".into(),
                    ranges: vec![range(at("function unused"), at("\nused();"), 0)],
                    is_block_coverage: false,
                },
            ],
        };
        let coverage = script_coverage(&script, source.clone());
        assert_eq!(
            coverage
                .functions
                .iter()
                .map(|f| (f.name.as_str(), f.count))
                .collect::<Vec<_>>(),
            [("used", 1), ("unused", 0)],
            "the top level is not a function"
        );
        // Line 1 ran, though `never()` in it did not; line 2 did not; line 3 did.
        assert_eq!(
            coverage.lines,
            vec![
                LineHits { line: 1, hits: 1 },
                LineHits { line: 2, hits: 0 },
                LineHits { line: 3, hits: 1 },
            ]
        );
        assert_eq!(
            ranges::count_at(&coverage.ranges, source.find("never").unwrap()),
            Some(0)
        );
    }
}
