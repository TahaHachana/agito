//! `agito codegen`: opens pages, finds their interactive elements, and writes a page object
//! for each, with a selector manifest next to it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agito::{
    Browser, ConnectOptions, ContextOptions, LaunchOptions, NavigateOptions, Page, WaitUntil,
};
use agito_recorder::{
    AnalysisOptions, PageObjectOptions, SelectorManifest, analyze_page, emit_page_object,
    manifest_path_for, page_object_file_name, page_struct_name,
};
use anyhow::{Context, Result, bail};
use clap::Args;

#[derive(Args, Debug)]
pub struct CodegenArgs {
    /// The pages to generate page objects for: URLs, local HTML files, or host names. With
    /// --connect and no pages, the browser's active tab is used; with --headed and none, you
    /// open the page yourself.
    pub urls: Vec<String>,

    /// The directory to write to. Each page object goes in a file named for its struct
    /// (shop_test_login_page.rs for ShopTestLoginPage), with its selector manifest next to it.
    #[arg(short, long, default_value = ".")]
    pub output: PathBuf,

    /// Overwrite page objects and manifests that exist.
    #[arg(long)]
    pub force: bool,

    /// Selector strategies to try first, by prefix, comma-separated: for example
    /// role,data-testid,text,css. The others follow in their usual order.
    #[arg(long, value_delimiter = ',')]
    pub selector_priority: Vec<String>,

    /// Only analyze inside the element this CSS selector matches, such as "#login-form" or
    /// ".modal".
    #[arg(long)]
    pub scope: Option<String>,

    /// Also find elements that script made interactive (a pointer cursor or a tabindex, and a
    /// click, key or input listener of their own). Listeners a framework attaches higher up,
    /// as React does, are not seen.
    #[arg(long)]
    pub detect_listeners: bool,

    /// How long to wait for each page to load, in milliseconds.
    #[arg(long, default_value_t = 30_000)]
    pub timeout: u64,

    /// Use a browser that is already running, at this DevTools endpoint (ws://... or
    /// http://host:port), instead of launching one. Its logins come along. The pages given
    /// open in a new tab, which is closed afterwards.
    #[arg(long, conflicts_with = "headed")]
    pub connect: Option<String>,

    /// Show the browser window, and wait for Enter before analyzing each page, so you can sign
    /// in or open the part of the page you want first.
    #[arg(long)]
    pub headed: bool,
}

pub async fn codegen(args: CodegenArgs) -> Result<()> {
    if args.urls.is_empty() && args.connect.is_none() && !args.headed {
        bail!("give at least one page to analyze, or use --connect or --headed");
    }
    let urls = args
        .urls
        .iter()
        .map(|u| crate::capture::target_url(u))
        .collect::<Result<Vec<_>>>()?;
    let browser = match &args.connect {
        Some(endpoint) => agito::connect(endpoint, ConnectOptions::default())
            .await
            .with_context(|| format!("could not connect to {endpoint}"))?,
        None => agito::launch(LaunchOptions {
            headless: !args.headed,
            ..Default::default()
        })
        .await
        .context("could not launch a browser (run `agito install` to download one)")?,
    };
    let outcome = generate(&browser, &urls, &args).await;
    if let Err(err) = browser.close().await {
        eprintln!("warning: the browser did not close cleanly: {err}");
    }
    outcome
}

async fn generate(browser: &Browser, urls: &[String], args: &CodegenArgs) -> Result<()> {
    let mut writer = Writer {
        args,
        names: HashSet::new(),
    };
    let options = AnalysisOptions {
        selector_priority: args.selector_priority.clone(),
        detect_event_listeners: args.detect_listeners,
        scope: args.scope.clone(),
        ..Default::default()
    };

    if args.connect.is_some() {
        let context = browser.default_context(ContextOptions::default()).await?;
        if urls.is_empty() {
            let page =
                active_tab(&context.pages()).context("the browser has no open tab to analyze")?;
            check_priority(&page, &options)?;
            return writer.write(&page, &options).await;
        }
        // A tab of agito's own, closed afterwards: the person's tabs are left as they are.
        let page = context.new_page().await?;
        let outcome = async {
            check_priority(&page, &options)?;
            for url in urls {
                open(&page, url, args.timeout).await?;
                writer.write(&page, &options).await?;
            }
            Ok(())
        }
        .await;
        let _ = page.close().await;
        return outcome;
    }

    let page = browser.new_page(ContextOptions::default()).await?;
    check_priority(&page, &options)?;
    if urls.is_empty() {
        // --headed with nothing to open: the person opens it.
        let page = pause(&page, "Open the page you want in the browser").await?;
        return writer.write(&page, &options).await;
    }
    for url in urls {
        open(&page, url, args.timeout).await?;
        let page = if args.headed {
            pause(&page, "Get the page ready in the browser").await?
        } else {
            page.clone()
        };
        writer.write(&page, &options).await?;
    }
    Ok(())
}

