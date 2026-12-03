//! Stateful live renderer for interactive editors.
//!
//! The live renderer still pre-lexes and expands the whole document, because
//! region boundaries and macro behavior are document-wide concerns. It avoids
//! the heavier repeated work by splitting the expanded source into top-level
//! chunks, caching parsed AST blocks for unchanged chunks, and re-emitting the
//! full block list so global output such as footnotes stays correct.

use crate::ast::Block;
use crate::block::{
    display_math_last_line, is_blockquote_marker, is_list_marker, leading_spaces,
    parse_body_blocks, starts_display_math,
};
use crate::emit::Emitter;
use crate::macros::expand_macros;
use crate::options::CompileOptions;
use crate::prelex::{pre_lex, CompileError};
use crate::wiki::LinkResolver;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveRenderStats {
    pub render_count: u64,
    pub source_bytes: usize,
    pub expanded_bytes: usize,
    pub chunks: usize,
    pub parsed_chunks: usize,
    pub reused_chunks: usize,
    pub cache_entries: usize,
    pub html_bytes: usize,
}

impl LiveRenderStats {
    fn as_json(self) -> String {
        format!(
            "{{\"renderCount\":{},\"sourceBytes\":{},\"expandedBytes\":{},\"chunks\":{},\"parsedChunks\":{},\"reusedChunks\":{},\"cacheEntries\":{},\"htmlBytes\":{}}}",
            self.render_count,
            self.source_bytes,
            self.expanded_bytes,
            self.chunks,
            self.parsed_chunks,
            self.reused_chunks,
            self.cache_entries,
            self.html_bytes
        )
    }
}

#[derive(Debug, Default)]
pub struct LiveCompilerInner {
    /// Parsed chunks. Link ranges in them refer to the chunk; nothing here
    /// reads them.
    cache: HashMap<String, Vec<Block>>,
    stats: LiveRenderStats,
    render_count: u64,
    options: CompileOptions,
}

