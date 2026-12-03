//! Inline parser: left-to-right over paragraph/heading text.
//! Bold, italic, mark, code, links, inline math, footnote, sup, sub. Suppression inside code/math.
//! Error offsets are byte offsets into the parsed text; callers map them to the source.

use crate::ast::{visit_inline_links, Inline};
use crate::escape::{find_unescaped_sequence, is_escaped_at};
use crate::options::Syntax;
use crate::prelex::{match_region, CompileError, Region, SpanKind};
use crate::wiki::{unescape, WikiLink};

pub fn parse_inline(text: &str, syntax: Syntax) -> Result<Vec<Inline>, CompileError> {
    let mut out = InlineBuilder::default();
    let mut at = 0;

    // Escapes are consumed with the character they escape, so every delimiter
    // seen at `at` is active.
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];

        if rest.starts_with("<br>") {
            out.push(Inline::LineBreak);
            at += "<br>".len();
            continue;
        }
        // `\[` outside a paragraph is an escaped bracket: display math is
        // split out of paragraph text before it gets here.
        if !rest.starts_with("\\[") {
            if let Some(region) = match_region(text, at)? {
                out.push(region_inline(text, at, &region)?);
                at = region.end;
                continue;
            }
        }
        if let Some(escaped) = rest.strip_prefix('\\').and_then(|s| s.chars().next()) {
            let is_embed = syntax.wiki_links && rest.starts_with("\\![[");
            if is_escapable_inline_char(escaped) || is_embed {
                out.push_char(escaped);
                at += 1 + escaped.len_utf8();
                continue;
            }
        }
        if c == '*' {
            let run = rest.bytes().take_while(|b| *b == b'*').count();
            out.push_emphasis_run(at, run)?;
            at += run;
            continue;
        }
        if c == '=' {
            // Only `==` marks text, so `===` and rules of `=` stay literal.
            let run = rest.bytes().take_while(|b| *b == b'=').count();
            if run != 2 || !out.push_mark(text, at) {
                out.push_str(&rest[..run]);
            }
            at += run;
            continue;
        }
        if rest.starts_with("^[") {
            if let Some((note, href, end)) = parse_footnote(text, at) {
                let note = parse_nested(note, at + 2, syntax);
                out.push(Inline::Footnote { note, href });
                at = end;
                continue;
            }
        }
        if syntax.wiki_links {
            if let Some(link) = WikiLink::match_at(text, at) {
                let range = link.range.clone();
                at = range.end;
                if WikiLink::is_embed_at(text, range.start) {
                    out.push_str(&unescape(&text[range]));
                } else {
                    out.push(Inline::WikiLink { link });
                }
                continue;
            }
        }
        if c == '[' {
            if let Some((text, href, end)) = parse_link(text, at) {
                out.push(Inline::Link { text, href });
                at = end;
                continue;
            }
        }
        if rest.starts_with("^{") || rest.starts_with("_{") {
            let close = balanced_close(text, at + 2, b'{', b'}')
                .ok_or_else(|| CompileError::new(format!("Unclosed {}", &rest[..2]), at))?;
            let content = text[at + 2..close].to_string();
            out.push(if c == '^' {
                Inline::Superscript { content }
            } else {
                Inline::Subscript { content }
            });
            at = close + 1;
            continue;
        }
        out.push_char(c);
        at += c.len_utf8();
    }

    out.finish()
}

/// Parse text that starts at byte `start` of its surroundings and falls back to
/// literal text instead of failing.
pub fn parse_nested(text: &str, start: usize, syntax: Syntax) -> Vec<Inline> {
    let mut inlines = parse_inline(text, syntax).unwrap_or_else(|_| {
        vec![Inline::Text {
            content: text.to_string(),
        }]
    });
    map_link_ranges(&mut inlines, |at| start + at);
    inlines
}

/// Re-express the range of every internal link in an enclosing text.
pub fn map_link_ranges(inlines: &mut [Inline], map: impl Fn(usize) -> usize) {
    visit_inline_links(inlines, &mut |link| link.map_range(&map));
}

fn region_inline(text: &str, at: usize, region: &Region) -> Result<Inline, CompileError> {
    let content = &text[region.content.clone()];
    match region.kind {
        SpanKind::MathDisplay => Err(CompileError::new(
            "Display math cannot be used here; use inline math `$...$`",
            at,
        )),
        SpanKind::MathInline => Ok(Inline::InlineMath {
            content: content.trim().to_string(),
        }),
        _ => Ok(Inline::Code {
            content: code_content(content, region.content.start - at),
        }),
    }
}

