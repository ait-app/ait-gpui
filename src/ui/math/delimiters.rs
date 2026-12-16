//! Map TeX delimiters to the Markdown parser's math nodes without changing
//! code, destinations or unpaired dollar signs in prose.
use markdown::mdast::Node;
use regex::Regex;
use std::{borrow::Cow, ops::Range, sync::LazyLock};

fn skip_ranges(root: &Node) -> Vec<Range<usize>> {
    let mut ranges = vec![];
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if matches!(
            node,
            Node::InlineCode(_)
                | Node::Code(_)
                | Node::Link(_)
                | Node::Image(_)
                | Node::Definition(_)
        ) {
            if let Some(pos) = node.position() {
                ranges.push(pos.start.offset..pos.end.offset);
            }
        } else if let Some(children) = node.children() {
            stack.extend(children.iter().rev());
        }
    }
    ranges
}

fn dollar_word(ch: Option<char>) -> bool {
    ch.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

struct Span {
    start: usize,
    end: usize,
    delim: usize,
    display: bool,
    complete: bool,
}

pub(in crate::ui) fn normalize(source: &str) -> Cow<'_, str> {
    if source.len() > 256 * 1024
        || !source.contains('$') && !source.contains(r"\(") && !source.contains(r"\[")
    {
        return Cow::Borrowed(source);
    }
    static DELIMITERS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\[\\$()\[\]]|\$+|\r?\n[ \t]*\r?\n").unwrap());
    let ignored = if source.contains(['\u{60}', '~', '<', '\t'])
        || source.contains("](")
        || source.contains("]:")
        || source.contains("    ")
    {
        markdown::to_mdast(source, &markdown::ParseOptions::gfm())
            .ok()
            .as_ref()
            .map(skip_ranges)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut next = 0;
    let mut spans: Vec<Span> = Vec::new();
    let mut tex = None;
    let mut dollars: Option<usize> = None;
    for marker in DELIMITERS.find_iter(source) {
        let start = marker.start();
        let end = marker.end();
        while next < ignored.len() && ignored[next].end <= start {
            next += 1;
            tex = None;
            dollars = None;
        }
        if ignored.get(next).is_some_and(|v| v.contains(&start)) {
            continue;
        }
        match marker.as_str() {
            r"\\" | r"\$" => {}
            r"\(" | r"\[" => tex = Some((start, marker.as_str() == r"\[")),
            r"\)" | r"\]" => {
                if let Some((open, display)) = tex.take()
                    && display == (marker.as_str() == r"\]")
                    && !source[open + 2..start].trim().is_empty()
                {
                    spans.push(Span {
                        start: open,
                        end,
                        delim: 2,
                        display,
                        complete: true,
                    });
                }
            }
            "$" | "$$" => {
                tex = None;
                let size = end - start;
                if let Some(ix) = dollars
                    && spans[ix].delim == size
                    && !dollar_word(source[end..].chars().next())
                    && !source[spans[ix].end..start].trim().is_empty()
                {
                    spans.truncate(ix + 1);
                    spans[ix].complete = true;
                    spans[ix].end = end;
                    dollars = None;
                } else {
                    if !dollar_word(source[..start].chars().next_back()) {
                        dollars = Some(spans.len());
                    }
                    spans.push(Span {
                        start,
                        end,
                        delim: size,
                        display: size == 2,
                        complete: false,
                    });
                }
            }
            _ => {
                tex = None;
                dollars = None;
            }
        }
    }
    if spans.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len());
    let mut prev = 0;
    for part in spans {
        out.push_str(&source[prev..part.start]);
        if part.complete {
            let math = &source[part.start + part.delim..part.end - part.delim];
            let delim = if part.display { "$$" } else { "$" };
            let block = part.display
                && source[..part.start]
                    .rsplit('\n')
                    .next()
                    .is_none_or(|s| s.trim().is_empty())
                && source[part.end..]
                    .split('\n')
                    .next()
                    .is_none_or(|s| s.trim().is_empty());
            out.push_str(delim);
            if block {
                out.push('\n');
                out.push_str(math.trim());
                out.push('\n');
            } else {
                out.push_str(math);
            }
            out.push_str(delim);
        } else {
            for _ in 0..part.delim {
                out.push_str(r"\$");
            }
        }
        prev = part.end;
    }
    out.push_str(&source[prev..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prose_links_code_and_currency_are_literal() {
        let text = "Cost $5 to $10. $PATH and \\(x_i\\), $a^2$.\n\n\u{60}\\(code\\) $x$\u{60} [doc](path/$x)\n\n~~~text\n\\[literal\\]\n~~~";
        assert_eq!(
            normalize(text),
            "Cost \\$5 to \\$10. \\$PATH and $x_i$, $a^2$.\n\n\u{60}\\(code\\) $x$\u{60} [doc](path/$x)\n\n~~~text\n\\[literal\\]\n~~~"
        );
        assert_eq!(normalize(r"\\(abc\\) and \$x"), r"\\(abc\\) and \$x");
    }
    #[test]
    fn keep_source_on_unclosed_pairs_and_display_complete_blocks() {
        assert_eq!(normalize(r"\[x^2\]"), "$$\nx^2\n$$");
        assert_eq!(normalize("$$x^2$$"), "$$\nx^2\n$$");
        assert_eq!(normalize("$$\nx^2\n$$"), "$$\nx^2\n$$");
        assert_eq!(normalize("$ x\n\n$z$"), "\\$ x\n\n$z$");
        assert_eq!(normalize("$$\nunfinished"), "\\$\\$\nunfinished");
        assert_eq!(normalize("式$y$です"), "式$y$です");
        assert_eq!(
            normalize(r"Use $PATH then \(0<i>1\)"),
            r"Use \$PATH then $0<i>1$"
        );
    }
}
