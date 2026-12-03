//! Pre-lexer: single forward scan to identify math/code region boundaries.
//! Code delimiters take priority over math. No nesting.
//! All span positions are byte offsets.
//!
//! `match_region` is the only code that decides where a region ends. The
//! inline, table and display-math parsers all call it, so they always agree.

use crate::escape::{find_unescaped_sequence, is_escaped_at};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanKind {
    Normal,
    MathInline,
    MathDisplay,
    CodeInline,
    CodeDisplay,
}

#[derive(Debug, Clone, Copy)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: SpanKind,
}

#[derive(Debug)]
pub struct CompileError {
    pub message: String,
    pub offset: usize,
}

impl CompileError {
    pub(crate) fn new(message: impl Into<String>, offset: usize) -> Self {
        Self {
            message: message.into(),
            offset,
        }
    }

    /// Re-express the offset in an enclosing text.
    pub(crate) fn map_offset(mut self, map: impl FnOnce(usize) -> usize) -> Self {
        self.offset = map(self.offset);
        self
    }
}

/// A closed math or code region. Nothing inside it is markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Region {
    pub kind: SpanKind,
    pub content: Range<usize>,
    pub end: usize,
}

/// `(kind, name, open, close)`, longest opening delimiter first.
const DELIMITERS: [(SpanKind, &str, &str, &str); 7] = [
    (SpanKind::CodeDisplay, "code fence", "```", "```"),
    (SpanKind::CodeInline, "inline code", "``", "``"),
    (SpanKind::CodeInline, "inline code", "`", "`"),
    (SpanKind::MathDisplay, "display math", "$$", "$$"),
    (SpanKind::MathInline, "inline math", "$", "$"),
    (SpanKind::MathDisplay, "display math", "\\[", "\\]"),
    (SpanKind::MathInline, "inline math", "\\(", "\\)"),
];

/// Match the region that opens at byte `at`. `Ok(None)` means nothing opens
/// there; an opening delimiter that never closes is an error at `at`.
pub(crate) fn match_region(text: &str, at: usize) -> Result<Option<Region>, CompileError> {
    let rest = &text[at..];
    if !rest.starts_with(['`', '$', '\\']) || is_escaped_at(text, at) {
        return Ok(None);
    }
    let Some(&(kind, name, open, close)) = DELIMITERS
        .iter()
        .find(|(_, _, open, _)| rest.starts_with(open))
    else {
        return Ok(None);
    };

    let start = at + open.len();
    // Inline math is line-scoped, so a missing delimiter is reported where it
    // is missing instead of pairing with a later `$` far down the document.
    let line_end = match kind {
        SpanKind::MathInline => text[start..].find('\n').map(|index| start + index),
        _ => None,
    };
    let close_at = match kind {
        SpanKind::CodeInline => find_backtick_run(text, start, close.len()),
        _ => find_unescaped_sequence(&text[..line_end.unwrap_or(text.len())], start, close),
    };
    match close_at {
        Some(close_at) => Ok(Some(Region {
            kind,
            content: start..close_at,
            end: close_at + close.len(),
        })),
        None => {
            let boundary = match line_end {
                Some(_) => " before the end of the line",
                None => "",
            };
            Err(CompileError::new(
                format!("Unclosed {name} delimiter `{open}`{boundary}; expected closing `{close}`"),
                at,
            ))
        }
    }
}

/// Inline code closes at a run of exactly as many backticks as opened it, so
/// shorter and longer runs can appear in the code.
fn find_backtick_run(text: &str, from: usize, len: usize) -> Option<usize> {
    let mut at = from;
    while let Some(index) = text[at..].find('`') {
        let start = at + index;
        if is_escaped_at(text, start) {
            at = start + 1;
            continue;
        }
        let run = text[start..].bytes().take_while(|b| *b == b'`').count();
        if run == len {
            return Some(start);
        }
        at = start + run;
    }
    None
}

pub fn pre_lex(source: &str) -> Result<Vec<Span>, CompileError> {
    let mut spans = Vec::new();
    let mut normal_start = 0;
    let mut at = 0;
    let push_normal = |spans: &mut Vec<Span>, start: usize, end: usize| {
        if start < end {
            spans.push(Span {
                start,
                end,
                kind: SpanKind::Normal,
            });
        }
    };

    while let Some(c) = source[at..].chars().next() {
        let Some(region) = match_region(source, at)? else {
            at += c.len_utf8();
            continue;
        };
        push_normal(&mut spans, normal_start, at);
        spans.push(Span {
            start: at,
            end: region.end,
            kind: region.kind,
        });
        at = region.end;
        normal_start = at;
    }
    push_normal(&mut spans, normal_start, source.len());
    Ok(spans)
}
