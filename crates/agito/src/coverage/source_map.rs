//! Source Map v3: finding a script's or stylesheet's map, reading it, and carrying coverage
//! back to the original files.

use std::collections::BTreeMap;

use base64::Engine;
use serde::Deserialize;
use url::Url;

use super::ranges::{Utf16Offsets, count_at, is_blank};
use super::{CoverageRange, LineHits, OriginalFileCoverage};

/// A parsed source map.
#[derive(Debug)]
pub(crate) struct SourceMap {
    /// Each original file's path: a URL where one can be resolved, else as the map names it.
    sources: Vec<String>,
    /// Each original file's text, where the map embeds it.
    contents: Vec<Option<String>>,
    /// The segments of each generated line.
    lines: Vec<Vec<Segment>>,
}

#[derive(Debug, Clone, Copy)]
struct Segment {
    /// The generated column, in UTF-16 units.
    column: u32,
    /// The original file and zero-based line, when the segment maps to one.
    original: Option<(u32, u32)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Json {
    version: u32,
    #[serde(default)]
    sources: Vec<Option<String>>,
    #[serde(default)]
    sources_content: Vec<Option<String>>,
    #[serde(default)]
    source_root: Option<String>,
    #[serde(default)]
    mappings: String,
    #[serde(default)]
    sections: Option<serde_json::Value>,
}

impl SourceMap {
    /// Reads a map. Paths of original files are resolved against `map_url` where there is one.
    pub(crate) fn parse(text: &str, map_url: Option<&Url>) -> Result<Self, String> {
        // A map may start with a line that keeps it from being run as script.
        let text = text.strip_prefix(")]}'").unwrap_or(text);
        let json: Json =
            serde_json::from_str(text).map_err(|e| format!("not a source map: {e}"))?;
        if json.version != 3 {
            return Err(format!(
                "source map version {} is not supported",
                json.version
            ));
        }
        if json.sections.is_some() {
            return Err("index source maps (with sections) are not supported".into());
        }
        let root = json.source_root.unwrap_or_default();
        let sources = json
            .sources
            .iter()
            .map(|s| resolve_source(&root, s.as_deref().unwrap_or_default(), map_url))
            .collect();
        Ok(Self {
            sources,
            contents: json.sources_content,
            lines: decode_mappings(&json.mappings)?,
        })
    }
}

fn resolve_source(root: &str, source: &str, map_url: Option<&Url>) -> String {
    // A source that is a URL of its own does not take the root.
    if Url::parse(source).is_ok() {
        return source.to_owned();
    }
    let joined = if root.is_empty() {
        source.to_owned()
    } else if root.ends_with('/') || source.starts_with('/') {
        format!("{root}{source}")
    } else {
        format!("{root}/{source}")
    };
    if Url::parse(&joined).is_ok() {
        return joined;
    }
    map_url
        .and_then(|base| base.join(&joined).ok())
        .filter(|u| u.scheme() != "data")
        .map_or(joined, String::from)
}

fn decode_mappings(mappings: &str) -> Result<Vec<Vec<Segment>>, String> {
    let mut lines = Vec::new();
    // Every field but the generated column carries over from one segment to the next. The
    // original column and the name are not needed.
    let (mut source, mut line) = (0i64, 0i64);
    for text in mappings.split(';') {
        let mut segments = Vec::new();
        let mut generated = 0i64;
        for segment in text.split(',').filter(|s| !s.is_empty()) {
            let fields = vlq(segment)?;
            match fields.len() {
                1 | 4 | 5 => {}
                n => return Err(format!("a mapping segment has {n} fields")),
            }
            generated += fields[0];
            let original = if fields.len() >= 4 {
                source += fields[1];
                line += fields[2];
                u32::try_from(source).ok().zip(u32::try_from(line).ok())
            } else {
                None
            };
            let Ok(column) = u32::try_from(generated) else {
                return Err("a mapping has a negative column".into());
            };
            segments.push(Segment { column, original });
        }
        // Segments are meant to be in column order; not every tool keeps them so.
        segments.sort_by_key(|s| s.column);
        lines.push(segments);
    }
    Ok(lines)
}

/// Decodes one segment's base64 VLQ fields.
fn vlq(segment: &str) -> Result<Vec<i64>, String> {
    let mut fields = Vec::with_capacity(5);
    let (mut value, mut shift) = (0i64, 0u32);
    for c in segment.bytes() {
        let digit = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("{:?} is not a base64 VLQ digit", c as char)),
        };
        if shift > 60 {
            return Err("a mapping value is too large".into());
        }
        value |= i64::from(digit & 0x1f) << shift;
        if digit & 0x20 == 0 {
            let magnitude = value >> 1;
            fields.push(if value & 1 == 1 {
                -magnitude
            } else {
                magnitude
            });
            value = 0;
            shift = 0;
        } else {
            shift += 5;
        }
    }
    if shift != 0 {
        return Err("a mapping segment ends in the middle of a value".into());
    }
    Ok(fields)
}

