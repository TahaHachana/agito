//! `agito record`: opens a browser window, records what the person does in it, and writes an
//! `#[agito::test]` function with a selector manifest next to it.

use std::path::PathBuf;

use agito::{Browser, ConnectOptions, ContextOptions, LaunchOptions, Viewport};
use agito_recorder::{
    EmitOptions, Recorder, RecorderOptions, SelectorManifest, emit_test, manifest_path_for,
};
use anyhow::{Context, Result, bail};
use clap::Args;
use tokio::sync::mpsc;

#[derive(Args, Debug)]
pub struct RecordArgs {
    /// The page to start on: a URL, a local HTML file, or a host name. Without it, the
    /// window opens blank and you type the address yourself.
    #[arg(long)]
    pub url: Option<String>,

    /// Where to write the test. The selector manifest goes next to it, as
    /// <name>.selectors.json.
    #[arg(short, long, default_value = "recorded_test.rs")]
    pub output: PathBuf,

    /// Overwrite the output and its manifest if they exist.
    #[arg(long)]
    pub force: bool,

    /// The name of the generated test function.
    #[arg(long, default_value = "recorded_scenario")]
    pub test_name: String,

    /// Wait between actions as long as you did, for pages that need the time.
    #[arg(long)]
    pub preserve_timing: bool,

    /// Record in a browser that is already running, at this DevTools endpoint (ws://... or
    /// http://host:port), instead of launching one. agito opens a window in its default
    /// context, which keeps its logins, and closes that window afterwards. The viewport
    /// size does not apply there.
    #[arg(long)]
    pub connect: Option<String>,

    /// Viewport width in CSS pixels.
    #[arg(long, default_value_t = 1280)]
    pub width: u32,

    /// Viewport height in CSS pixels.
    #[arg(long, default_value_t = 720)]
    pub height: u32,

    /// Launch the browser without a window. Only agito's own tests want this: nobody can
    /// use a window that is not there.
    #[arg(long, hide = true)]
    pub headless: bool,
}

pub async fn record(args: RecordArgs) -> Result<()> {
    if !is_identifier(&args.test_name) {
        bail!(
            "--test-name {:?} is not a Rust function name: use letters, digits and underscores, \
             not starting with a digit",
            args.test_name
        );
    }
    let manifest_path = manifest_path_for(&args.output);
    if !args.force {
        for path in [&args.output, &manifest_path] {
            if path.exists() {
                bail!("{} exists; pass --force to overwrite it", path.display());
            }
        }
    }
    let url = args
        .url
        .as_deref()
        .map(crate::capture::target_url)
        .transpose()?;

    let browser = match &args.connect {
        Some(endpoint) => agito::connect(endpoint, ConnectOptions::default())
            .await
            .with_context(|| format!("could not connect to {endpoint}"))?,
        None => agito::launch(LaunchOptions {
            headless: args.headless,
            ..Default::default()
        })
        .await
        .context("could not launch a browser (run `agito install` to download one)")?,
    };
    let outcome = record_in(&browser, url.as_deref(), &args, &manifest_path).await;
    // A launched browser is shut down; a connected one is only let go of.
    if let Err(err) = browser.close().await {
        eprintln!("warning: the browser did not close cleanly: {err}");
    }
    outcome
}

async fn record_in(
    browser: &Browser,
    url: Option<&str>,
    args: &RecordArgs,
    manifest_path: &std::path::Path,
) -> Result<()> {
    let options = ContextOptions {
        viewport: Some(Viewport {
            width: args.width,
            height: args.height,
        }),
        ..Default::default()
    };
    // In a browser of the person's own, record in its default context, which has their
    // logins; a new context would start signed out.
    let page = if args.connect.is_some() {
        browser.default_context(options).await?.new_page().await?
    } else {
        browser.new_page(options).await?
    };
    let recorder = Recorder::start(&page, RecorderOptions::default()).await?;
    if let Some(url) = url {
        page.goto(url)
            .await
            .with_context(|| format!("could not open {url}"))?;
    }

    println!("Recording. Use the browser, then press Enter here (or close the window) to stop.");
    let (stop, mut stopped) = mpsc::unbounded_channel::<()>();
    let closed = stop.clone();
    page.on_close(move || {
        let _ = closed.send(());
    });
    // A thread of its own, not a blocking task: if the window is closed instead, the read
    // never returns, and the runtime would wait for it on the way out.
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        let _ = stop.send(());
    });
    tokio::select! {
        _ = stopped.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }

    let actions = recorder.stop().await;
    if args.connect.is_some() {
        // The browser stays; the window agito opened for recording goes.
        let _ = page.close().await;
    }
    let emitted = emit_test(
        &actions,
        &EmitOptions {
            test_name: args.test_name.clone(),
            preserve_timing: args.preserve_timing,
            ..Default::default()
        },
    );
    if let Some(dir) = args.output.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("could not create {}", dir.display()))?;
    }
    std::fs::write(&args.output, &emitted.source)
        .with_context(|| format!("could not write {}", args.output.display()))?;
    println!(
        "Recorded {} action{} to {}",
        actions.len(),
        if actions.len() == 1 { "" } else { "s" },
        args.output.display()
    );
    let manifest = SelectorManifest::new(&args.output, &emitted.locators);
    manifest
        .write(manifest_path)
        .with_context(|| format!("could not write {}", manifest_path.display()))?;
    println!(
        "Selector manifest saved to {} ({} entr{})",
        manifest_path.display(),
        manifest.entries.len(),
        if manifest.entries.len() == 1 {
            "y"
        } else {
            "ies"
        }
    );
    Ok(())
}

/// A name a Rust function can have (keywords aside, which the compiler will point out).
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
        && name != "_"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_names_must_be_identifiers() {
        assert!(is_identifier("recorded_scenario"));
        assert!(is_identifier("_login2"));
        assert!(!is_identifier("2fast"));
        assert!(!is_identifier("log-in"));
        assert!(!is_identifier("_"));
        assert!(!is_identifier(""));
    }
}
