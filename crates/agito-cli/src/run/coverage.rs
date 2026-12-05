//! `agito run --coverage`: adds up the coverage each `#[agito::test]` wrote, prints it, writes
//! the HTML, Cobertura and JSON reports, and checks the thresholds.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use agito::coverage::{Coverage, CoverageSummary, LineHits, ThresholdCheck, Totals};
use anyhow::{Context, Result};

use super::console::{BOLD, GRAY, GREEN, RED, RESET, YELLOW};
use super::reports::{write_file, xml, xml_attr};

/// `--coverage-report`: `console`, `html:<dir>`, `cobertura:<path>` or `json:<path>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverageReporter {
    /// Always on when coverage is; accepted so a list of reports can name it.
    Console,
    Html(PathBuf),
    Cobertura(PathBuf),
    Json(PathBuf),
}

impl FromStr for CoverageReporter {
    type Err = String;

    fn from_str(spec: &str) -> std::result::Result<Self, String> {
        let (kind, path) = spec.split_once(':').unwrap_or((spec, ""));
        let path = |example: &str| {
            if path.is_empty() {
                Err(format!("'{spec}' needs a path, such as {kind}:{example}"))
            } else {
                Ok(PathBuf::from(path))
            }
        };
        match kind {
            "console" => Ok(CoverageReporter::Console),
            "html" => Ok(CoverageReporter::Html(path("target/coverage")?)),
            "cobertura" => Ok(CoverageReporter::Cobertura(path("coverage.xml")?)),
            "json" => Ok(CoverageReporter::Json(path("coverage.json")?)),
            _ => Err(format!(
                "unknown coverage report '{kind}': expected console, html:<dir>, \
                 cobertura:<path> or json:<path>"
            )),
        }
    }
}

impl CoverageReporter {
    pub fn write(&self, coverage: &Coverage) -> Result<()> {
        match self {
            CoverageReporter::Console => return Ok(()),
            CoverageReporter::Html(dir) => {
                for (name, text) in html(coverage) {
                    write_file(&dir.join(name), &text)?;
                }
                println!(
                    "Coverage report written to {}",
                    dir.join("index.html").display()
                );
            }
            CoverageReporter::Cobertura(path) => {
                write_file(path, &cobertura(coverage, SystemTime::now()))?;
                println!("Coverage report written to {}", path.display());
            }
            CoverageReporter::Json(path) => {
                let json = serde_json::to_string(coverage).expect("coverage serializes");
                write_file(path, &json)?;
                println!("Coverage written to {}", path.display());
            }
        }
        Ok(())
    }
}

/// Adds up every test's coverage under `dir`, in a stable order.
pub fn read_all(dir: &Path) -> Result<Coverage> {
    let mut files = Vec::new();
    collect_files(dir, &mut files);
    files.sort();
    let mut total = Coverage::default();
    for file in files {
        let bytes =
            std::fs::read(&file).with_context(|| format!("could not read {}", file.display()))?;
        let coverage: Coverage = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} is not coverage agito wrote", file.display()))?;
        total.merge(coverage);
    }
    sort(&mut total);
    Ok(total)
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, files);
        } else if path.extension().is_some_and(|x| x == "json") {
            files.push(path);
        }
    }
}

/// Files in URL order, so reports do not depend on which test ran first.
fn sort(coverage: &mut Coverage) {
    coverage
        .scripts
        .sort_by(|a, b| a.url.cmp(&b.url).then(a.source.cmp(&b.source)));
    coverage
        .stylesheets
        .sort_by(|a, b| a.url.cmp(&b.url).then(a.source.cmp(&b.source)));
    coverage.original_files.sort_by(|a, b| a.path.cmp(&b.path));
}

