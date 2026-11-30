//! Finding a stylesheet's style rules. The browser reports only the rules that applied, so
//! the ones that did not are found in the text.

use super::ranges::is_blank;

/// At-rules whose blocks hold rules; any other at-rule's block, such as `@font-face` or
/// `@keyframes`, holds no style rules.
const GROUPS: &[&str] = &[
    "media",
    "supports",
    "layer",
    "container",
    "scope",
    "document",
    "-moz-document",
    "starting-style",
];

enum Block {
    /// A style rule, by its index in the output.
    Rule(usize),
    /// A block that holds rules.
    Group,
    /// A block with no style rules in it.
    Opaque,
}

/// Each style rule's extent as byte offsets, from the start of its selector to just past its
/// closing brace, as the browser reports a rule. Nested rules are included, inside the rule
/// that holds them.
pub(crate) fn style_rules(css: &str) -> Vec<(usize, usize)> {
    let b = css.as_bytes();
    let mut rules: Vec<(usize, Option<usize>)> = Vec::new();
    let mut stack: Vec<Block> = Vec::new();
    // Where the text before the next `{`, `;` or `}` starts: a selector, an at-rule's prelude
    // or a declaration.
    let mut prelude: Option<usize> = None;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = css[i + 2..]
                    .find("*/")
                    .map_or(b.len(), |end| i + 2 + end + 2);
                continue;
            }
            quote @ (b'"' | b'\'') => {
                prelude.get_or_insert(i);
                i += 1;
                while i < b.len() && b[i] != quote && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'\\' => {
                prelude.get_or_insert(i);
                i += 1;
            }
            b'{' => {
                let start = prelude.take().unwrap_or(i);
                let block = if matches!(stack.last(), Some(Block::Opaque)) {
                    Block::Opaque
                } else if b[start] == b'@' {
                    let name: String = css[start + 1..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '-')
                        .collect();
                    if GROUPS.contains(&name.to_ascii_lowercase().as_str()) {
                        Block::Group
                    } else {
                        Block::Opaque
                    }
                } else {
                    rules.push((start, None));
                    Block::Rule(rules.len() - 1)
                };
                stack.push(block);
            }
            b'}' => {
                prelude = None;
                if let Some(Block::Rule(k)) = stack.pop() {
                    rules[k].1 = Some(i + 1);
                }
            }
            b';' => prelude = None,
            c if is_blank(c) => {}
            _ => {
                prelude.get_or_insert(i);
            }
        }
        i += 1;
    }
    rules
        .into_iter()
        .map(|(start, end)| (start, end.unwrap_or(b.len())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(css: &str) -> Vec<&str> {
        style_rules(css)
            .into_iter()
            .map(|(s, e)| &css[s..e])
            .collect()
    }

    #[test]
    fn finds_rules_at_the_top_and_in_groups() {
        let css = "/* a { } */\nh1 { color: red; }\n@media (min-width: 1px) {\n  .a, .b { margin: 0 }\n}\n@import url(x.css);\np{}";
        assert_eq!(
            texts(css),
            ["h1 { color: red; }", ".a, .b { margin: 0 }", "p{}"]
        );
    }

    #[test]
    fn skips_blocks_without_style_rules() {
        let css = "@font-face { font-family: X; src: url(x.woff) }\n\
                   @keyframes spin { from { opacity: 0 } to { opacity: 1 } }\n\
                   .spin { animation: spin 1s }";
        assert_eq!(texts(css), [".spin { animation: spin 1s }"]);
    }

    #[test]
    fn strings_and_escapes_do_not_open_blocks() {
        let css = "a[title=\"{\"]::after { content: '}' }\n.x\\{ { color: red }";
        assert_eq!(
            texts(css),
            [
                "a[title=\"{\"]::after { content: '}' }",
                ".x\\{ { color: red }"
            ]
        );
    }

    #[test]
    fn nested_rules_sit_inside_their_parent() {
        let css = ".card { color: red; &:hover { color: blue } .title { margin: 0 } }";
        assert_eq!(
            texts(css),
            [css, "&:hover { color: blue }", ".title { margin: 0 }"]
        );
    }

    #[test]
    fn an_unclosed_rule_runs_to_the_end() {
        assert_eq!(texts("a { color: red"), ["a { color: red"]);
    }
}