impl LiveCompilerInner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stateful renderer that uses the safe emitter (no raw HTML, allowlisted
    /// link schemes, validated code-fence languages).
    pub fn new_safe() -> Self {
        Self::with_options(CompileOptions {
            safe: true,
            ..CompileOptions::default()
        })
    }

    pub fn with_options(options: CompileOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    pub fn render(&mut self, source: &str) -> Result<String, CompileError> {
        self.render_with(source, None)
    }

    /// Render with a resolver for internal links. Links are resolved on every
    /// render, so the resolver may change its answers.
    pub fn render_with(
        &mut self,
        source: &str,
        resolver: Option<&LinkResolver>,
    ) -> Result<String, CompileError> {
        let syntax = self.options.syntax();
        let spans = pre_lex(source)?;
        let (expanded, _adjusted_spans) = expand_macros(source, &spans);
        let (frontmatter, body) = split_frontmatter(&expanded)?;
        let chunks = split_live_chunks(body);

        let mut next_cache = HashMap::with_capacity(chunks.len());
        let mut blocks = Vec::new();
        let mut parsed_chunks = 0usize;
        let mut reused_chunks = 0usize;

        for chunk in chunks.iter() {
            let cached = self.cache.get(chunk).or_else(|| next_cache.get(chunk));
            let chunk_blocks = if let Some(cached_blocks) = cached {
                reused_chunks += 1;
                cached_blocks.clone()
            } else if let Ok(parsed) = parse_body_blocks(chunk, syntax) {
                parsed_chunks += 1;
                parsed
            } else {
                // Either the document is invalid, or a construct spans chunks.
                // The full parser decides, and its errors are source-mapped.
                blocks = crate::parse_document(source, syntax)?.1;
                parsed_chunks = chunks.len();
                reused_chunks = 0;
                break;
            };
            blocks.extend(chunk_blocks.iter().cloned());
            next_cache.insert(chunk.clone(), chunk_blocks);
        }

        let mut emitter = Emitter::new(self.options, resolver);
        let html = emitter.emit_html(&blocks, frontmatter.as_deref());

        self.cache = next_cache;
        self.render_count += 1;
        self.stats = LiveRenderStats {
            render_count: self.render_count,
            source_bytes: source.len(),
            expanded_bytes: expanded.len(),
            chunks: chunks.len(),
            parsed_chunks,
            reused_chunks,
            cache_entries: self.cache.len(),
            html_bytes: html.len(),
        };

        Ok(html)
    }

    pub fn stats(&self) -> LiveRenderStats {
        self.stats
    }

    pub fn stats_json(&self) -> String {
        self.stats.as_json()
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.stats = LiveRenderStats::default();
        self.render_count = 0;
    }
}

fn split_frontmatter(source: &str) -> Result<(Option<String>, &str), CompileError> {
    let lines: Vec<&str> = source.lines().collect();
    if lines.first().map(|line| line.trim()) != Some("---") {
        return Ok((None, source));
    }

    let mut i = 1usize;
    while i < lines.len() && lines[i].trim() != "---" {
        i += 1;
    }
    if i >= lines.len() {
        return Err(CompileError {
            message: "Unclosed frontmatter".into(),
            offset: 0,
        });
    }

    let frontmatter = lines[1..i].join("\n");
    let mut body_start = 0usize;
    for line in lines.iter().take(i + 1) {
        body_start += line.len();
        if body_start < source.len() {
            body_start += 1;
        }
    }

    Ok((Some(frontmatter), &source[body_start.min(source.len())..]))
}

fn split_live_chunks(source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut chunks = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        if lines[i].trim().is_empty() {
            i += 1;
            continue;
        }

        let start = i;
        let trimmed = lines[i].trim();
        let indent = leading_spaces(lines[i]);

        if trimmed.starts_with("```") {
            i = consume_code_fence(&lines, i, indent);
        } else if trimmed == ":::html" {
            i = consume_html_fence(&lines, i);
        } else if starts_display_math(trimmed) {
            i = display_math_last_line(&lines, i).map_or(lines.len(), |last| last + 1);
        } else if is_blockquote_marker(trimmed) {
            i = consume_blockquote(&lines, i);
        } else if is_heading(trimmed) {
            i += 1;
        } else if is_list_marker(lines[i].trim_start()) {
            i = consume_list(&lines, i, indent);
        } else {
            i = consume_paragraph(&lines, i);
        }

        chunks.push(lines[start..i].join("\n"));
    }

    chunks
}

fn consume_code_fence(lines: &[&str], start: usize, indent: usize) -> usize {
    let mut i = start + 1;
    while i < lines.len() {
        let line_indent = leading_spaces(lines[i]);
        if line_indent == indent && lines[i].trim_start().starts_with("```") {
            return i + 1;
        }
        i += 1;
    }
    lines.len()
}

fn consume_html_fence(lines: &[&str], start: usize) -> usize {
    let mut i = start + 1;
    while i < lines.len() {
        if lines[i].trim() == ":::" {
            return i + 1;
        }
        i += 1;
    }
    lines.len()
}

fn consume_blockquote(lines: &[&str], start: usize) -> usize {
    let mut i = start;
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if lines[i].trim().is_empty() || !is_blockquote_marker(trimmed) {
            break;
        }
        i += 1;
    }
    i
}

fn consume_list(lines: &[&str], start: usize, base_indent: usize) -> usize {
    let mut i = start + 1;
    while i < lines.len() {
        if lines[i].trim().is_empty() {
            break;
        }
        let indent = leading_spaces(lines[i]);
        if indent < base_indent {
            break;
        }
        if indent == base_indent && !is_list_marker(lines[i].trim_start()) {
            break;
        }
        i += 1;
    }
    i
}

