//! `agito run`: builds the test binaries with cargo, runs them itself, and reports.
//!
//! Running the binaries rather than `cargo test` is what makes the rest possible: each result
//! is tied to its binary, a failed test can be re-run alone, and a shard is an exact list of
//! tests. cargo-nextest works the same way.

mod console;
mod coverage;
mod discover;
mod execute;
pub mod merge;
mod reports;
mod select;

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use anyhow::{Result, bail};
use clap::Args;

use console::{Console, Summary};
use coverage::CoverageReporter;
use discover::TestCase;
use execute::{Outcome, Settings, Status};
use reports::Reporter;
use select::{Filters, Shard};

#[derive(Args, Debug)]
#[command(after_help = "Examples:
  agito run
  agito run -p my-app --features e2e -- checkout
  agito run --shard 2/4 --reporter junit:results/shard-2.xml
  agito run --retries 2 --fail-on-flaky --flaky-history target/flaky.json
  agito run --coverage-report html:target/coverage --coverage-report cobertura:coverage.xml")]
pub struct RunArgs {
    /// Run one shard of the suite, such as 2/4. Shards are disjoint, and together they run
    /// everything.
    #[arg(long, value_name = "INDEX/TOTAL")]
    shard: Option<Shard>,

    /// Tests run at once in each binary: a number, or auto for one per CPU (the default).
    /// Overrides run.workers in agito.config.json, as each option here overrides its run
    /// setting; a list given here, such as the reporters, replaces the configured one.
    #[arg(long, value_name = "N|auto")]
    workers: Option<String>,

    /// A report to write: junit:<path> or html:<path>. Repeat for several. The console report
    /// is always shown.
    #[arg(long = "reporter", value_name = "SPEC")]
    reporters: Vec<Reporter>,

    /// Re-run a failed test up to N more times. One that then passes is reported as flaky.
    #[arg(long, value_name = "N")]
    retries: Option<u32>,

    /// Fail the run when a test is flaky.
    #[arg(long)]
    fail_on_flaky: bool,

    /// A file of full test names, one per line, whose failures do not fail the run.
    #[arg(long, value_name = "FILE")]
    quarantine: Option<PathBuf>,

    /// A JSON file that accumulates each test's runs, failures and flaky passes.
    #[arg(long, value_name = "FILE")]
    flaky_history: Option<PathBuf>,

    /// Audit every page for accessibility as tests run: warn reports violations, enforce also
    /// fails the tests that leave them. Overrides the accessibility mode in agito.config.json.
    #[arg(long, value_name = "MODE", value_parser = ["off", "warn", "enforce"])]
    a11y: Option<String>,

    /// Count code coverage in every #[agito::test] and report the run's total. Thresholds in
    /// agito.config.json fail the run.
    #[arg(long)]
    coverage: bool,

    /// A coverage report to write, which turns coverage on: html:<dir>, cobertura:<path> or
    /// json:<path>. Repeat for several. Replaces the coverage reporters in agito.config.json.
    #[arg(long = "coverage-report", value_name = "SPEC")]
    coverage_reports: Vec<CoverageReporter>,

    /// Arguments for `cargo test --no-run`, such as -p, --features or --release. Replace
    /// run.cargoArgs in agito.config.json.
    #[arg(allow_hyphen_values = true, value_name = "CARGO_ARGS")]
    cargo_args: Vec<String>,

    /// After `--`: test name patterns, --exact, --skip <pattern>, --ignored, --include-ignored.
    /// Patterns replace run.filter in agito.config.json, and skips replace run.skip.
    #[arg(last = true, allow_hyphen_values = true, value_name = "TEST_ARGS")]
    test_args: Vec<String>,
}

impl RunArgs {
    /// cargo's arguments and the tests'. clap keeps a `--` that follows cargo arguments among
    /// them, so the split is made here.
    fn split(&self) -> (Vec<String>, Vec<String>) {
        let mut cargo = self.cargo_args.clone();
        let mut tests = Vec::new();
        if let Some(at) = cargo.iter().position(|a| a == "--") {
            tests = cargo.split_off(at + 1);
            cargo.pop();
        }
        tests.extend(self.test_args.iter().cloned());
        (cargo, tests)
    }
}