/// Code is verbatim, with two exceptions that let it hold backticks. Single
/// backticks read `` \` `` as a backtick. Longer delimiters drop one padding
/// space per side, which separates a leading or trailing backtick from them.
fn code_content(raw: &str, delimiter_len: usize) -> String {
    if delimiter_len == 1 {
        return raw.replace("\\`", "`");
    }
    raw.strip_prefix(' ')
        .and_then(|s| s.strip_suffix(' '))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(raw)
        .to_string()
}

fn is_escapable_inline_char(c: char) -> bool {
    matches!(
        c,
        '\\' | '$'
            | '*'
            | '='
            | '`'
            | '['
            | ']'
            | '^'
            | '_'
            | '{'
            | '}'
            | '('
            | ')'
            | '<'
            | '>'
            | '|'
            | '.'
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Emphasis {
    Italic,
    Bold,
    Mark,
}

impl Emphasis {
    fn delimiter(self) -> &'static str {
        match self {
            Emphasis::Italic => "*",
            Emphasis::Bold => "**",
            Emphasis::Mark => "==",
        }
    }
}

#[derive(Debug)]
struct OpenEmphasis {
    kind: Emphasis,
    start: usize,
    /// Nodes that precede this emphasis at its own level.
    outer: Vec<Inline>,
}

impl OpenEmphasis {
    fn unclosed(&self) -> CompileError {
        CompileError::new(format!("Unclosed {}", self.kind.delimiter()), self.start)
    }
}

#[derive(Debug, Default)]
struct InlineBuilder {
    /// Nodes at the innermost open level.
    nodes: Vec<Inline>,
    /// Open emphasis, outermost first; at most one of each kind.
    open: Vec<OpenEmphasis>,
}

impl InlineBuilder {
    fn push(&mut self, node: Inline) {
        self.nodes.push(node);
    }

    fn push_char(&mut self, c: char) {
        if let Some(Inline::Text { content }) = self.nodes.last_mut() {
            content.push(c);
        } else {
            self.push(Inline::Text { content: c.into() });
        }
    }

    fn push_str(&mut self, text: &str) {
        text.chars().for_each(|c| self.push_char(c));
    }

    /// Consume the `==` at byte `at`, or return `false` if it is literal. A
    /// mark starts and ends at its text, so a spaced `a == b` is not one.
    ///
    /// `==` is also ordinary text, so unlike `*` it never fails: one that has no
    /// partner at its own level is literal.
    fn push_mark(&mut self, text: &str, at: usize) -> bool {
        let is_text = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace());
        if !self.is_open(Emphasis::Mark) {
            let opens = is_text(text[at + 2..].chars().next());
            if opens {
                self.open_emphasis(Emphasis::Mark, at);
            }
            return opens;
        }
        let closes =
            self.innermost() == Some(Emphasis::Mark) && is_text(text[..at].chars().next_back());
        if closes {
            self.close_innermost();
        }
        closes
    }

    /// Turn the innermost emphasis, a mark with no end, back into text.
    fn unmark(&mut self) {
        let Some(mark) = self.open.pop() else { return };
        let children = std::mem::replace(&mut self.nodes, mark.outer);
        self.push_str(mark.kind.delimiter());
        for child in children {
            match child {
                Inline::Text { content } => self.push_str(&content),
                child => self.push(child),
            }
        }
    }

    /// Consume a run of `*`. Closing the innermost open emphasis comes first,
    /// then whatever is left opens new emphasis, bold before italic.
    fn push_emphasis_run(&mut self, start: usize, len: usize) -> Result<(), CompileError> {
        let end = start + len;
        let mut at = start;
        while at < end {
            let left = end - at;
            let innermost = self.open.iter().map(|open| open.kind);
            let kind = match innermost.rev().find(|kind| *kind != Emphasis::Mark) {
                // An even run is whole `**` delimiters, so it cannot end in `*`.
                Some(Emphasis::Italic) if left % 2 == 1 => Emphasis::Italic,
                _ if left >= 2 => Emphasis::Bold,
                _ => Emphasis::Italic,
            };
            self.toggle_emphasis(kind, at)?;
            at += kind.delimiter().len();
        }
        Ok(())
    }

    /// Open or close bold or italic.
    fn toggle_emphasis(&mut self, kind: Emphasis, at: usize) -> Result<(), CompileError> {
        if !self.is_open(kind) {
            self.open_emphasis(kind, at);
            return Ok(());
        }
        if self.innermost() == Some(Emphasis::Mark) {
            self.unmark();
        }
        if let [.., below, top] = self.open.as_mut_slice() {
            if top.kind != kind {
                // `***` opens bold and italic together, so either may close
                // first. Any other crossing leaves the inner one unclosed.
                if below.kind != kind || top.start != below.start + kind.delimiter().len() {
                    return Err(top.unclosed());
                }
                std::mem::swap(&mut below.kind, &mut top.kind);
                top.start = below.start + below.kind.delimiter().len();
            }
        }
        self.close_innermost();
        Ok(())
    }

    fn is_open(&self, kind: Emphasis) -> bool {
        self.open.iter().any(|open| open.kind == kind)
    }

    fn innermost(&self) -> Option<Emphasis> {
        self.open.last().map(|open| open.kind)
    }

    fn open_emphasis(&mut self, kind: Emphasis, start: usize) {
        self.open.push(OpenEmphasis {
            kind,
            start,
            outer: std::mem::take(&mut self.nodes),
        });
    }

    fn close_innermost(&mut self) {
        let Some(open) = self.open.pop() else { return };
        let children = std::mem::replace(&mut self.nodes, open.outer);
        self.push(match open.kind {
            Emphasis::Italic => Inline::Italic { children },
            Emphasis::Bold => Inline::Bold { children },
            Emphasis::Mark => Inline::Mark { children },
        });
    }

    fn finish(mut self) -> Result<Vec<Inline>, CompileError> {
        if let Some(open) = self.open.iter().find(|open| open.kind != Emphasis::Mark) {
            return Err(open.unclosed());
        }
        while !self.open.is_empty() {
            self.unmark();
        }
        Ok(self.nodes)
    }
}

