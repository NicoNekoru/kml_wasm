//! Kernel ML (KML) parser (see `spec/*.md`). Compiles source to HTML.
//! Pipeline: pre_lex -> expand_macros -> parse_blocks -> emit_html.

mod ast;
mod block;
mod emit;
mod escape;
mod inline;
mod json;
mod live;
mod macros;
mod options;
mod prelex;
mod wasm;
mod wiki;
#[cfg(test)]
mod wiki_tests;

use ast::Block;
use block::parse_blocks;
use emit::Emitter;
pub use json::{json_optional_string, json_string};
pub use live::{LiveCompilerInner, LiveRenderStats};
use macros::{expand_macros, original_source_offset};
pub use options::CompileOptions;
use options::Syntax;
use prelex::pre_lex;
pub use prelex::CompileError;
pub use wasm::{compile, compile_safe, LiveCompiler};
pub use wiki::{LinkResolver, ResolvedLink, WikiLink};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDiagnostic {
    pub message: String,
    pub help: Option<String>,
    pub offset: usize,
    pub line: usize,
    pub column: usize,
    pub line_text: String,
}

impl SourceDiagnostic {
    pub fn from_compile_error(source: &str, error: &CompileError) -> Self {
        let mut offset = error.offset.min(source.len());
        // Diagnostics are public and must remain safe even if a caller passes
        // an offset into the middle of a UTF-8 character.
        while !source.is_char_boundary(offset) {
            offset -= 1;
        }
        let before = &source[..offset];
        let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let line_start = before.rfind('\n').map(|index| index + 1).unwrap_or(0);
        let column = source[line_start..offset].chars().count() + 1;
        let line_text = source[line_start..]
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        let help = if error.message.contains("inline math delimiter `$`") {
            Some(
                "Close inline math on the same line. If the opening dollar sign is literal, write `\\$`."
                    .to_string(),
            )
        } else if error.message.contains("inline math delimiter `\\(`") {
            Some("Close inline math with `\\)` on the same line.".to_string())
        } else if error.message.contains("display math delimiter") {
            Some("Add the matching display-math delimiter after the equation.".to_string())
        } else if error.message.contains("code fence delimiter")
            || error.message == "Unclosed code block"
        {
            Some("Add a closing triple-backtick fence at the same indentation.".to_string())
        } else if error.message.contains("inline code delimiter") {
            Some(
                "Add a matching backtick delimiter before the end of the inline code span."
                    .to_string(),
            )
        } else if let Some(delimiter) = error.message.strip_prefix("Unclosed *") {
            Some(format!(
                "Add the matching `*{delimiter}`, or write `\\*` for a literal asterisk."
            ))
        } else if error.message.starts_with("Table row has") {
            Some(
                "A `|` separates cells unless it is inside code or math. Write `\\|` for a literal pipe and `\\$` for a literal dollar sign."
                    .to_string(),
            )
        } else {
            None
        };
        Self {
            message: error.message.clone(),
            help,
            offset,
            line,
            column,
            line_text,
        }
    }

    pub fn render(&self, path: Option<&str>) -> String {
        let location = path
            .map(|path| format!("{path}:{}:{}", self.line, self.column))
            .unwrap_or_else(|| format!("line {}, column {}", self.line, self.column));
        let line_number = self.line.to_string();
        let gutter_width = line_number.len();
        let caret_padding: String = self
            .line_text
            .chars()
            .take(self.column.saturating_sub(1))
            .map(|character| if character == '\t' { '\t' } else { ' ' })
            .collect();
        let mut rendered = format!(
            "{location}: error: {}\n{line_number} | {}\n{:gutter_width$} | {caret_padding}^",
            self.message, self.line_text, "",
        );
        if let Some(help) = &self.help {
            rendered.push_str("\nhelp: ");
            rendered.push_str(help);
        }
        rendered
    }
}

pub fn diagnose_compile_error(source: &str, error: &CompileError) -> SourceDiagnostic {
    SourceDiagnostic::from_compile_error(source, error)
}

pub fn lint_source(source: &str) -> Vec<SourceDiagnostic> {
    lint_with(source, CompileOptions::default())
}

pub fn lint_with(source: &str, options: CompileOptions) -> Vec<SourceDiagnostic> {
    match parse_document(source, options.syntax()) {
        Ok(_) => Vec::new(),
        Err(error) => vec![diagnose_compile_error(source, &error)],
    }
}

pub fn format_compile_error(source: &str, error: &CompileError, path: Option<&str>) -> String {
    diagnose_compile_error(source, error).render(path)
}

/// Compile KML source to HTML (body snippet). Used by tests, the compile_kml binary, and callers that need Result rather than JsValue.
pub fn compile_inner(source: &str) -> Result<String, CompileError> {
    compile_with(source, CompileOptions::default(), None)
}

/// Like [`compile_inner`] but strips raw `:::html` blocks, allowlists link URL
/// schemes, and validates code-fence language identifiers. Use when rendering
/// KML from untrusted sources.
pub fn compile_inner_safe(source: &str) -> Result<String, CompileError> {
    let options = CompileOptions {
        safe: true,
        ..CompileOptions::default()
    };
    compile_with(source, options, None)
}

/// Compile with `options`. `resolver` says where internal links go; without
/// one, they go to their target as a relative URL.
pub fn compile_with(
    source: &str,
    options: CompileOptions,
    resolver: Option<&LinkResolver>,
) -> Result<String, CompileError> {
    let (frontmatter, blocks) = parse_document(source, options.syntax())?;
    let mut emitter = Emitter::new(options, resolver);
    Ok(emitter.emit_html(&blocks, frontmatter.as_deref()))
}

/// Every internal link in the source, in order, with its source range.
pub fn find_wiki_links(source: &str) -> Result<Vec<WikiLink>, CompileError> {
    let (_frontmatter, mut blocks) = parse_document(source, Syntax { wiki_links: true })?;
    let mut links = Vec::new();
    ast::visit_links(&mut blocks, &mut |link| links.push(link.clone()));
    Ok(links)
}