/// One file of a coverage, whatever its kind, as the reports show it.
struct File<'a> {
    kind: &'static str,
    name: &'a str,
    source: Option<&'a str>,
    lines: &'a [LineHits],
    /// Functions for a script, rules for a stylesheet; nothing for an original file.
    units: Option<(&'static str, Totals)>,
    /// A script's functions: name, first line, calls.
    functions: Vec<(&'a str, u32, u64)>,
}

fn files(coverage: &Coverage) -> Vec<File<'_>> {
    let mut all = Vec::new();
    for s in &coverage.scripts {
        let starts = line_starts(&s.source);
        all.push(File {
            kind: "js",
            name: &s.url,
            source: Some(&s.source),
            lines: &s.lines,
            units: Some((
                "functions",
                Totals {
                    total: s.functions.len(),
                    covered: s.functions.iter().filter(|f| f.count > 0).count(),
                },
            )),
            functions: s
                .functions
                .iter()
                .map(|f| (f.name.as_str(), line_of(&starts, f.start), f.count))
                .collect(),
        });
    }
    for s in &coverage.stylesheets {
        all.push(File {
            kind: "css",
            name: &s.url,
            source: Some(&s.source),
            lines: &s.lines,
            units: Some((
                "rules",
                Totals {
                    total: s.rules.len(),
                    covered: s.rules.iter().filter(|r| r.used).count(),
                },
            )),
            functions: Vec::new(),
        });
    }
    for f in &coverage.original_files {
        all.push(File {
            kind: "original",
            name: &f.path,
            source: f.source.as_deref(),
            lines: &f.lines,
            units: None,
            functions: Vec::new(),
        });
    }
    all
}

fn line_totals(lines: &[LineHits]) -> Totals {
    Totals {
        total: lines.len(),
        covered: lines.iter().filter(|l| l.hits > 0).count(),
    }
}