/// The settings of a run: the options, with the `run` section of `agito.config.json` filling
/// in what they leave out.
#[derive(Debug, PartialEq)]
struct Resolved {
    cargo_args: Vec<String>,
    filters: Filters,
    test_threads: Option<usize>,
    retries: u32,
    fail_on_flaky: bool,
    quarantine: Option<PathBuf>,
    flaky_history: Option<PathBuf>,
    reporters: Vec<Reporter>,
}

fn resolve(args: &RunArgs, config: &agito::config::RunConfig) -> Result<Resolved> {
    let (mut cargo_args, test_args) = args.split();
    if cargo_args.is_empty() {
        cargo_args = config.cargo_args.clone().unwrap_or_default();
    }
    let mut filters = Filters::parse(&test_args)?;
    if filters.patterns.is_empty() {
        filters.patterns = config.filter.clone().unwrap_or_default();
    }
    if filters.skip.is_empty() {
        filters.skip = config.skip.clone().unwrap_or_default();
    }
    let (workers, source) = match (&args.workers, &config.workers) {
        (Some(w), _) => (Some(w.clone()), "--workers"),
        (None, Some(w)) => (Some(w.to_string()), "agito.config.json, run.workers,"),
        (None, None) => (None, ""),
    };
    let test_threads = match workers.as_deref() {
        None | Some("auto") => None,
        Some(n) => match n.parse::<usize>() {
            Ok(n) if n > 0 => Some(n),
            _ => bail!("{source} takes a positive number or auto, not '{n}'"),
        },
    };
    let reporters = if args.reporters.is_empty() {
        config
            .reporters
            .iter()
            .flatten()
            .map(|spec| {
                spec.parse::<Reporter>()
                    .map_err(|e| anyhow::anyhow!("agito.config.json, run.reporters: {e}"))
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        args.reporters.clone()
    };
    Ok(Resolved {
        cargo_args,
        filters,
        test_threads,
        retries: args.retries.or(config.retries).unwrap_or(0),
        fail_on_flaky: args.fail_on_flaky || config.fail_on_flaky == Some(true),
        quarantine: args
            .quarantine
            .clone()
            .or_else(|| config.quarantine.as_ref().map(PathBuf::from)),
        flaky_history: args
            .flaky_history
            .clone()
            .or_else(|| config.flaky_history.as_ref().map(PathBuf::from)),
        reporters,
    })
}

/// Runs the suite. Returns whether it passed.
pub fn run(args: RunArgs) -> Result<bool> {
    let started = Instant::now();
    let Resolved {
        cargo_args,
        filters,
        test_threads,
        retries,
        fail_on_flaky,
        quarantine,
        flaky_history,
        reporters,
    } = resolve(&args, &agito::config::get().run)?;
    let quarantine_list = match &quarantine {
        Some(path) => select::read_quarantine(path)?,
        None => HashSet::new(),
    };

    let binaries: Vec<Arc<discover::Binary>> = discover::build(&cargo_args)?
        .into_iter()
        .map(Arc::new)
        .collect();
    let mut selected = Vec::new();
    for binary in &binaries {
        selected.extend(
            discover::list(binary)?
                .into_iter()
                .filter(|t| filters.selects(t)),
        );
    }
    if let Some(shard) = args.shard {
        selected = shard.select(selected);
    }
    let (to_run, skipped): (Vec<TestCase>, Vec<TestCase>) =
        selected.into_iter().partition(|t| filters.runs(t));

    let console = Console::new();
    let binary_count = to_run
        .iter()
        .map(|t| t.binary.id.as_str())
        .collect::<HashSet<_>>()
        .len();
    console.start(to_run.len(), binary_count, args.shard);

    let coverage_config = &agito::config::get().coverage;
    let coverage_on =
        args.coverage || !args.coverage_reports.is_empty() || coverage_config.enabled == Some(true);
    let coverage_reports = if args.coverage_reports.is_empty() {
        coverage_config
            .reporters
            .iter()
            .flatten()
            .map(|spec| {
                spec.parse::<CoverageReporter>()
                    .map_err(|e| anyhow::anyhow!("agito.config.json, coverage.reporters: {e}"))
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        args.coverage_reports.clone()
    };

    let results_root = std::env::temp_dir().join(format!("agito-run-{}", std::process::id()));
    let coverage_dir = results_root.join("coverage");
    let _ = std::fs::remove_dir_all(&coverage_dir);
    let settings = Settings {
        test_threads,
        include_ignored: filters.include_ignored || filters.ignored_only,
        results_root: results_root.clone(),
        accessibility: args.a11y.clone(),
        coverage_dir: coverage_on.then(|| coverage_dir.clone()),
    };
    let mark = |outcome: &mut Outcome| {
        if outcome.quarantine.is_none() && quarantine_list.contains(&outcome.full_name) {
            outcome.quarantine = Some("listed in the quarantine file".into());
        }
        console.outcome(outcome);
    };

    let mut outcomes: BTreeMap<String, Outcome> = BTreeMap::new();
    for binary in &binaries {
        let tests: Vec<&TestCase> = to_run.iter().filter(|t| t.binary.id == binary.id).collect();
        if tests.is_empty() {
            continue;
        }
        // Without names, a binary runs what libtest runs by default; when that is exactly the
        // selection, the list need not be passed.
        let whole = args.shard.is_none()
            && filters.patterns.is_empty()
            && filters.skip.is_empty()
            && !filters.ignored_only;
        for outcome in execute::run(binary, &tests, whole, &settings, &mut |o| mark(o))? {
            outcomes.insert(outcome.full_name.clone(), outcome);
        }
    }

    // Each round re-runs what still fails, a binary at a time.
    for attempt in 2..=retries + 1 {
        let failing: Vec<&TestCase> = to_run
            .iter()
            .filter(|t| {
                outcomes
                    .get(&t.full_name())
                    .is_some_and(Outcome::gating_failure)
            })
            .collect();
        if failing.is_empty() {
            break;
        }
        console.retrying(failing.len(), attempt, retries + 1);
        for binary in &binaries {
            let tests: Vec<&TestCase> = failing
                .iter()
                .copied()
                .filter(|t| t.binary.id == binary.id)
                .collect();
            if tests.is_empty() {
                continue;
            }
            let mut on_retry = |o: &mut Outcome| {
                o.attempts = attempt;
                o.flaky = o.status == Status::Passed;
                mark(o);
            };
            for outcome in execute::run(binary, &tests, false, &settings, &mut on_retry)? {
                outcomes.insert(outcome.full_name.clone(), outcome);
            }
        }
    }
    let total_coverage = if coverage_on {
        Some(coverage::read_all(&coverage_dir))
    } else {
        None
    };
    let _ = std::fs::remove_dir_all(&results_root);

    let mut all: Vec<Outcome> = outcomes.into_values().collect();
    all.extend(skipped.iter().map(Outcome::skipped));
    let summary = Summary::of(&all);
    let elapsed = started.elapsed();
    console.finish(&all, &summary, elapsed);

    let report = reports::Run {
        outcomes: &all,
        summary,
        elapsed,
        shard: args.shard,
    };
    for reporter in &reporters {
        reporter.write(&report)?;
    }
    if let Some(path) = &flaky_history {
        reports::update_history(path, &all, SystemTime::now())?;
    }

    let mut coverage_fails = false;
    if let Some(total) = total_coverage {
        let total = total?;
        let thresholds = coverage_config.thresholds.clone().unwrap_or_default();
        let checks = thresholds.checks(&total.summary());
        print!("{}", coverage::console(&total, &checks, console.color()));
        for reporter in &coverage_reports {
            reporter.write(&total)?;
        }
        let below = checks.iter().filter(|c| !c.passed).count();
        if below > 0 {
            eprintln!("error: coverage is below {below} threshold(s)");
            coverage_fails = true;
        }
    }

    let flaky_fails = fail_on_flaky && summary.flaky > 0;
    if flaky_fails {
        eprintln!(
            "error: {} flaky test(s), and fail-on-flaky is set",
            summary.flaky
        );
    }
    Ok(summary.failed == 0 && !flaky_fails && !coverage_fails)
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        run: RunArgs,
    }

    fn parse(args: &[&str]) -> RunArgs {
        Cli::try_parse_from(std::iter::once("run").chain(args.iter().copied()))
            .unwrap()
            .run
    }

    #[test]
    fn cargo_args_and_test_args_split_at_the_double_dash() {
        let args = parse(&[
            "--shard",
            "1/2",
            "-p",
            "agito",
            "--features",
            "integration",
            "--",
            "popups",
            "--skip",
            "slow",
        ]);
        assert_eq!(args.shard, Some(Shard { index: 1, total: 2 }));
        let (cargo, tests) = args.split();
        assert_eq!(cargo, ["-p", "agito", "--features", "integration"]);
        assert_eq!(tests, ["popups", "--skip", "slow"]);

        let (cargo, tests) = parse(&[]).split();
        assert!(cargo.is_empty() && tests.is_empty());
        let (cargo, tests) = parse(&["--", "--exact", "x"]).split();
        assert!(cargo.is_empty(), "{cargo:?}");
        assert_eq!(tests, ["--exact", "x"]);
        let (cargo, tests) = parse(&["--workspace"]).split();
        assert_eq!(cargo, ["--workspace"]);
        assert!(tests.is_empty());
    }

    fn config(json: &str) -> agito::config::RunConfig {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn the_run_section_fills_in_what_the_options_leave_out() {
        let run = config(
            r#"{ "cargoArgs": ["--workspace"], "filter": ["checkout"], "skip": ["slow"],
                 "workers": 3, "retries": 2, "failOnFlaky": true, "quarantine": "q.txt",
                 "flakyHistory": "flaky.json", "reporters": ["junit:r.xml", "html:r.html"] }"#,
        );
        let r = resolve(&parse(&[]), &run).unwrap();
        assert_eq!(r.cargo_args, ["--workspace"]);
        assert_eq!(r.filters.patterns, ["checkout"]);
        assert_eq!(r.filters.skip, ["slow"]);
        assert_eq!(r.test_threads, Some(3));
        assert_eq!(r.retries, 2);
        assert!(r.fail_on_flaky);
        assert_eq!(r.quarantine, Some(PathBuf::from("q.txt")));
        assert_eq!(r.flaky_history, Some(PathBuf::from("flaky.json")));
        assert_eq!(
            r.reporters,
            [
                Reporter::Junit("r.xml".into()),
                Reporter::Html("r.html".into())
            ]
        );

        let r = resolve(
            &parse(&[
                "--workers",
                "auto",
                "--retries",
                "0",
                "--quarantine",
                "other.txt",
                "--reporter",
                "junit:mine.xml",
                "-p",
                "app",
                "--",
                "login",
            ]),
            &run,
        )
        .unwrap();
        assert_eq!(r.cargo_args, ["-p", "app"]);
        assert_eq!(r.filters.patterns, ["login"]);
        assert_eq!(
            r.filters.skip,
            ["slow"],
            "skips are kept when none are given"
        );
        assert_eq!(r.test_threads, None);
        assert_eq!(r.retries, 0);
        assert_eq!(r.quarantine, Some(PathBuf::from("other.txt")));
        assert_eq!(r.reporters, [Reporter::Junit("mine.xml".into())]);

        let r = resolve(&parse(&["--", "--skip", "flaky"]), &run).unwrap();
        assert_eq!(r.filters.patterns, ["checkout"]);
        assert_eq!(r.filters.skip, ["flaky"]);
    }

    #[test]
    fn without_a_run_section_the_defaults_hold() {
        let r = resolve(&parse(&[]), &config("{}")).unwrap();
        assert!(r.cargo_args.is_empty() && r.filters == Filters::default());
        assert_eq!(
            (r.test_threads, r.retries, r.fail_on_flaky),
            (None, 0, false)
        );
        assert!(r.quarantine.is_none() && r.flaky_history.is_none() && r.reporters.is_empty());
    }

    #[test]
    fn bad_run_settings_name_the_config() {
        let err = resolve(&parse(&[]), &config(r#"{ "workers": 0 }"#)).unwrap_err();
        assert!(err.to_string().contains("run.workers"), "{err}");
        let err = resolve(&parse(&[]), &config(r#"{ "workers": "many" }"#)).unwrap_err();
        assert!(err.to_string().contains("'many'"), "{err}");
        let err = resolve(&parse(&[]), &config(r#"{ "reporters": ["xml:x"] }"#)).unwrap_err();
        assert!(err.to_string().contains("run.reporters"), "{err}");
        let err = resolve(&parse(&["--workers", "-1"]), &config("{}")).unwrap_err();
        assert!(err.to_string().starts_with("--workers"), "{err}");
    }
}