/// Byte index of the unescaped `close` that balances an `open` just before `from`.
fn balanced_close(text: &str, from: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 1usize;
    for (index, byte) in text.bytes().enumerate().skip(from) {
        if (byte != open && byte != close) || is_escaped_at(text, index) {
            continue;
        }
        if byte == open {
            depth += 1;
            continue;
        }
        depth -= 1;
        if depth == 0 {
            return Some(index);
        }
    }
    None
}

/// The `(url)` that opens at byte `at`, with the byte offset just after it.
fn parse_url(text: &str, at: usize) -> Option<(String, usize)> {
    if !text[at..].starts_with('(') {
        return None;
    }
    let close = balanced_close(text, at + 1, b'(', b')')?;
    Some((text[at + 1..close].to_string(), close + 1))
}

/// Parse `[text](url)` at byte `at`: its text, href and end offset.
fn parse_link(text: &str, at: usize) -> Option<(String, String, usize)> {
    let close = find_unescaped_sequence(text, at + 1, "]")?;
    let (href, end) = parse_url(text, close + 1)?;
    Some((text[at + 1..close].to_string(), href, end))
}

/// Parse `^[note](url)` or `^[note]` at byte `at`: its note, href and end offset.
fn parse_footnote(text: &str, at: usize) -> Option<(&str, String, usize)> {
    // Brackets balance so the note can itself contain links.
    let close = balanced_close(text, at + 2, b'[', b']')?;
    let note = &text[at + 2..close];
    let (href, end) = if text[close + 1..].starts_with('(') {
        parse_url(text, close + 1)?
    } else {
        let href = first_link_url(note).unwrap_or_default();
        (href, close + 1)
    };
    Some((note, href, end))
}

fn first_link_url(note: &str) -> Option<String> {
    let close = note
        .find('[')
        .and_then(|open| note[open..].find(']').map(|index| open + index))?;
    parse_url(note, close + 1).map(|(href, _)| href)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_footnote_nested_link() {
        let text = "A claim^[Source: [doc](https://example.com/doc)].";
        let (note, href, end) = parse_footnote(text, 7).expect("parse_footnote should succeed");
        assert_eq!(
            note, "Source: [doc](https://example.com/doc)",
            "note should contain nested link"
        );
        assert_eq!(
            href, "https://example.com/doc",
            "href extracted from link in note"
        );
        assert_eq!(&text[end..], ".");
    }
}