/// The byte offset each line starts at.
fn line_starts(source: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

/// The 1-based line holding byte `offset`.
fn line_of(starts: &[usize], offset: usize) -> u32 {
    let index = starts.partition_point(|&s| s <= offset);
    u32::try_from(index.max(1)).unwrap_or(u32::MAX)
}

fn percent(t: Totals) -> String {
    match t.percent() {
        Some(p) => format!("{p:.1}%"),
        None => "-".to_owned(),
    }
}

/// The coverage section of the console summary: each file, the totals, and the thresholds.
pub fn console(coverage: &Coverage, checks: &[ThresholdCheck], color: bool) -> String {
    let paint = |code: &str, text: &str| {
        if color {
            format!("{code}{text}{RESET}")
        } else {
            text.to_owned()
        }
    };
    let rate = |t: Totals| {
        let text = format!("{:>6}", percent(t));
        match t.percent() {
            None => paint(GRAY, &text),
            Some(p) if p >= 80.0 => paint(GREEN, &text),
            Some(p) if p >= 50.0 => paint(YELLOW, &text),
            Some(_) => paint(RED, &text),
        }
    };
    let mut out = String::new();
    let all = files(coverage);
    let _ = writeln!(out, "\n{}", paint(BOLD, "Coverage"));
    if all.is_empty() {
        out.push_str(
            "  No coverage was collected: no #[agito::test] opened a page that ran code.\n",
        );
    } else {
        let _ = writeln!(
            out,
            "  {:<8} {:>15}  {:>15}  File",
            "Kind", "Lines", "Fns/Rules"
        );
        for f in &all {
            let lines = line_totals(f.lines);
            let units = match f.units {
                Some((_, t)) => format!("{:>8} {}", format!("{}/{}", t.covered, t.total), rate(t)),
                None => format!("{:>15}", ""),
            };
            let _ = writeln!(
                out,
                "  {:<8} {:>8} {}  {units}  {}",
                f.kind,
                format!("{}/{}", lines.covered, lines.total),
                rate(lines),
                f.name
            );
        }
    }
    let summary = coverage.summary();
    let _ = writeln!(out);
    for (label, totals) in summary_rows(&summary) {
        if totals.total > 0 {
            let _ = writeln!(out, "  {label:<15} {totals}");
        }
    }
    if !checks.is_empty() {
        out.push_str("  Thresholds:\n");
        for check in checks {
            let text = check.to_string();
            let _ = writeln!(
                out,
                "    {}",
                if check.passed {
                    paint(GREEN, &text)
                } else {
                    paint(RED, &text)
                }
            );
        }
    }
    out
}

fn summary_rows(s: &CoverageSummary) -> [(&'static str, Totals); 4] {
    [
        ("JS lines", s.js_lines),
        ("JS functions", s.js_functions),
        ("CSS rules", s.css_rules),
        ("Original lines", s.original_lines),
    ]
}

/// The Cobertura report: one package per origin, one class per script, stylesheet or original
/// file, with its lines and, for a script, its functions as methods. There are no branches.
pub fn cobertura(coverage: &Coverage, now: SystemTime) -> String {
    let all = files(coverage);
    let mut packages: BTreeMap<String, Vec<&File>> = BTreeMap::new();
    for f in &all {
        packages.entry(package_name(f.name)).or_default().push(f);
    }
    let total = all.iter().fold(Totals::default(), |mut acc, f| {
        let t = line_totals(f.lines);
        acc.total += t.total;
        acc.covered += t.covered;
        acc
    });
    let timestamp = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();

    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(
        "<!DOCTYPE coverage SYSTEM \"http://cobertura.sourceforge.net/xml/coverage-04.dtd\">\n",
    );
    let _ = writeln!(
        out,
        "<coverage line-rate=\"{}\" branch-rate=\"0\" lines-covered=\"{}\" lines-valid=\"{}\" \
         branches-covered=\"0\" branches-valid=\"0\" complexity=\"0\" version=\"agito {}\" \
         timestamp=\"{timestamp}\">",
        rate_attr(total),
        total.covered,
        total.total,
        env!("CARGO_PKG_VERSION"),
    );
    out.push_str("  <sources>\n    <source>.</source>\n  </sources>\n  <packages>\n");
    for (name, files) in &packages {
        let t = files.iter().fold(Totals::default(), |mut acc, f| {
            let t = line_totals(f.lines);
            acc.total += t.total;
            acc.covered += t.covered;
            acc
        });
        let _ = writeln!(
            out,
            "    <package name=\"{}\" line-rate=\"{}\" branch-rate=\"0\" complexity=\"0\">\n      <classes>",
            xml_attr(name),
            rate_attr(t)
        );
        for f in files {
            let _ = writeln!(
                out,
                "        <class name=\"{}\" filename=\"{}\" line-rate=\"{}\" branch-rate=\"0\" complexity=\"0\">",
                xml_attr(class_name(f.name)),
                xml_attr(f.name),
                rate_attr(line_totals(f.lines))
            );
            out.push_str("          <methods>\n");
            for (name, line, count) in &f.functions {
                let name = if name.is_empty() { "(anonymous)" } else { name };
                let _ = writeln!(
                    out,
                    "            <method name=\"{}\" signature=\"\" line-rate=\"{}\" branch-rate=\"0\" complexity=\"0\">\n              <lines><line number=\"{line}\" hits=\"{count}\" branch=\"false\"/></lines>\n            </method>",
                    xml_attr(name),
                    if *count > 0 { "1" } else { "0" }
                );
            }
            out.push_str("          </methods>\n          <lines>\n");
            for l in f.lines {
                let _ = writeln!(
                    out,
                    "            <line number=\"{}\" hits=\"{}\" branch=\"false\"/>",
                    l.line, l.hits
                );
            }
            out.push_str("          </lines>\n        </class>\n");
        }
        out.push_str("      </classes>\n    </package>\n");
    }
    out.push_str("  </packages>\n</coverage>\n");
    out
}

fn rate_attr(t: Totals) -> String {
    if t.total == 0 {
        "0".to_owned()
    } else {
        format!("{:.4}", t.covered as f64 / t.total as f64)
    }
}

/// A file's origin: `host:port` for a URL with a host, otherwise its scheme, such as `file`
/// or `webpack`.
fn package_name(name: &str) -> String {
    match url::Url::parse(name) {
        Ok(u) => match (u.host_str(), u.port()) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) if !host.is_empty() => host.to_owned(),
            _ => u.scheme().to_owned(),
        },
        Err(_) => "local".to_owned(),
    }
}

/// The last segment of a file's path, without a query or fragment.
fn class_name(name: &str) -> &str {
    let path = name.split(['?', '#']).next().unwrap_or(name);
    let last = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    if last.is_empty() { name } else { last }
}