/// Writes the page objects, keeping their struct names apart.
struct Writer<'a> {
    args: &'a CodegenArgs,
    names: HashSet<String>,
}

impl Writer<'_> {
    async fn write(&mut self, page: &Page, options: &AnalysisOptions) -> Result<()> {
        let url = page.url();
        if url.is_empty() || url == "about:blank" {
            bail!("no page is open: open one before analyzing");
        }
        println!("Analyzing {url}...");
        let elements = analyze_page(page, options)
            .await
            .with_context(|| format!("could not analyze {url}"))?;

        let mut struct_name = page_struct_name(&url);
        let mut n = 1;
        while self.names.contains(&struct_name) {
            n += 1;
            struct_name = format!("{}{n}Page", page_struct_name(&url).trim_end_matches("Page"));
        }
        self.names.insert(struct_name.clone());
        let path = self.args.output.join(page_object_file_name(&struct_name));
        let manifest_path = manifest_path_for(&path);
        if !self.args.force {
            for path in [&path, &manifest_path] {
                if path.exists() {
                    bail!("{} exists; pass --force to overwrite it", path.display());
                }
            }
        }

        let emitted = emit_page_object(
            &elements,
            &PageObjectOptions {
                struct_name: struct_name.clone(),
                page_url: url.clone(),
            },
        );
        create_parent(&path)?;
        std::fs::write(&path, &emitted.source)
            .with_context(|| format!("could not write {}", path.display()))?;
        let missing = elements.iter().filter(|e| e.selector.is_none()).count();
        println!(
            "  Wrote {} ({struct_name}: {}{})",
            path.display(),
            plural(elements.len(), "element", "elements"),
            if missing == 0 {
                String::new()
            } else {
                format!(", {missing} without a selector: see the TODOs")
            }
        );
        let manifest = SelectorManifest::new(&path, &emitted.locators);
        manifest
            .write(&manifest_path)
            .with_context(|| format!("could not write {}", manifest_path.display()))?;
        println!(
            "  Selector manifest saved to {} ({})",
            manifest_path.display(),
            plural(manifest.entries.len(), "entry", "entries")
        );
        Ok(())
    }
}

/// Opens `url` and waits for the network to settle, so what scripts render is there.
async fn open(page: &Page, url: &str, timeout_ms: u64) -> Result<()> {
    page.goto_with(
        url,
        NavigateOptions {
            wait_until: WaitUntil::NetworkIdle,
            timeout: Some(Duration::from_millis(timeout_ms)),
            ..Default::default()
        },
    )
    .await
    .with_context(|| format!("could not open {url}"))?;
    Ok(())
}

/// Waits for Enter, then returns the tab to analyze: the newest of `page`'s context, since
/// the person may have opened others.
async fn pause(page: &Page, what: &str) -> Result<Page> {
    println!("{what}, then press Enter here to analyze it.");
    tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    })
    .await?;
    active_tab(&page.context().pages()).context("every tab was closed")
}

/// The tab to analyze: the newest showing a web page or file, else the newest.
fn active_tab(pages: &[Page]) -> Option<Page> {
    pages
        .iter()
        .rev()
        .find(|p| {
            let url = p.url();
            ["http:", "https:", "file:"]
                .iter()
                .any(|scheme| url.starts_with(scheme))
        })
        .or(pages.last())
        .cloned()
}

/// Fails on a --selector-priority name no strategy has, naming the ones there are.
fn check_priority(page: &Page, options: &AnalysisOptions) -> Result<()> {
    let selectors = page.context().selectors();
    for name in &options.selector_priority {
        if selectors.get(name).is_none() {
            let known: Vec<String> = selectors
                .by_priority()
                .iter()
                .map(|s| s.name().to_owned())
                .filter(|n| !n.starts_with('_') && n != "backend-node-id")
                .collect();
            bail!(
                "--selector-priority: no selector strategy is called {name:?}; there are {}",
                known.join(", ")
            );
        }
    }
    Ok(())
}

fn create_parent(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("could not create {}", dir.display()))?;
    }
    Ok(())
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
