//! Range arithmetic: flattening V8's nested ranges, summing runs, and counting lines.

use super::{CoverageRange, LineHits};

/// Turns nested ranges into sorted, non-overlapping ones where the innermost range decides
/// each byte's count, as V8 means them: a function's range holds the count of its body, and a
/// block inside it that never ran is a nested range with count 0. Adjacent ranges with the
/// same count are joined. A range that overlaps its parent without nesting is cut at the
/// parent's end.
pub(crate) fn flatten(mut ranges: Vec<CoverageRange>) -> Vec<CoverageRange> {
    ranges.retain(|r| r.end > r.start);
    // Outer ranges first: by start, the longer of two that start together first.
    ranges.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut out = Vec::new();
    let mut stack: Vec<CoverageRange> = Vec::new();
    // Everything before `pos` has been emitted.
    let mut pos = 0;
    for r in ranges {
        while let Some(top) = stack.last().copied() {
            if top.end > r.start {
                break;
            }
            emit(&mut out, pos.max(top.start), top.end, top.count);
            pos = pos.max(top.end);
            stack.pop();
        }
        if let Some(top) = stack.last() {
            emit(&mut out, pos.max(top.start), r.start, top.count);
        }
        pos = pos.max(r.start);
        let end = stack.last().map_or(r.end, |parent| r.end.min(parent.end));
        stack.push(CoverageRange {
            start: r.start,
            end,
            count: r.count,
        });
    }
    while let Some(top) = stack.pop() {
        emit(&mut out, pos.max(top.start), top.end, top.count);
        pos = pos.max(top.end);
    }
    out
}

/// Adds up flat range lists: each byte any list covers gets the sum of its counts.
pub(crate) fn sum<'a>(lists: impl IntoIterator<Item = &'a [CoverageRange]>) -> Vec<CoverageRange> {
    // (offset, change in count, change in how many lists cover it)
    let mut events: Vec<(usize, i128, i64)> = Vec::new();
    for list in lists {
        for r in list.iter().filter(|r| r.end > r.start) {
            events.push((r.start, i128::from(r.count), 1));
            events.push((r.end, -i128::from(r.count), -1));
        }
    }
    events.sort_by_key(|e| e.0);
    let mut out = Vec::new();
    let (mut count, mut covering) = (0i128, 0i64);
    let mut i = 0;
    while i < events.len() {
        let at = events[i].0;
        while i < events.len() && events[i].0 == at {
            count += events[i].1;
            covering += events[i].2;
            i += 1;
        }
        if covering > 0
            && let Some(next) = events.get(i)
        {
            emit(&mut out, at, next.0, u64::try_from(count).unwrap_or(0));
        }
    }
    out
}

fn emit(out: &mut Vec<CoverageRange>, start: usize, end: usize, count: u64) {
    if end <= start {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.end == start
        && last.count == count
    {
        last.end = end;
        return;
    }
    out.push(CoverageRange { start, end, count });
}

/// The count at byte `offset`, if a range covers it.
pub(crate) fn count_at(ranges: &[CoverageRange], offset: usize) -> Option<u64> {
    let i = ranges.partition_point(|r| r.end <= offset);
    ranges.get(i).filter(|r| r.start <= offset).map(|r| r.count)
}

/// Line by line, the highest count of any non-blank character the ranges cover. A line with
/// no covered character, such as a blank line or one outside every range, is left out.
pub(crate) fn lines(source: &str, ranges: &[CoverageRange]) -> Vec<LineHits> {
    let mut out = Vec::new();
    let mut line = 1u32;
    let mut hits: Option<u64> = None;
    let mut next = 0;
    for (i, b) in source.bytes().enumerate() {
        if b == b'\n' {
            if let Some(hits) = hits.take() {
                out.push(LineHits { line, hits });
            }
            line += 1;
            continue;
        }
        if is_blank(b) {
            continue;
        }
        while next < ranges.len() && ranges[next].end <= i {
            next += 1;
        }
        if let Some(r) = ranges.get(next).filter(|r| r.start <= i) {
            hits = Some(hits.map_or(r.count, |h| h.max(r.count)));
        }
    }
    if let Some(hits) = hits {
        out.push(LineHits { line, hits });
    }
    out
}

pub(crate) fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c')
}