fn consume_paragraph(lines: &[&str], start: usize) -> usize {
    let mut i = start + 1;
    while i < lines.len() && !lines[i].trim().is_empty() {
        i += 1;
    }
    i
}

fn is_heading(trimmed: &str) -> bool {
    trimmed.starts_with('#')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile_inner;

    #[test]
    fn live_render_matches_full_compile() {
        let source = r#"---
title: Live
---

#[1] Title

This is **bold** with a footnote^[Source: [doc](https://example.com/doc)].

- first
- second
    =[1] nested

$$
x^2 + y^2 = z^2
$$
"#;
        let expected = compile_inner(source).expect("full compile");
        let mut compiler = LiveCompilerInner::new();
        let actual = compiler.render(source).expect("live render");
        assert_eq!(actual, expected);
    }

    #[test]
    fn live_render_reuses_unchanged_chunks() {
        let source = "#[1] One\n\nFirst paragraph.\n\nSecond paragraph.";
        let edited = "#[1] One\n\nFirst paragraph changed.\n\nSecond paragraph.";
        let mut compiler = LiveCompilerInner::new();
        compiler.render(source).expect("first render");
        compiler.render(edited).expect("second render");
        let stats = compiler.stats();
        assert_eq!(stats.chunks, 3);
        assert_eq!(stats.parsed_chunks, 1);
        assert_eq!(stats.reused_chunks, 2);
    }

    #[test]
    fn live_diagnostics_match_full_compile_after_frontmatter_and_macros() {
        let source = concat!(
            "---\ntitle: Unicode\n---\n\n",
            "First paragraph \\n then prose.\n\n",
            "| A | B |\n| --- | --- |\n|🙂| ^ |\n",
        );
        let expected = crate::lint_source(source);
        let mut compiler = LiveCompilerInner::new();
        let error = compiler.render(source).expect_err("table merge must fail");
        let diagnostic = crate::diagnose_compile_error(source, &error);
        assert_eq!(expected, vec![diagnostic.clone()]);
        assert_eq!(diagnostic.line_text, "|🙂| ^ |");
    }

    #[test]
    fn live_render_matches_full_compile_for_bracket_math() {
        let source = concat!(
            "Inline \\(x + y\\).\n\n",
            "\\[a^2 + b^2 = c^2\\] followed by prose.\n\n",
            "\\[\nD_{KL}(P \\| Q)\n\\]\n\n",
            "Trailing paragraph.",
        );
        let expected = compile_inner(source).expect("full compile");
        let mut compiler = LiveCompilerInner::new();
        let actual = compiler.render(source).expect("live render");

        assert_eq!(actual, expected);
        assert!(actual.contains("math-inline"));
        assert_eq!(actual.matches("math-display").count(), 2);
        assert!(actual.contains("Trailing paragraph."));
    }

    #[test]
    fn live_render_matches_full_compile_for_inferred_ordered_lists() {
        let source = "1. first\n2. second\n= third\n\nTrailing paragraph.";
        let expected = compile_inner(source).expect("full compile");
        let mut compiler = LiveCompilerInner::new();
        let actual = compiler.render(source).expect("live render");

        assert_eq!(actual, expected);
        assert!(actual.contains("<span class=\"kml-list-marker\">3.</span>"));
        assert!(actual.contains("Trailing paragraph."));
    }

    #[test]
    fn live_render_matches_full_compile_when_constructs_span_chunks() {
        for source in [
            "one\n\n---\n\ntwo",
            "text\n```\na\n\nb\n```\nafter",
            "$$x +\ny$$\n\n$$\nz\n$$\n\nafter",
            "| H |\n| --- |\n| $|x|$ |\n\n$f$ $g$\n$$h$$",
        ] {
            let expected = compile_inner(source).expect("full compile");
            let mut compiler = LiveCompilerInner::new();
            assert_eq!(compiler.render(source).expect("live render"), expected);
            assert_eq!(compiler.render(source).expect("cached render"), expected);
        }
    }
}