/// The HTML report: `index.html` with every file and the totals, and a page per file with
/// its source, each line marked covered or not. Returns each file's name and text.
pub fn html(coverage: &Coverage) -> Vec<(String, String)> {
    let all = files(coverage);
    let summary = coverage.summary();
    let mut pages = Vec::new();

    let mut index = String::from(HTML_HEAD);
    index.push_str("<h1>Coverage</h1><div class=\"stats\">");
    for (label, t) in summary_rows(&summary) {
        if t.total > 0 {
            let _ = write!(
                index,
                "<div class=\"stat\"><b class=\"{}\">{}</b><span>{label} · {}/{}</span></div>",
                level(t),
                percent(t),
                t.covered,
                t.total
            );
        }
    }
    index.push_str("</div>");
    if all.is_empty() {
        index.push_str("<p class=\"meta\">No coverage was collected.</p>");
    } else {
        index.push_str(
            "<table><thead><tr><th>File</th><th>Kind</th><th>Lines</th><th>Functions / rules</th></tr></thead><tbody>",
        );
        for (i, f) in all.iter().enumerate() {
            let page = format!("files/{i}.html");
            let lines = line_totals(f.lines);
            let units = match f.units {
                Some((_, t)) => cell(t),
                None => "<td></td>".to_owned(),
            };
            let _ = write!(
                index,
                "<tr><td class=\"name\"><a href=\"{page}\">{}</a></td><td>{}</td>{}{units}</tr>",
                xml(f.name),
                f.kind,
                cell(lines)
            );
            pages.push((page, file_page(f)));
        }
        index.push_str("</tbody></table>");
    }
    index.push_str("</main></body></html>\n");
    pages.insert(0, ("index.html".to_owned(), index));
    pages
}

fn level(t: Totals) -> &'static str {
    match t.percent() {
        None => "none",
        Some(p) if p >= 80.0 => "high",
        Some(p) if p >= 50.0 => "mid",
        Some(_) => "low",
    }
}

fn cell(t: Totals) -> String {
    format!(
        "<td class=\"num {}\">{} <span>{}/{}</span></td>",
        level(t),
        percent(t),
        t.covered,
        t.total
    )
}

fn file_page(f: &File) -> String {
    let lines = line_totals(f.lines);
    let mut out = HTML_HEAD.replace("href=\"", "href=\"../");
    let _ = write!(
        out,
        "<p class=\"meta\"><a href=\"../index.html\">← All files</a></p><h1 class=\"name\">{}</h1>\
         <p class=\"meta\">{} · lines {}/{} ({})",
        xml(f.name),
        f.kind,
        lines.covered,
        lines.total,
        percent(lines)
    );
    if let Some((label, t)) = f.units {
        let _ = write!(out, " · {label} {}/{} ({})", t.covered, t.total, percent(t));
    }
    out.push_str("</p>");
    let hits: BTreeMap<u32, u64> = f.lines.iter().map(|l| (l.line, l.hits)).collect();
    match f.source {
        Some(source) => {
            out.push_str("<table class=\"src\"><tbody>");
            for (i, text) in source.lines().enumerate() {
                let number = u32::try_from(i + 1).unwrap_or(u32::MAX);
                let (class, count) = match hits.get(&number) {
                    Some(0) => ("miss", "0".to_owned()),
                    Some(n) => ("hit", n.to_string()),
                    None => ("", String::new()),
                };
                let _ = write!(
                    out,
                    "<tr class=\"{class}\"><td class=\"ln\">{number}</td><td class=\"hits\">{count}</td><td><code>{}</code></td></tr>",
                    xml(text)
                );
            }
            out.push_str("</tbody></table>");
        }
        None => {
            out.push_str(
                "<p class=\"meta\">The source map does not include this file's text, so only its line numbers are known.</p>\
                 <table class=\"src\"><tbody>",
            );
            for l in f.lines {
                let _ = write!(
                    out,
                    "<tr class=\"{}\"><td class=\"ln\">{}</td><td class=\"hits\">{}</td><td></td></tr>",
                    if l.hits > 0 { "hit" } else { "miss" },
                    l.line,
                    l.hits
                );
            }
            out.push_str("</tbody></table>");
        }
    }
    out.push_str("</main></body></html>\n");
    out
}