/// Parse a whole document. Error offsets and link ranges refer to `source`.
fn parse_document(
    source: &str,
    syntax: Syntax,
) -> Result<(Option<String>, Vec<Block>), CompileError> {
    let spans = pre_lex(source)?;
    let (expanded, _adjusted_spans) = expand_macros(source, &spans);
    let to_source = |at| original_source_offset(source, &spans, at);
    let (frontmatter, mut blocks) =
        parse_blocks(&expanded, syntax).map_err(|error| error.map_offset(to_source))?;
    if expanded != source {
        ast::visit_links(&mut blocks, &mut |link| link.map_range(to_source));
    }
    Ok((frontmatter, blocks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelex::pre_lex;

    /// Test from `spec/tests.md` section 3: Paragraph + line breaks + `\n` macro.
    #[test]
    fn test_paragraph_line_breaks_and_macro() {
        let source = r#"This is a paragraph with a line break\n
And continues on the same paragraph.

This is a new paragraph."#;
        let out = compile_inner(source).expect("compile");
        assert!(
            out.contains("<br>"),
            "\\n should expand to <br>; got: {}",
            out
        );
        assert!(
            out.contains("<p>"),
            "should have paragraph tags; got: {}",
            out
        );
        let p_count = out.matches("</p>").count();
        assert!(
            p_count >= 2,
            "expected at least 2 paragraphs; got {}; output: {}",
            p_count,
            out
        );
    }

    #[test]
    fn test_heading_and_bold() {
        let source = "# Hello\n\n**bold** and *italic*.";
        let out = compile_inner(source).expect("compile");
        assert!(out.contains("<h1"), "should have h1; got: {}", out);
        assert!(
            out.contains("Hello"),
            "should contain heading text; got: {}",
            out
        );
        assert!(out.contains("<strong>"), "should have bold; got: {}", out);
        assert!(out.contains("<em>"), "should have italic; got: {}", out);
    }

    #[test]
    fn test_repeated_hash_heading_levels() {
        let source = r#"# Level one
## Level two
### Level three {#custom-three}
#### Level four
##### Level five
###### Level six"#;
        let out = compile_inner(source).expect("repeated-hash headings must compile");

        for level in 1..=6 {
            assert!(
                out.contains(&format!("<h{level}")),
                "expected h{level}; got: {out}"
            );
        }
        assert!(
            out.contains("<h3 id=\"custom-three\">Level three</h3>"),
            "expected explicit heading ID on repeated-hash heading; got: {out}"
        );
    }

    #[test]
    fn test_repeated_hash_heading_level_must_not_exceed_six() {
        let error = compile_inner("####### Too deep").expect_err("h7 must be rejected");
        assert_eq!(error.message, "Heading level must be 1-6");
    }

    #[test]
    fn test_nested_lists_ordered_and_unordered() {
        let source = r#"
**Unordered lists:** line starts with `- `. **Ordered lists:** `=[a]`, `=[i]`, or `=[1]`.

- first unordered item
- second item
    =[a] nested ordered (alphabetic)
    = second at same depth
    =[1] arabic style
        - deeply nested bullet
"#;
        let html = compile_inner(source).expect("nested lists must compile");
        // Top-level unordered list
        assert!(html.contains("<ul>"), "expected outer <ul>, got: {html}");
        // Nested ordered list with explicit rendered markers
        assert!(
            html.contains("<ol class=\"kml-ordered-list\">"),
            "expected nested ordered list, got: {html}"
        );
        assert!(
            html.contains("<span class=\"kml-list-marker\">a.</span>")
                && html.contains("<span class=\"kml-list-marker\">b.</span>")
                && html.contains("<span class=\"kml-list-marker\">1.</span>"),
            "expected explicit and continued ordered markers; got: {html}"
        );
        // Deeply nested bullet inside an ordered item
        assert!(
            html.contains("deeply nested bullet"),
            "expected deeply nested bullet text; got: {html}"
        );
    }

    #[test]
    fn test_blockquote_parses_inner_blocks() {
        let source = r#"
> Quote with **bold** text.
> #[2] Quoted heading
> - quoted list item
"#;
        let html = compile_inner(source).expect("blockquote must compile");
        assert!(
            html.contains("<blockquote>"),
            "expected blockquote wrapper; got: {html}"
        );
        assert!(
            html.contains("<p>Quote with <strong>bold</strong> text.</p>"),
            "expected inline parsing inside quoted paragraph; got: {html}"
        );
        assert!(
            html.contains("<h2 id=\"quoted-heading\">Quoted heading</h2>"),
            "expected heading parsed inside blockquote; got: {html}"
        );
        assert!(
            html.contains("<ul><li><p>quoted list item</p></li></ul>"),
            "expected list parsed inside blockquote; got: {html}"
        );
    }

    #[test]
    fn test_nested_blockquote_with_code_block_strips_quote_prefixes_and_padding() {
        let source = r#"
> > > ```text
> > >     alpha
> > >     beta
> > > ```
"#;
        let html = compile_inner(source).expect("nested blockquote code block must compile");
        assert_eq!(
            html.matches("<blockquote>").count(),
            3,
            "expected three nested blockquotes; got: {html}"
        );
        assert!(
            html.contains("<pre><code class=\"language-text\">alpha\nbeta</code></pre>"),
            "expected quoted code fence to strip quote prefixes and common padding; got: {html}"
        );
    }

    #[test]
    fn test_ordered_list_shorthand_syntax() {
        let source = r#"
=[1] first numeric
=[2] second numeric

=[a] first alpha
=[b] second alpha

=[i] first roman
=[ii] second roman (treated as style i)
"#;
        let html = compile_inner(source).expect("shorthand ordered lists must compile");
        // Shorthands resolve to explicit visible markers.
        assert!(
            html.contains("<span class=\"kml-list-marker\">1.</span>")
                && html.contains("<span class=\"kml-list-marker\">2.</span>"),
            "expected numeric ordered markers; got: {html}"
        );
        assert!(
            html.contains("<span class=\"kml-list-marker\">a.</span>")
                && html.contains("<span class=\"kml-list-marker\">b.</span>")
                && html.contains("<span class=\"kml-list-marker\">i.</span>")
                && html.contains("<span class=\"kml-list-marker\">ii.</span>"),
            "expected alpha and roman ordered markers; got: {html}"
        );
    }

    #[test]
    fn test_inferred_ordered_list_markers() {
        let source = r#"1. first numeric
2. second numeric
3. third numeric
= fourth numeric

c) third alpha
= fourth alpha

- parent
    i. first nested roman
    ii. second nested roman
"#;
        let html = compile_inner(source).expect("inferred ordered markers must compile");

        for marker in ["1.", "2.", "3.", "4.", "c)", "d)", "i.", "ii."] {
            assert!(
                html.contains(&format!("<span class=\"kml-list-marker\">{marker}</span>")),
                "expected inferred marker {marker}; got: {html}"
            );
        }
        assert!(
            html.contains("<ul><li><p>parent</p><ol class=\"kml-ordered-list\">"),
            "expected inferred ordered markers to work in nested lists; got: {html}"
        );
    }

    #[test]
    fn test_oversized_inferred_alpha_markers_remain_prose() {
        let source = format!("{}. ordinary prose", "z".repeat(128));
        let html = compile_inner(&source).expect("oversized prose label must not panic");
        assert_eq!(html, format!("<p>{source}</p>"));
    }

    #[test]
    fn test_maximum_ordered_counter_and_exhausted_continuation() {
        let source = format!("=[{}] final representable item", usize::MAX);
        let html = compile_inner(&source).expect("maximum marker must not overflow");
        assert!(html.contains(&format!("{}.", usize::MAX)));
        let source = format!("{source}\n= would overflow");
        let error = compile_inner(&source).expect_err("counter overflow must report an error");
        let diagnostic = diagnose_compile_error(&source, &error);
        assert!(diagnostic
            .message
            .contains("counter exceeds the supported range"));
        assert_eq!(diagnostic.line, 2);
    }

    #[test]
    fn test_inferred_ordered_marker_requires_a_suffix() {
        let html = compile_inner("1 is prose, not a list marker.")
            .expect("a number without a marker suffix must remain prose");
        assert_eq!(html, "<p>1 is prose, not a list marker.</p>");
    }

    #[test]
    fn test_ordered_list_continuation_and_verbose_template() {
        let source = r#"
= first implicit numeric
= second implicit numeric
=[4] fourth numeric
= fifth numeric
=[a:i] ninth alpha
= tenth alpha
=[a):i] old suffix shorthand
= suffix continuation
=[Problem {a}:i] verbose alpha problem
= verbose continuation
=[Item {1}.:7] verbose decimal
= verbose decimal continuation
"#;
        let html = compile_inner(source).expect("ordered list continuation must compile");
        for marker in [
            "1.",
            "2.",
            "4.",
            "5.",
            "i.",
            "j.",
            "i)",
            "j)",
            "Problem i",
            "Problem j",
            "Item 7.",
            "Item 8.",
        ] {
            assert!(
                html.contains(&format!("<span class=\"kml-list-marker\">{marker}</span>")),
                "expected marker {marker}; got: {html}"
            );
        }
    }

    #[test]
    fn test_ordered_verbose_template_requires_counter_slot() {
        let err =
            compile_inner("=[Problem alpha i] ambiguous").expect_err("ambiguous marker must fail");
        assert!(
            err.message.contains("Invalid list marker"),
            "expected invalid list marker error; got: {err:?}"
        );

        let err = compile_inner("=[1]tight").expect_err("marker must be separated from item text");
        assert!(
            err.message.contains("Invalid list marker"),
            "expected invalid list marker error; got: {err:?}"
        );
    }

    #[test]
    fn test_markdown_table_basic_alignment_and_inline_content() {
        let source = r#"
| Name | Count | Formula |
| :--- | ---: | :---: |
| **Alpha** | 12 | $x^2$ |
"#;
        let html = compile_inner(source).expect("markdown table must compile");
        assert!(html.contains("<table>"), "expected table; got: {html}");
        assert!(html.contains("<thead>"), "expected table head; got: {html}");
        assert!(
            html.contains("<th style=\"text-align: left\">Name</th>"),
            "expected left-aligned header; got: {html}"
        );
        assert!(
            html.contains("<td style=\"text-align: right\">12</td>"),
            "expected right-aligned cell; got: {html}"
        );
        assert!(
            html.contains("<strong>Alpha</strong>"),
            "expected inline parsing in cells; got: {html}"
        );
        assert!(
            html.contains("math-inline"),
            "expected inline math in cells; got: {html}"
        );
    }

    #[test]
    fn test_table_merge_markers_and_escaped_markers() {
        let source = r#"
| H1 | H2 | H3 |
| --- | --- | --- |
| Span 2x2 | > | C |
| ^ | > | D |
| \^ | \> | E |
| Left alias | < | F |
| \< | literal | G |
"#;
        let html = compile_inner(source).expect("merged table must compile");
        assert!(
            html.contains("<td rowspan=\"2\" colspan=\"2\">Span 2x2</td>"),
            "expected combined rowspan/colspan; got: {html}"
        );
        assert!(
            !html.contains("<td>&gt;</td><td>D</td>"),
            "merge marker should not render as data; got: {html}"
        );
        assert!(
            html.contains("<td>^</td><td>&gt;</td><td>E</td>"),
            "escaped merge markers should render literally; got: {html}"
        );
        assert!(
            html.contains("<td colspan=\"2\">Left alias</td><td>F</td>"),
            "left-angle merge marker should alias horizontal merge; got: {html}"
        );
        assert!(
            html.contains("<td>&lt;</td><td>literal</td><td>G</td>"),
            "escaped left-angle marker should render literally; got: {html}"
        );
    }

    #[test]
    fn test_table_vertical_and_multiline_headers() {
        let source = r#"
| Region | - | 2025 | > |
| Metric | - | Q1 | Q2 |
| --- | --- | --- | --- |
| Sales | - | 10 | 12 |
| Combined | - | Span | > |
| ^ | - | ^ | > |
"#;
        let html = compile_inner(source).expect("vertical header table must compile");
        assert_eq!(
            html.matches("<thead>").count(),
            1,
            "expected one thead; got: {html}"
        );
        assert!(
            html.contains("<th colspan=\"2\">2025</th>"),
            "expected merged multi-row header; got: {html}"
        );
        assert!(
            html.contains("<tr><th>Sales</th><td>10</td><td>12</td></tr>"),
            "expected vertical row header and omitted dash separator column; got: {html}"
        );
        assert!(
            html.contains(
                "<th rowspan=\"2\">Combined</th><td rowspan=\"2\" colspan=\"2\">Span</td>"
            ),
            "expected merged vertical header and data cells; got: {html}"
        );
        assert!(
            !html.contains("<th>-</th>") && !html.contains("<td>-</td>"),
            "vertical separator column should not render; got: {html}"
        );
    }

    #[test]
    fn test_non_rectangular_table_merge_is_error() {
        let source = r#"
| H1 | H2 |
| --- | --- |
| A | > |
| ^ | B |
"#;
        let err = compile_inner(source).expect_err("non-rectangular merge must fail");
        assert!(
            err.message.contains("rectangle"),
            "expected rectangle error; got: {:?}",
            err
        );
    }

    #[test]
    fn test_inline_math() {
        let source = "We have $x^2$ here.";
        let out = compile_inner(source).expect("compile");
        assert!(
            out.contains("math-inline"),
            "should have inline math class; got: {}",
            out
        );
        assert!(
            out.contains("x^2"),
            "should contain math content; got: {}",
            out
        );
    }

    #[test]
    fn test_diagnostics_floor_non_boundary_offsets() {
        let source = "🙂 text";
        for offset in 0..4 {
            let error = CompileError {
                message: "Invalid input".into(),
                offset,
            };
            let diagnostic = diagnose_compile_error(source, &error);
            assert_eq!(diagnostic.offset, 0);
            assert_eq!(diagnostic.column, 1);
        }
    }

    #[test]
    fn test_block_diagnostics_map_expanded_macros_to_unicode_source() {
        let source = "\\n\n\n| A | B |\n| --- | --- |\n|🙂| ^ |\n";
        let error = compile_inner(source).expect_err("table merge must fail");
        let diagnostic = diagnose_compile_error(source, &error);
        assert_eq!(diagnostic.line, 5);
        assert_eq!(diagnostic.column, 1);
        assert_eq!(diagnostic.offset, source.find("|🙂|").unwrap());
        assert_eq!(diagnostic.line_text, "|🙂| ^ |");
        assert_eq!(lint_source(source), vec![diagnostic]);
    }

    #[test]
    fn test_unclosed_inline_math_reports_the_original_line() {
        let source = concat!(
            "A malformed formula $x + y\n",
            "ordinary prose follows.\n\n",
            "$$\n",
            "z = 1\n",
            "$$\n",
        );
        let error = compile_inner(source).expect_err("unclosed inline math must fail");
        let diagnostic = diagnose_compile_error(source, &error);

        assert_eq!(error.offset, "A malformed formula ".len());
        assert_eq!(diagnostic.line, 1);
        assert_eq!(diagnostic.column, 21);
        assert_eq!(diagnostic.line_text, "A malformed formula $x + y");
        assert!(
            diagnostic.message.contains("expected closing `$`"),
            "diagnostic should name the missing delimiter: {diagnostic:?}"
        );
        assert!(
            diagnostic.help.as_deref().unwrap_or("").contains("\\$"),
            "diagnostic should explain how to escape a literal dollar: {diagnostic:?}"
        );
    }

    #[test]
    fn test_unclosed_bracket_inline_math_names_matching_delimiter() {
        let source = "A malformed formula \\(x + y\nnext line";
        let error = compile_inner(source).expect_err("unclosed inline math must fail");
        let diagnostic = diagnose_compile_error(source, &error);

        assert_eq!(diagnostic.line, 1);
        assert_eq!(diagnostic.column, 21);
        assert!(
            diagnostic.message.contains("delimiter `\\(`")
                && diagnostic.message.contains("closing `\\)`"),
            "diagnostic should name matching bracket delimiters: {diagnostic:?}"
        );
        assert_eq!(
            diagnostic.help.as_deref(),
            Some("Close inline math with `\\)` on the same line.")
        );
    }

    #[test]
    fn test_math_delimiters_must_match_their_opening_form() {
        let inline_source = "Mixed inline delimiters \\(x + y$\n";
        let inline_error =
            compile_inner(inline_source).expect_err("a dollar must not close bracket math");
        assert!(
            inline_error.message.contains("closing `\\)`"),
            "diagnostic should retain the opener's delimiter form: {inline_error:?}"
        );

        let display_source = "\\[\nx + y\n$$";
        let display_error =
            compile_inner(display_source).expect_err("dollars must not close bracket display math");
        assert!(
            display_error.message.contains("closing `\\]`"),
            "diagnostic should retain the opener's delimiter form: {display_error:?}"
        );
    }

    #[test]
    fn test_escaped_dollar_renders_literal_text() {
        let source = r#"Price is US\$50, not math."#;
        let out = compile_inner(source).expect("escaped dollar must compile");
        assert!(
            out.contains("<p>Price is US$50, not math.</p>"),
            "escaped dollar should render literally; got: {out}"
        );
        assert!(
            !out.contains("math-inline"),
            "escaped dollar should not open inline math; got: {out}"
        );
    }

    #[test]
    fn test_escaped_inline_delimiters_render_literal_text() {
        let source =
            r#"\*not italic\* [not a link] [literal\](x) \^{not sup} \_{not sub} \`not code\`"#;
        let out = compile_inner(source).expect("escaped inline delimiters must compile");
        assert!(
            out.contains("*not italic* [not a link] [literal](x) ^{not sup} _{not sub} `not code`"),
            "escaped delimiters should render literally; got: {out}"
        );
        assert!(!out.contains("<em>"), "escaped * should not emit em: {out}");
        assert!(
            !out.contains("<a "),
            "escaped [ should not emit link: {out}"
        );
        assert!(
            !out.contains("<sup>") && !out.contains("<sub>"),
            "escaped sup/sub should not emit tags: {out}"
        );
        assert!(
            !out.contains("<code>"),
            "escaped backtick should not emit code: {out}"
        );
    }

    #[test]
    fn test_plain_brackets_are_text_unless_followed_by_url() {
        let source = r#"Plain [brackets] and [a link](https://example.com)."#;
        let out = compile_inner(source).expect("plain brackets and link must compile");
        assert!(
            out.contains("Plain [brackets] and "),
            "plain brackets should render as text; got: {out}"
        );
        assert!(
            out.contains(r#"<a href="https://example.com">a link</a>"#),
            "brackets followed by URL parens should render as a link; got: {out}"
        );
    }

    #[test]
    fn test_bracket_display_math_splits_paragraph() {
        let source = r#"Before \[x + y\] after."#;
        let out = compile_inner(source).expect("bracket display math must compile");
        assert!(
            out.contains(
                "<p>Before</p>\n<div class=\"math math-display\">\\[x + y\\]</div>\n<p>after.</p>"
            ),
            "bracket display math should split paragraph; got: {out}"
        );
    }

    #[test]
    fn test_escaped_dollar_inside_inline_math_does_not_close_math() {
        let source = r#"Math $x\$y$ done."#;
        let out = compile_inner(source).expect("escaped dollar inside math must compile");
        assert!(
            out.contains(r#"<span class="math math-inline">\(x\$y\)</span>"#),
            "escaped dollar should remain inside math content; got: {out}"
        );
        assert_eq!(
            out.matches("math-inline").count(),
            1,
            "expected one inline math span; got: {out}"
        );
    }

    #[test]
    fn test_escaped_linebreak_macro_renders_literal_marker() {
        let source = r#"Literal \\n marker."#;
        let out = compile_inner(source).expect("escaped linebreak macro must compile");
        assert!(
            out.contains("<p>Literal \\n marker.</p>"),
            "escaped linebreak macro should render as literal \\n; got: {out}"
        );
        assert!(
            !out.contains("<br>"),
            "escaped linebreak macro should not emit a break; got: {out}"
        );
    }

    #[test]
    fn test_code_block() {
        let source = "```\nfn main() {}\n```";
        let out = compile_inner(source).expect("compile");
        assert!(out.contains("<pre>"), "should have pre; got: {}", out);
        assert!(
            out.contains("fn main()"),
            "should contain code; got: {}",
            out
        );
    }

    #[test]
    fn test_display_math_after_paragraph_without_blank_line() {
        let source = "gdsfaf\n$$4234$$";
        let out = compile_inner(source).expect("display math should start a block after paragraph");
        assert!(
            out.contains("<p>gdsfaf</p>"),
            "expected paragraph; got: {out}"
        );
        assert!(
            out.contains("<div class=\"math math-display\">\\[4234\\]</div>"),
            "expected display math block; got: {out}"
        );
    }

    #[test]
    fn test_double_dollar_math_splits_paragraph_into_display_blocks() {
        let source = "gdsfaf$$4234$$gdsfaf";
        let out = compile_inner(source).expect("double-dollar math should start a display block");
        assert!(
            out.contains(
                "<p>gdsfaf</p>\n<div class=\"math math-display\">\\[4234\\]</div>\n<p>gdsfaf</p>"
            ),
            "expected paragraph/display/paragraph split; got: {out}"
        );
    }

    #[test]
    fn test_multiple_double_dollar_math_spans_split_paragraph() {
        let source =
            "sadfsadf$$test$$sfdafasdlfajsdfsafasdsadfsadf$$test$$sfdafasdlfajsdfsafasdsadfsadf $$test$$ sfdafasdlfajsdfsafasd";
        let out =
            compile_inner(source).expect("double-dollar math spans should start display blocks");
        assert_eq!(
            out.matches("math-display").count(),
            3,
            "expected three display math blocks; got: {out}"
        );
        assert!(
            !out.contains("math-inline"),
            "double-dollar math should not emit inline math; got: {out}"
        );
    }

    /// Pre-lex: nested code block (indented closing fence) must not open CodeInline.
    #[test]
    fn test_prelex_nested_code_block() {
        let source = r#"---
title: x
---
- item
    ```python
    x
    ```
- next"#;
        let spans = pre_lex(source).expect("pre_lex should not fail");
        let has_code_display = spans
            .iter()
            .any(|s| matches!(s.kind, crate::prelex::SpanKind::CodeDisplay));
        assert!(
            has_code_display,
            "expected CodeDisplay span; got {:?}",
            spans
        );
    }

    /// Pre-lex: inline `` `code` with backticks `` (double-backtick spans).
    #[test]
    fn test_prelex_double_backtick_inline() {
        let source = r#"One backtick: `single`, or `` `code` with backticks ``."#;
        let spans = pre_lex(source).expect("pre_lex should not fail");
        let code_inline_count = spans
            .iter()
            .filter(|s| matches!(s.kind, crate::prelex::SpanKind::CodeInline))
            .count();
        assert_eq!(code_inline_count, 2, "got {spans:?}");
    }

    /// Compile the Kernel ML showcase (`spec/showcase.kml`).
    #[test]
    fn test_showcase_compile() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("spec/showcase.kml");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("showcase.kml not found at {}: {}", path.display(), e));
        let html = compile_inner(&source).expect("showcase.kml must compile");
        let live = live::LiveCompilerInner::new().render(&source);
        assert_eq!(live.expect("showcase.kml must render live"), html);
        assert!(html.contains("</p>"), "expected paragraphs");
        assert!(html.contains("<h1"), "expected headings");
        assert!(html.contains("<strong>"), "expected bold");
        assert!(html.contains("<em>"), "expected italic");
        assert!(html.contains("<code"), "expected code");
        assert!(html.contains("<pre>"), "expected code block");
        assert!(html.contains("<a "), "expected links");
        assert!(html.contains("<br>"), "expected line break");
        assert!(html.contains("math-inline"), "expected inline math");
        assert!(html.contains("math-display"), "expected display math");
    }

    #[test]
    fn test_footnote_note_with_link() {
        let source = "A claim^[Source: [doc](https://example.com/doc)].";
        let html = compile_inner(source).expect("footnote must compile");
        assert!(
            html.contains(
                "claim<sup class=\"sn-ref\" id=\"fnref-1\">1</sup>\
                 <span class=\"sidenote\" id=\"fn-1\" role=\"note\">\
                 <span class=\"sn-num\">1</span> Source: \
                 <a href=\"https://example.com/doc\">doc</a></span>."
            ),
            "note should render inline as markup right after its ref; got: {html}"
        );
        assert!(
            !html.contains("<footer"),
            "no end-of-document list; got: {html}"
        );
    }

    #[test]
    fn test_footnote_separate_href_links_note() {
        let html = compile_inner("a^[First *note*](https://a.example) b^[Plain]")
            .expect("footnotes must compile");
        assert!(
            html.contains("<a href=\"https://a.example\">First <em>note</em></a></span>"),
            "separate href should link the whole note; got: {html}"
        );
        assert!(
            html.contains("<span class=\"sn-num\">2</span> Plain</span>"),
            "notes should number in document order; got: {html}"
        );
    }

    #[test]
    fn test_safe_mode_strips_raw_html_block() {
        let source = ":::html\n<script>alert(1)</script>\n:::";
        let unsafe_html = compile_inner(source).expect("unsafe compile");
        assert!(
            unsafe_html.contains("<script>alert(1)</script>"),
            "default mode should pass raw HTML through; got: {unsafe_html}"
        );

        let safe = compile_inner_safe(source).expect("safe compile");
        assert!(
            !safe.contains("<script>"),
            "safe mode should strip <script> from raw HTML block; got: {safe}"
        );
        assert!(
            safe.contains("raw HTML block stripped"),
            "safe mode should leave a marker comment; got: {safe}"
        );
    }

    #[test]
    fn test_safe_mode_neutralizes_dangerous_link_schemes() {
        let cases = [
            "[x](javascript:alert(1))",
            "[x](JavaScript:alert(1))",
            "[x](data:text/html,<script>alert(1)</script>)",
            "[x](vbscript:msgbox(1))",
            "[x](  javascript:alert(1))",
        ];
        for source in cases {
            let safe = compile_inner_safe(source).expect("safe compile");
            assert!(
                safe.contains("<a href=\"\">"),
                "safe mode should empty disallowed scheme href for {source}; got: {safe}"
            );
            assert!(
                !safe.to_lowercase().contains("javascript:")
                    && !safe.to_lowercase().contains("vbscript:")
                    && !safe.to_lowercase().contains("data:text/html"),
                "safe mode should drop dangerous scheme content for {source}; got: {safe}"
            );
        }
    }

    #[test]
    fn test_safe_mode_preserves_allowlisted_and_relative_urls() {
        let cases = [
            ("[x](https://example.com)", "https://example.com"),
            ("[x](http://example.com/p?q=1)", "http://example.com/p?q=1"),
            ("[x](mailto:a@b.co)", "mailto:a@b.co"),
            ("[x](tel:+15551234)", "tel:+15551234"),
            ("[x](/relative/path)", "/relative/path"),
            ("[x](relative.html)", "relative.html"),
            ("[x](#fragment)", "#fragment"),
            ("[x](?q=1)", "?q=1"),
        ];
        for (source, expected_href) in cases {
            let safe = compile_inner_safe(source).expect("safe compile");
            assert!(
                safe.contains(&format!("href=\"{expected_href}\"")),
                "safe mode should preserve {expected_href}; got: {safe}"
            );
        }
    }

    #[test]
    fn test_safe_mode_sanitizes_footnote_href() {
        let source = "claim^[See doc](javascript:alert(1))";
        let safe = compile_inner_safe(source).expect("safe compile");
        assert!(
            !safe.to_lowercase().contains("javascript:"),
            "safe mode should drop javascript: in footnote link; got: {safe}"
        );
        let unsafe_html = compile_inner(source).expect("unsafe compile");
        assert!(
            unsafe_html.to_lowercase().contains("javascript:"),
            "default mode keeps javascript: in footnote; got: {unsafe_html}"
        );
    }

    #[test]
    fn test_safe_mode_drops_unsafe_code_lang() {
        let source = "```\"><script>alert(1)</script>\nbody\n```";
        let safe = compile_inner_safe(source).expect("safe compile");
        assert!(
            !safe.contains("<script>alert(1)</script>"),
            "safe mode should not pass script through code lang; got: {safe}"
        );
        assert!(
            safe.contains("<pre><code>body</code></pre>"),
            "safe mode should drop the class for invalid lang; got: {safe}"
        );
    }

    #[test]
    fn test_default_mode_escapes_code_lang_attribute() {
        // Even outside safe mode, the lang attribute must not allow attribute
        // breakout; the value should be HTML-escaped.
        let source = "```rust\"\nfn main() {}\n```";
        let html = compile_inner(source).expect("compile");
        assert!(
            !html.contains("\"><") && !html.contains("rust\""),
            "lang attribute must be escaped; got: {html}"
        );
        assert!(
            html.contains("class=\"language-rust&quot;\""),
            "expected escaped quote in lang class; got: {html}"
        );
    }

    #[test]
    fn test_safe_mode_keeps_normal_code_lang() {
        let source = "```rust\nfn main() {}\n```";
        let safe = compile_inner_safe(source).expect("safe compile");
        assert!(
            safe.contains("class=\"language-rust\""),
            "safe mode should keep safe lang identifiers; got: {safe}"
        );
    }

    #[test]
    fn test_live_compiler_safe_mode() {
        let source = ":::html\n<script>alert(1)</script>\n:::\n\n[x](javascript:alert(1))";
        let mut safe_live = live::LiveCompilerInner::new_safe();
        let safe_html = safe_live.render(source).expect("safe live render");
        assert!(
            !safe_html.contains("<script>"),
            "safe live compiler should strip script; got: {safe_html}"
        );
        assert!(
            !safe_html.to_lowercase().contains("javascript:"),
            "safe live compiler should sanitise hrefs; got: {safe_html}"
        );
    }

    fn html(source: &str) -> String {
        compile_inner(source).unwrap_or_else(|error| {
            panic!("{}", format_compile_error(source, &error, None));
        })
    }

    /// The text from the reported error position to the end of its line.
    fn error_at(source: &str) -> (String, usize, String) {
        let error = compile_inner(source).expect_err("source must not compile");
        let diagnostic = diagnose_compile_error(source, &error);
        let rest = source[diagnostic.offset..].lines().next().unwrap_or("");
        (diagnostic.message, diagnostic.line, rest.to_string())
    }

    #[test]
    fn test_adjacent_math_regions() {
        let math = |tex: &str| format!("<span class=\"math math-inline\">\\({tex}\\)</span>");
        let display = |tex: &str| format!("<div class=\"math math-display\">\\[{tex}\\]</div>");
        let (f, g) = (math("f"), math("g"));

        assert_eq!(html("$f$ $g$"), format!("<p>{f} {g}</p>"));
        assert_eq!(html("$f$\n$g$"), format!("<p>{f}\n{g}</p>"));
        assert_eq!(html("$f$$g$"), format!("<p>{f}{g}</p>"));
        for source in ["$f$\n$$g$$", "$f$\n\n$$\ng\n$$", "$f$$$g$$"] {
            assert_eq!(html(source), format!("<p>{f}</p>\n{}", display("g")));
        }
    }

    #[test]
    fn test_display_math_delimiters_share_lines_with_content() {
        for source in ["$$x +\ny\n$$", "$$\nx +\ny$$", "\\[x +\ny\\]"] {
            assert_eq!(
                html(source),
                "<div class=\"math math-display\">\\[x +\ny\\]</div>"
            );
        }
        let (message, _, rest) = error_at("- a $$x$$ b");
        assert!(message.starts_with("Display math cannot be used here"));
        assert_eq!(rest, "$$x$$ b");
    }

    #[test]
    fn test_inline_errors_report_their_source_position() {
        for (source, line, rest) in [
            ("fine\n\nsome **bold", 3, "**bold"),
            ("fine\n\nsome *it", 3, "*it"),
            ("one\n  two *x", 2, "*x"),
            ("crlf\r\n\r\nsome *x", 3, "*x"),
            ("é\\n 🙂 *x", 1, "*x"),
            ("- item\n- two *x", 2, "*x"),
            ("- item\n    body *x", 2, "*x"),
            ("> a\n> > b\n> > c *x", 3, "*x"),
            ("$$y$$ tail *x", 1, "*x"),
            ("a\n\nb $$y$$ c *x", 3, "*x"),
            ("| A | B |\n| - | - |\n| \\| \\| | é *x |", 3, "*x |"),
            ("| A | B |\n| - | - |\n| a | *x \\| |", 3, "*x \\| |"),
            ("a\n\n####### deep", 3, "####### deep"),
            ("a\n\n```\ncode\n  ```", 3, "```"),
            ("a\n\n:::html\n<p>", 3, ":::html"),
            ("a ^{b", 1, "^{b"),
        ] {
            let (_, found_line, found) = error_at(source);
            assert_eq!((found_line, found.as_str()), (line, rest), "{source:?}");
        }
        let (message, _, rest) = error_at("*a **b* c**");
        assert_eq!(
            (message.as_str(), rest.as_str()),
            ("Unclosed **", "**b* c**")
        );
    }

    #[test]
    fn test_prose_line_starts_are_not_list_markers() {
        for source in [
            "etc. and so on",
            "word) more",
            "NASA. Then",
            "mix. Then",
            "CV. Then",
            "1995. It was",
            "1995) It was",
            "a... pause",
            "see\nvs. that",
        ] {
            assert_eq!(html(source), format!("<p>{source}</p>"));
        }
        for (source, text) in [
            (r"A\. Turing", "A. Turing"),
            (r"12\. May", "12. May"),
            (r"1\) first", "1) first"),
        ] {
            assert_eq!(html(source), format!("<p>{text}</p>"));
        }
        for marker in ["1.", "999)", "a.", "Z)", "xxxix.", "VIII)"] {
            let source = format!("{marker} item");
            assert!(html(&source).contains(&format!("kml-list-marker\">{marker}</span>")));
        }
        assert!(html("=[1995] item").contains("kml-list-marker\">1995.</span>"));
    }

    #[test]
    fn test_whitespace_only_line_ends_a_list_like_an_empty_line() {
        let expected = html("- a\n\n- b");
        assert_eq!(html("- a\n  \n- b"), expected);
        assert_eq!(html("- a\n\t\n- b"), expected);
    }

    #[test]
    fn test_combined_emphasis() {
        for (source, expected) in [
            ("***both***", "<strong><em>both</em></strong>"),
            ("**b *i***", "<strong>b <em>i</em></strong>"),
            ("*i **b***", "<em>i <strong>b</strong></em>"),
            ("***b** i*", "<em><strong>b</strong> i</em>"),
            ("***i* b**", "<strong><em>i</em> b</strong>"),
            ("**b***i*", "<strong>b</strong><em>i</em>"),
            ("*i***b**", "<em>i</em><strong>b</strong>"),
            ("*a****b*", "<em>a<strong></strong>b</em>"),
            ("*a `*` b*", "<em>a <code>*</code> b</em>"),
            ("*a [x](b*c) d*", "<em>a <a href=\"b*c\">x</a> d</em>"),
            (
                "**a $x**y$ b**",
                "<strong>a <span class=\"math math-inline\">\\(x**y\\)</span> b</strong>",
            ),
        ] {
            assert_eq!(html(source), format!("<p>{expected}</p>"), "{source}");
        }
        for source in ["***a**", "***a*", "**a *b** c*", "*a*** b"] {
            assert!(error_at(source).0.starts_with("Unclosed *"), "{source}");
        }
    }

    #[test]
    fn test_inline_code_delimiter_runs() {
        for (source, expected) in [
            ("``a ` b``", "a ` b"),
            ("`` `a` ``", "`a`"),
            ("`a``b`", "a``b"),
            ("`` ``` ``", "```"),
            ("`a\\`b`", "a`b"),
            ("``a\\`b``", "a\\`b"),
            ("`` ` $x$ **y** ``", "` $x$ **y**"),
        ] {
            assert_eq!(
                html(source),
                format!("<p><code>{expected}</code></p>"),
                "{source}"
            );
        }
        let (message, _, rest) = error_at("a ``b` c");
        assert!(message.starts_with("Unclosed inline code"));
        assert_eq!(rest, "``b` c");
    }

    #[test]
    fn test_table_cells_keep_pipes_in_math_and_code() {
        let table = html("| A | B |\n| - | - |\n| $|x|$ and \\(a|b\\) | `a|b` |");
        assert!(table.contains("\\(|x|\\)</span> and <span"), "{table}");
        assert!(table.contains("\\(a|b\\)"), "{table}");
        assert!(table.contains("<td><code>a|b</code></td>"), "{table}");

        // `\|` stays a plain pipe everywhere; other escapes reach TeX intact.
        let table = html("| A | B |\n| - | - |\n| $\\|x\\|$ `a\\|b` c\\|d | $a\\>b$ \\^{x} |");
        assert!(table.contains("\\(|x|\\)"), "{table}");
        assert!(table.contains("<code>a|b</code> c|d</td>"), "{table}");
        assert!(table.contains("\\(a\\&gt;b\\)</span> ^{x}</td>"), "{table}");

        let (message, line, _) = error_at("| A | B |\n| - | - |\n| $5 | $10 |");
        assert_eq!(line, 3);
        assert!(message.contains("1 cells"), "{message}");
    }

    #[test]
    fn test_one_column_table() {
        let expected = "<table><thead><tr><th>H</th></tr></thead>\
                        <tbody><tr><td>a</td></tr><tr><td>-</td></tr></tbody></table>";
        assert_eq!(html("| H |\n| --- |\n| a |\n| - |"), expected);
        assert_eq!(
            html("text\n| H |\n|---|\n| a |\n| - |"),
            format!("<p>text</p>\n{expected}")
        );
        assert!(html("| H |\n| :-: |").contains("<th style=\"text-align: center\">H</th>"));
        for prose in ["H\n---\na", "| a\n| -", "|\n| - |", "see |\n| A | B |"] {
            assert_eq!(html(prose), format!("<p>{prose}</p>"));
        }
    }

    #[test]
    fn test_prelex_showcase() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("spec/showcase.kml");
        let source = std::fs::read_to_string(&path).unwrap();
        let r = pre_lex(&source);
        assert!(r.is_ok(), "showcase pre_lex should succeed: {:?}", r);
    }

    #[test]
    fn marks_highlight_text() {
        assert_eq!(html("a ==b c== d"), "<p>a <mark>b c</mark> d</p>");
        assert_eq!(html("==a== ==b=="), "<p><mark>a</mark> <mark>b</mark></p>");
        assert_eq!(html("==a\nb=="), "<p><mark>a\nb</mark></p>");
        assert_eq!(html("- ==a=="), "<ul><li><p><mark>a</mark></p></li></ul>");
        assert_eq!(html("# ==A=="), r#"<h1 id="--a--"><mark>A</mark></h1>"#);
        assert!(html("| ==a== |\n| - |\n| b |").contains("<th><mark>a</mark></th>"));
    }

    #[test]
    fn marks_nest_with_other_markup() {
        assert_eq!(
            html("==a **b *c*** `==` [l](u)=="),
            "<p><mark>a <strong>b <em>c</em></strong> <code>==</code> <a href=\"u\">l</a></mark></p>"
        );
        assert_eq!(
            html("***==a==***"),
            "<p><strong><em><mark>a</mark></em></strong></p>"
        );
        assert_eq!(
            html("==***a** b*=="),
            "<p><mark><em><strong>a</strong> b</em></mark></p>"
        );
        assert!(html("==$|f| \\le g$ holds==").starts_with("<p><mark><span class=\"math"));
        assert!(html("a^[==b==]").contains("<mark>b</mark>"));
    }

    #[test]
    fn unpaired_equals_signs_are_literal() {
        for source in [
            "a == b",
            "a == b == c",
            "x==y",
            "==",
            "====",
            "=====",
            "a === b ===",
            "== a==",
            "==a ==",
            "x = y",
        ] {
            assert_eq!(html(source), format!("<p>{source}</p>"));
        }
        assert_eq!(html(r"\==a\=="), "<p>==a==</p>");
        assert_eq!(html(r"==a\=b=="), "<p><mark>a=b</mark></p>");
    }

    #[test]
    fn marks_that_cross_other_markup_are_literal() {
        assert_eq!(html("**==a** b=="), "<p><strong>==a</strong> b==</p>");
        assert_eq!(html("==a **b== c**"), "<p>==a <strong>b== c</strong></p>");
        assert_eq!(
            html("==a **b== c** d=="),
            "<p><mark>a <strong>b== c</strong> d</mark></p>"
        );
        assert_eq!(
            html("***==a** b==*"),
            "<p><em><strong>==a</strong> b==</em></p>"
        );
        // Bold and italic still fail where they did before.
        assert_eq!(
            error_at("x ==**a=="),
            ("Unclosed **".into(), 1, "**a==".into())
        );
        assert_eq!(
            error_at("**==*a** b*=="),
            ("Unclosed *".into(), 1, "*a** b*==".into())
        );
    }

    #[test]
    fn marks_do_not_start_lists() {
        assert_eq!(html("=={1}== x"), "<p><mark>{1}</mark> x</p>");
        assert!(html("=[1] ==x==\n= y").starts_with("<ol"));
    }

    #[test]
    fn footnote_links_do_not_nest() {
        let out = html("a^[**[b](c)**](d)");
        assert!(
            out.contains("<strong><a href=\"c\">b</a></strong> <a href=\"d\">d</a>"),
            "{out}"
        );
        let out = html("a^[**[b](c)**]");
        assert_eq!(out.matches("<a ").count(), 1, "{out}");
    }
}
