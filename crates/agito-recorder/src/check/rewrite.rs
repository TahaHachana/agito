//! Writing repairs into the sources: each broken call is replaced, from its method's name
//! to its closing parenthesis, by its repair. The receiver, the rest of the chain and the
//! rest of the file are left as they are, byte for byte. A port of Motus's
//! `SelectorRewriter`, which replaced Roslyn syntax nodes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::{CheckResult, CheckStatus, Confidence, Manifests};

/// What [`apply_fixes`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixReport {
    /// The calls it tried to fix: broken ones whose best repair is
    /// [`Confidence::High`].
    pub attempted: usize,
    /// The calls it fixed.
    pub applied: usize,
    /// The files it changed.
    pub files: Vec<PathBuf>,
}

/// Writes each broken call's best repair into its file, when the repair is
/// [`Confidence::High`] and the call was checked as written. Each result fixed gets
/// [`fixed`](CheckResult::fixed); one that could not be gets
/// [`fix_error`](CheckResult::fix_error). Fixes are recorded in `manifests`; save them
/// with [`Manifests::save`].
///
/// With `backup`, each file is copied to `<file>.bak` before it is changed.
pub fn apply_fixes(
    results: &mut [CheckResult],
    manifests: &mut Manifests,
    backup: bool,
) -> FixReport {
    let mut by_file: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
    for (i, r) in results.iter().enumerate() {
        let sure = r
            .repairs
            .first()
            .is_some_and(|repair| repair.confidence == Confidence::High);
        if r.status == CheckStatus::Broken
            && sure
            && r.call.unchecked.is_none()
            && r.fixed.is_none()
        {
            by_file.entry(r.call.file.clone()).or_default().push(i);
        }
    }

    let mut report = FixReport::default();
    for (file, mut indices) in by_file {
        report.attempted += indices.len();
        let mut source = match std::fs::read_to_string(&file) {
            Ok(s) => s,
            Err(e) => {
                for i in indices {
                    results[i].fix_error = Some(format!("could not read the file: {e}"));
                }
                continue;
            }
        };
        // From the end of the file back, so the offsets of those still to do hold.
        indices.sort_by_key(|&i| std::cmp::Reverse(results[i].call.span.start));
        let mut applied = Vec::new();
        let mut limit = usize::MAX;
        for i in indices {
            let call = &results[i].call;
            let span = call.span.clone();
            if span.end > limit {
                results[i].fix_error = Some("it overlaps another fix".to_owned());
                continue;
            }
            if source.get(span.clone()) != Some(call.text.as_str()) {
                results[i].fix_error = Some("the file changed since it was read".to_owned());
                continue;
            }
            let replacement = results[i].repairs[0].replacement.clone();
            source.replace_range(span.clone(), &replacement);
            limit = span.start;
            applied.push(i);
        }
        if applied.is_empty() {
            continue;
        }

        let written = (|| {
            if backup {
                let mut bak = file.clone().into_os_string();
                bak.push(".bak");
                std::fs::copy(&file, bak)?;
            }
            std::fs::write(&file, &source)
        })();
        if let Err(e) = written {
            for i in applied {
                results[i].fix_error = Some(format!("could not write the file: {e}"));
            }
            continue;
        }
        report.applied += applied.len();
        report.files.push(file);
        for i in applied {
            let repair = results[i].repairs[0].clone();
            if let Some(entry) = results[i].entry {
                manifests.record_fix(entry, &repair);
            }
            results[i].fixed = Some(repair.replacement);
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::{CheckResult, CheckStatus, Repair, scan_source};
    use super::*;
    use crate::manifest::{SelectorEntry, SelectorManifest};

    fn repair(selector: &str, confidence: Confidence) -> Repair {
        let (method, replacement) = crate::emit::locator_method_call(selector);
        Repair {
            replacement,
            locator_method: method.to_owned(),
            selector: selector.to_owned(),
            strategy: "test".to_owned(),
            confidence,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("agito-rewrite-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const SOURCE: &str = r##"#[agito::test]
async fn signs_in(page: Page) -> agito::Result<()> {
    page.locator("#old-email").fill("a@b.c").await?;
    page.get_by_test_id("old-save")
        .click()
        .await?;
    page.locator(
        "css=main > div:nth-child(3)",
    ).click().await?;
    page.locator("#gone").click().await?;
    Ok(())
}
"##;

    #[test]
    fn sure_repairs_are_written_in_place() {
        let dir = scratch("fix");
        let file = dir.join("login.rs");
        std::fs::write(&file, SOURCE).unwrap();
        let calls = scan_source(SOURCE, &file).calls;
        assert_eq!(calls.len(), 4);

        let mut manifests = Manifests::new();
        let manifest_path = dir.join("login.selectors.json");
        manifests.add(
            manifest_path.clone(),
            SelectorManifest {
                version: 1,
                entries: vec![SelectorEntry {
                    selector: "data-testid=old-save".into(),
                    locator_method: "get_by_test_id".into(),
                    source_file: "login.rs".into(),
                    source_line: 4,
                    page_url: "https://shop.test/".into(),
                    fingerprint: None,
                }],
            },
        );

        let mut results: Vec<CheckResult> = calls
            .into_iter()
            .map(|call| {
                let entry = manifests.find(&call);
                CheckResult {
                    entry,
                    ..CheckResult::new(call, CheckStatus::Broken)
                }
            })
            .collect();
        results[0].repairs = vec![repair("css=[name=\"email\"]", Confidence::High)];
        results[1].repairs = vec![
            repair("data-testid=save", Confidence::High),
            repair("text=Save", Confidence::High),
        ];
        results[2].repairs = vec![repair("role=button[name=\"Go\"]", Confidence::High)];
        // Not sure enough to write.
        results[3].repairs = vec![repair("#here", Confidence::Medium)];

        let report = apply_fixes(&mut results, &mut manifests, true);
        assert_eq!(
            report,
            FixReport {
                attempted: 3,
                applied: 3,
                files: vec![file.clone()],
            }
        );
        let fixed = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            fixed,
            r##"#[agito::test]
async fn signs_in(page: Page) -> agito::Result<()> {
    page.locator("css=[name=\"email\"]").fill("a@b.c").await?;
    page.get_by_test_id("save")
        .click()
        .await?;
    page.get_by_role("button", Some("Go")).click().await?;
    page.locator("#gone").click().await?;
    Ok(())
}
"##
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("login.rs.bak")).unwrap(),
            SOURCE
        );
        assert_eq!(
            results[1].fixed.as_deref(),
            Some("get_by_test_id(\"save\")")
        );
        assert_eq!(results[3].fixed, None);

        // The manifest follows the source.
        let written = manifests.save().unwrap();
        assert_eq!(written, std::slice::from_ref(&manifest_path));
        let manifest = SelectorManifest::read(&manifest_path).unwrap();
        assert_eq!(manifest.entries[0].selector, "data-testid=save");
        assert_eq!(manifest.entries[0].locator_method, "get_by_test_id");

        // A second pass finds nothing to do: those fixed are not tried again.
        let again = apply_fixes(&mut results, &mut manifests, false);
        assert_eq!(again.applied, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_changed_since_it_was_read_is_left_alone() {
        let dir = scratch("changed");
        let file = dir.join("t.rs");
        let source = "fn f() { page.locator(\"#a\"); }\n";
        let call = scan_source(source, Path::new(&file)).calls.remove(0);
        std::fs::write(&file, "fn f() { page.locator(\"#b\"); }\n").unwrap();
        let mut results = vec![CheckResult {
            repairs: vec![repair("#c", Confidence::High)],
            ..CheckResult::new(call, CheckStatus::Broken)
        }];
        let report = apply_fixes(&mut results, &mut Manifests::new(), false);
        assert_eq!(report.applied, 0);
        assert_eq!(report.attempted, 1);
        assert_eq!(
            results[0].fix_error.as_deref(),
            Some("the file changed since it was read")
        );
        assert!(!dir.join("t.rs.bak").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