const HTML_HEAD: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>agito coverage report</title>
<style>
:root { color-scheme: light dark; --bg:#fff; --fg:#1c1c1e; --muted:#6b6b70; --line:#e4e4e7; --panel:#f7f7f8;
  --high:#1a7f37; --mid:#9a6700; --low:#cf222e; --hit:#dafbe1; --miss:#ffebe9; }
@media (prefers-color-scheme: dark) { :root { --bg:#111113; --fg:#ececf0; --muted:#9a9aa3; --line:#2a2a2e; --panel:#1a1a1d;
  --high:#3fb950; --mid:#d29922; --low:#f85149; --hit:#12261e; --miss:#2d1517; } }
body { margin:0; background:var(--bg); color:var(--fg); font:14px/1.5 system-ui, sans-serif; }
main { max-width:1100px; margin:0 auto; padding:32px 20px; }
h1 { font-size:22px; margin:0 0 4px; } .meta { color:var(--muted); margin:0 0 20px; }
a { color:inherit; }
.stats { display:flex; gap:12px; flex-wrap:wrap; margin:16px 0 24px; }
.stat { border:1px solid var(--line); border-radius:8px; padding:10px 16px; min-width:120px; }
.stat b { display:block; font-size:22px; font-variant-numeric:tabular-nums; } .stat span { color:var(--muted); }
.high { color:var(--high); } .mid { color:var(--mid); } .low { color:var(--low); } .none { color:var(--muted); }
table { border-collapse:collapse; width:100%; }
th { text-align:left; color:var(--muted); font-weight:500; border-bottom:1px solid var(--line); padding:6px 10px; }
td { border-bottom:1px solid var(--line); padding:6px 10px; vertical-align:top; }
td.num { white-space:nowrap; font-variant-numeric:tabular-nums; } td.num span { color:var(--muted); }
.name { font-family:ui-monospace, monospace; font-size:13px; overflow-wrap:anywhere; }
table.src td { border:0; padding:0 8px; font-family:ui-monospace, monospace; font-size:12px; }
table.src code { white-space:pre-wrap; overflow-wrap:anywhere; }
table.src .ln, table.src .hits { color:var(--muted); text-align:right; user-select:none; width:1%; white-space:nowrap; }
tr.hit { background:var(--hit); } tr.miss { background:var(--miss); }
</style></head><body><main>
"#;

#[cfg(test)]
mod tests {
    use agito::coverage::{
        CoverageThresholds, FunctionCoverage, OriginalFileCoverage, RuleUsage, ScriptCoverage,
        StylesheetCoverage,
    };

    use super::*;

    fn sample() -> Coverage {
        Coverage {
            scripts: vec![ScriptCoverage {
                url: "http://127.0.0.1:4000/app.js".into(),
                source: "function a() {\n  return 1;\n}\nfunction b() {}\n".into(),
                ranges: Vec::new(),
                functions: vec![
                    FunctionCoverage {
                        name: "a".into(),
                        start: 0,
                        end: 27,
                        count: 2,
                    },
                    FunctionCoverage {
                        name: "b".into(),
                        start: 28,
                        end: 43,
                        count: 0,
                    },
                ],
                lines: vec![
                    LineHits { line: 1, hits: 2 },
                    LineHits { line: 2, hits: 2 },
                    LineHits { line: 3, hits: 2 },
                    LineHits { line: 4, hits: 0 },
                ],
            }],
            stylesheets: vec![StylesheetCoverage {
                url: "http://127.0.0.1:4000/site.css".into(),
                source: ".a { color: red }\n.b { color: <blue> }\n".into(),
                rules: vec![
                    RuleUsage {
                        start: 0,
                        end: 17,
                        used: true,
                    },
                    RuleUsage {
                        start: 18,
                        end: 38,
                        used: false,
                    },
                ],
                lines: vec![LineHits { line: 1, hits: 1 }, LineHits { line: 2, hits: 0 }],
            }],
            original_files: vec![OriginalFileCoverage {
                path: "webpack:///src/cart.ts".into(),
                source: None,
                lines: vec![LineHits { line: 7, hits: 3 }],
                generated_from: vec!["http://127.0.0.1:4000/app.js".into()],
            }],
        }
    }

    #[test]
    fn reporter_specs() {
        assert_eq!("console".parse(), Ok(CoverageReporter::Console));
        assert_eq!(
            "html:out/cov".parse(),
            Ok(CoverageReporter::Html("out/cov".into()))
        );
        assert_eq!(
            "cobertura:c.xml".parse(),
            Ok(CoverageReporter::Cobertura("c.xml".into()))
        );
        assert!(
            "html"
                .parse::<CoverageReporter>()
                .unwrap_err()
                .contains("needs a path")
        );
        assert!(
            "lcov:x"
                .parse::<CoverageReporter>()
                .unwrap_err()
                .contains("unknown")
        );
    }

    #[test]
    fn lines_of_offsets() {
        let starts = line_starts("ab\ncd\n\nef");
        assert_eq!(line_of(&starts, 0), 1);
        assert_eq!(line_of(&starts, 2), 1);
        assert_eq!(line_of(&starts, 3), 2);
        assert_eq!(line_of(&starts, 7), 4);
    }

    #[test]
    fn cobertura_has_packages_classes_lines_and_methods() {
        let xml = cobertura(&sample(), UNIX_EPOCH);
        assert!(
            xml.contains("lines-covered=\"5\" lines-valid=\"7\""),
            "{xml}"
        );
        assert!(
            xml.contains("<package name=\"127.0.0.1:4000\" line-rate=\"0.6667\""),
            "{xml}"
        );
        assert!(xml.contains("<package name=\"webpack\""), "{xml}");
        assert!(
            xml.contains("<class name=\"app.js\" filename=\"http://127.0.0.1:4000/app.js\" line-rate=\"0.7500\""),
            "{xml}"
        );
        assert!(xml.contains("<class name=\"cart.ts\""), "{xml}");
        assert!(
            xml.contains("<method name=\"b\" signature=\"\" line-rate=\"0\""),
            "{xml}"
        );
        assert!(
            xml.contains("<lines><line number=\"1\" hits=\"2\" branch=\"false\"/></lines>"),
            "{xml}"
        );
        assert!(
            xml.contains("<line number=\"4\" hits=\"0\" branch=\"false\"/>"),
            "{xml}"
        );
        assert!(xml.contains("timestamp=\"0\""), "{xml}");
    }

    #[test]
    fn html_has_an_index_and_a_page_per_file() {
        let pages = html(&sample());
        let names: Vec<&str> = pages.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["index.html", "files/0.html", "files/1.html", "files/2.html"]
        );
        let index = &pages[0].1;
        assert!(index.contains("<a href=\"files/0.html\">http://127.0.0.1:4000/app.js</a>"));
        assert!(index.contains("75.0%"), "{index}");
        let css = &pages[2].1;
        assert!(
            css.contains("<tr class=\"miss\"><td class=\"ln\">2</td>"),
            "{css}"
        );
        assert!(css.contains("&lt;blue&gt;"), "{css}");
        assert!(css.contains("href=\"../index.html\""));
        let original = &pages[3].1;
        assert!(original.contains("does not include this file's text"));
        assert!(original.contains("<td class=\"ln\">7</td><td class=\"hits\">3</td>"));
    }

    #[test]
    fn console_lists_files_totals_and_thresholds() {
        let coverage = sample();
        let checks = CoverageThresholds {
            js_lines: Some(80.0),
            css_rules: Some(50.0),
            ..CoverageThresholds::none()
        }
        .checks(&coverage.summary());
        let text = console(&coverage, &checks, false);
        assert!(
            text.contains(
                "js            3/4  75.0%       1/2  50.0%  http://127.0.0.1:4000/app.js"
            ),
            "{text}"
        );
        assert!(text.contains("JS lines        3/4 (75.0%)"), "{text}");
        assert!(
            text.contains("js.lines >= 80%: 3/4 (75.0%) (below)"),
            "{text}"
        );
        assert!(
            text.contains("css.rules >= 50%: 1/2 (50.0%) (ok)"),
            "{text}"
        );
        let empty = console(&Coverage::default(), &[], false);
        assert!(empty.contains("No coverage was collected"), "{empty}");
    }

    #[test]
    fn read_all_merges_every_test_s_file() {
        let dir = std::env::temp_dir().join(format!("agito-cov-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("binary")).unwrap();
        let one = sample();
        let mut two = sample();
        two.scripts[0].lines[3].hits = 1;
        two.scripts[0].functions[1].count = 1;
        std::fs::write(dir.join("binary/a.json"), serde_json::to_vec(&one).unwrap()).unwrap();
        std::fs::write(dir.join("binary/b.json"), serde_json::to_vec(&two).unwrap()).unwrap();
        std::fs::write(dir.join("binary/notes.txt"), "not coverage").unwrap();
        let total = read_all(&dir).unwrap();
        // `merge` recomputes a script's lines from its ranges, which the sample leaves empty;
        // functions add up as they are.
        assert_eq!(total.scripts.len(), 1);
        assert_eq!(
            total.summary().js_functions,
            Totals {
                total: 2,
                covered: 2
            }
        );
        assert_eq!(
            total.summary().css_rules,
            Totals {
                total: 2,
                covered: 1
            }
        );
        assert_eq!(total.original_files[0].lines[0].hits, 6);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