/// Converts the UTF-16 offsets the browser reports into byte offsets in a Rust string.
pub(crate) struct Utf16Offsets {
    /// For each UTF-16 offset, its byte offset; empty when the text is ASCII, where they agree.
    bytes: Vec<usize>,
    len: usize,
}

impl Utf16Offsets {
    pub(crate) fn new(text: &str) -> Self {
        if text.is_ascii() {
            return Self {
                bytes: Vec::new(),
                len: text.len(),
            };
        }
        let mut bytes = Vec::with_capacity(text.len() + 1);
        for (i, c) in text.char_indices() {
            for _ in 0..c.len_utf16() {
                bytes.push(i);
            }
        }
        bytes.push(text.len());
        Self {
            bytes,
            len: text.len(),
        }
    }

    /// The byte offset of UTF-16 offset `offset`, clamped to the end of the text.
    pub(crate) fn byte(&self, offset: usize) -> usize {
        if self.bytes.is_empty() {
            offset.min(self.len)
        } else {
            self.bytes.get(offset).copied().unwrap_or(self.len)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(start: usize, end: usize, count: u64) -> CoverageRange {
        CoverageRange { start, end, count }
    }

    #[test]
    fn the_innermost_range_decides() {
        // A script that ran once, a function in it that ran twice, and a block in that
        // function that never ran.
        let flat = flatten(vec![r(0, 100, 1), r(10, 50, 2), r(20, 30, 0)]);
        assert_eq!(
            flat,
            vec![
                r(0, 10, 1),
                r(10, 20, 2),
                r(20, 30, 0),
                r(30, 50, 2),
                r(50, 100, 1)
            ]
        );
    }

    #[test]
    fn siblings_and_gaps() {
        let flat = flatten(vec![r(30, 40, 0), r(0, 10, 3), r(10, 20, 3)]);
        assert_eq!(flat, vec![r(0, 20, 3), r(30, 40, 0)]);
    }

    #[test]
    fn a_range_overlapping_its_parent_is_cut() {
        let flat = flatten(vec![r(0, 10, 1), r(5, 15, 0)]);
        assert_eq!(flat, vec![r(0, 5, 1), r(5, 10, 0)]);
    }

    #[test]
    fn runs_add_up() {
        let a = [r(0, 10, 1), r(10, 20, 0)];
        let b = [r(5, 15, 2)];
        assert_eq!(
            sum([&a[..], &b[..]]),
            vec![r(0, 5, 1), r(5, 10, 3), r(10, 15, 2), r(15, 20, 0)]
        );
    }

    #[test]
    fn counts_at_offsets() {
        let flat = [r(0, 5, 1), r(8, 10, 0)];
        assert_eq!(count_at(&flat, 4), Some(1));
        assert_eq!(count_at(&flat, 5), None);
        assert_eq!(count_at(&flat, 9), Some(0));
        assert_eq!(count_at(&flat, 10), None);
    }

    #[test]
    fn lines_take_their_highest_count_and_skip_blanks() {
        let source = "a();\n\n  if (x) {\n    b();\n  }\n";
        // `if (x) {` ran, `b();` did not.
        let b_start = source.find("b()").unwrap();
        let flat = [
            r(0, b_start, 1),
            r(b_start, b_start + 4, 0),
            r(b_start + 4, source.len(), 1),
        ];
        assert_eq!(
            lines(source, &flat),
            vec![
                LineHits { line: 1, hits: 1 },
                LineHits { line: 3, hits: 1 },
                LineHits { line: 4, hits: 0 },
                LineHits { line: 5, hits: 1 },
            ]
        );
    }

    #[test]
    fn utf16_offsets_become_byte_offsets() {
        let text = "é😀x";
        let offsets = Utf16Offsets::new(text);
        assert_eq!(offsets.byte(0), 0);
        assert_eq!(offsets.byte(1), 2, "é is one UTF-16 unit, two bytes");
        assert_eq!(offsets.byte(3), 6, "😀 is two units, four bytes");
        assert_eq!(&text[offsets.byte(3)..], "x");
        assert_eq!(offsets.byte(99), text.len());
        assert_eq!(Utf16Offsets::new("abc").byte(2), 2);
    }
}