/// The URL in the last `sourceMappingURL` comment of a script or stylesheet.
pub(crate) fn find_reference(source: &str) -> Option<&str> {
    const KEY: &str = "sourceMappingURL=";
    let mut end = source.len();
    while let Some(at) = source[..end].rfind(KEY) {
        end = at;
        let before = source[..at].trim_end_matches([' ', '\t']);
        let marked = before.ends_with("//#")
            || before.ends_with("//@")
            || before.ends_with("/*#")
            || before.ends_with("/*@");
        if !marked {
            continue;
        }
        let value = &source[at + KEY.len()..];
        let value = value
            .split(|c: char| c.is_whitespace() || c == '\'' || c == '"')
            .next()
            .unwrap_or_default();
        let value = value.split("*/").next().unwrap_or_default();
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

/// The text of a `data:` URL.
pub(crate) fn decode_data_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let bytes = if meta.to_ascii_lowercase().ends_with(";base64") {
        base64::engine::general_purpose::STANDARD
            .decode(percent_decode(data).trim_ascii())
            .ok()?
    } else {
        percent_decode(data)
    };
    String::from_utf8(bytes).ok()
}

/// `data` with its `%XX` escapes decoded; a `%` without two hex digits is kept.
fn percent_decode(data: &str) -> Vec<u8> {
    let bytes = data.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = data.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Carries a generated file's coverage to the original files its map points into. Each
/// original line gets the highest count of the generated code mapped to it; a line no covered
/// code maps to is left out.
pub(crate) fn remap(
    generated: &str,
    ranges: &[CoverageRange],
    map: &SourceMap,
    generated_url: &str,
) -> Vec<OriginalFileCoverage> {
    let offsets = Utf16Offsets::new(generated);
    // Where each generated line starts: (byte offset, UTF-16 offset).
    let mut line_starts = vec![(0usize, 0usize)];
    let mut units = 0;
    for (i, c) in generated.char_indices() {
        units += c.len_utf16();
        if c == '\n' {
            line_starts.push((i + 1, units));
        }
    }
    let bytes = generated.as_bytes();
    let mut hits: BTreeMap<u32, BTreeMap<u32, u64>> = BTreeMap::new();
    for (line, segments) in map.lines.iter().enumerate() {
        let Some(&(line_start, line_units)) = line_starts.get(line) else {
            break;
        };
        let line_end = line_starts.get(line + 1).map_or(bytes.len(), |s| s.0);
        let byte_at = |column: u32| {
            offsets
                .byte(line_units + column as usize)
                .clamp(line_start, line_end)
        };
        for (k, segment) in segments.iter().enumerate() {
            let Some((source, original_line)) = segment.original else {
                continue;
            };
            let start = byte_at(segment.column);
            let end = segments
                .get(k + 1)
                .map_or(line_end, |next| byte_at(next.column));
            // The segment's first non-blank character stands for it.
            let Some(first) = bytes[start..end.max(start)]
                .iter()
                .position(|b| !is_blank(*b))
            else {
                continue;
            };
            let Some(count) = count_at(ranges, start + first) else {
                continue;
            };
            let line_hits = hits
                .entry(source)
                .or_default()
                .entry(original_line)
                .or_default();
            *line_hits = (*line_hits).max(count);
        }
    }
    hits.into_iter()
        .filter_map(|(source, lines)| {
            let path = map.sources.get(source as usize)?.clone();
            Some(OriginalFileCoverage {
                path,
                source: map.contents.get(source as usize).cloned().flatten(),
                lines: lines
                    .into_iter()
                    .map(|(line, hits)| LineHits {
                        line: line + 1,
                        hits,
                    })
                    .collect(),
                generated_from: vec![generated_url.to_owned()],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vlq_digits_decode() {
        assert_eq!(vlq("AAAA").unwrap(), vec![0, 0, 0, 0]);
        assert_eq!(vlq("C").unwrap(), vec![1]);
        assert_eq!(vlq("D").unwrap(), vec![-1]);
        // 16 needs a continuation digit.
        assert_eq!(vlq("gB").unwrap(), vec![16]);
        assert_eq!(vlq("SAAQ").unwrap(), vec![9, 0, 0, 8]);
        assert!(vlq("g").is_err(), "ends mid-value");
        assert!(vlq("A!").is_err());
    }

    #[test]
    fn mappings_carry_fields_across_segments_and_lines() {
        // Line 1: column 0 -> source 0 line 0; column 4 -> source 0 line 1.
        // Line 2: column 2 -> source 1 line 1 (source +1, line +0).
        // Line 3: a segment that maps nowhere.
        let lines = decode_mappings("AAAA,IACA;ECAA;C").unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0][0].original, Some((0, 0)));
        assert_eq!(lines[0][1].column, 4);
        assert_eq!(lines[0][1].original, Some((0, 1)));
        assert_eq!(lines[1][0].column, 2);
        assert_eq!(lines[1][0].original, Some((1, 1)));
        assert_eq!(lines[2][0].original, None);
    }

    #[test]
    fn sources_resolve_against_the_root_and_the_map() {
        let map_url = Url::parse("https://shop.test/assets/app.js.map").unwrap();
        let map = SourceMap::parse(
            r#"{"version":3,"sourceRoot":"../src","sources":["cart.ts","webpack:///x.ts"],"mappings":""}"#,
            Some(&map_url),
        )
        .unwrap();
        assert_eq!(
            map.sources,
            ["https://shop.test/src/cart.ts", "webpack:///x.ts"]
        );
        assert!(SourceMap::parse(r#"{"version":2,"mappings":""}"#, None).is_err());
        assert!(
            SourceMap::parse(r#"{"version":3,"sections":[]}"#, None)
                .unwrap_err()
                .contains("index")
        );
    }

    #[test]
    fn the_last_marked_reference_wins() {
        let js = "a();\n//# sourceMappingURL=old.map\nconst s = 'sourceMappingURL=no';\n//# sourceMappingURL=app.js.map\n";
        assert_eq!(find_reference(js), Some("app.js.map"));
        let css = "a{}\n/*# sourceMappingURL=data:application/json;base64,e30= */";
        assert_eq!(
            find_reference(css),
            Some("data:application/json;base64,e30=")
        );
        assert_eq!(find_reference("x = 'sourceMappingURL=a.map'"), None);
    }

    #[test]
    fn data_urls_decode() {
        assert_eq!(
            decode_data_url("data:application/json;charset=utf-8;base64,eyJ2IjoxfQ==").as_deref(),
            Some(r#"{"v":1}"#)
        );
        assert_eq!(
            decode_data_url("data:application/json,%7B%22v%22%3A1%7D").as_deref(),
            Some(r#"{"v":1}"#)
        );
        assert_eq!(decode_data_url("https://x"), None);
    }

    #[test]
    fn coverage_lands_on_original_lines() {
        // Generated: one line, `a();b();`, from two original lines of one file; `b()` never ran.
        let generated = "a();b();";
        let map = SourceMap::parse(
            r#"{"version":3,"sources":["src.js"],"sourcesContent":["a();\nb();\n"],"mappings":"AAAA,IACA"}"#,
            None,
        )
        .unwrap();
        let ranges = [
            CoverageRange {
                start: 0,
                end: 4,
                count: 1,
            },
            CoverageRange {
                start: 4,
                end: 8,
                count: 0,
            },
        ];
        let files = remap(generated, &ranges, &map, "http://x/app.js");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "src.js");
        assert_eq!(files[0].source.as_deref(), Some("a();\nb();\n"));
        assert_eq!(
            files[0].lines,
            vec![LineHits { line: 1, hits: 1 }, LineHits { line: 2, hits: 0 }]
        );
        assert_eq!(files[0].generated_from, ["http://x/app.js"]);
    }

    #[test]
    fn columns_count_utf16_units() {
        // `é` is one UTF-16 unit and two bytes: column 6 is `b`, at byte 7.
        let generated = "'é';a;b";
        let map = SourceMap::parse(
            r#"{"version":3,"sources":["s.js"],"mappings":"AAAA,MACA"}"#,
            None,
        )
        .unwrap();
        let b = generated.find('b').unwrap();
        let ranges = [
            CoverageRange {
                start: 0,
                end: b,
                count: 2,
            },
            CoverageRange {
                start: b,
                end: b + 1,
                count: 0,
            },
        ];
        let files = remap(generated, &ranges, &map, "u");
        assert_eq!(
            files[0].lines,
            vec![LineHits { line: 1, hits: 2 }, LineHits { line: 2, hits: 0 }]
        );
    }
}
