//! HTML emitter: walk AST and emit HTML.
//! Math nodes emitted as \( \) / \[ \] for client-side MathJax.

use crate::ast::{Block, Inline, TableAlignment, TableCell};
use crate::inline::parse_inline;
use std::borrow::Cow;
use std::collections::HashMap;

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Safe-mode URL allowlist. Returns the original href if its scheme is permitted
/// or if it's a fragment / query / relative / protocol-relative reference;
/// otherwise returns an empty string so the link renders inert.
fn sanitize_url(href: &str) -> String {
    let trimmed = href.trim_start();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with('?')
        || trimmed.starts_with('/')
    {
        return href.to_string();
    }
    let mut scheme_end = None;
    for (i, b) in trimmed.bytes().enumerate() {
        match b {
            b':' => {
                scheme_end = Some(i);
                break;
            }
            b'/' | b'?' | b'#' => break,
            _ => continue,
        }
    }
    let Some(end) = scheme_end else {
        return href.to_string();
    };
    let scheme = trimmed[..end].to_ascii_lowercase();
    match scheme.as_str() {
        "http" | "https" | "mailto" | "tel" | "ftp" | "ftps" | "sms" => href.to_string(),
        _ => String::new(),
    }
}

fn is_safe_lang(lang: &str) -> bool {
    !lang.is_empty()
        && lang
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '.'))
}

pub struct Emitter {
    /// Footnotes emitted so far; numbers run in document order.
    footnote_count: usize,
    heading_ids: HashMap<String, String>,
    safe: bool,
}

impl Emitter {
    pub fn new() -> Self {
        Self {
            footnote_count: 0,
            heading_ids: HashMap::new(),
            safe: false,
        }
    }

    /// Emitter that strips raw HTML blocks, allowlists link schemes, and
    /// validates code-fence language identifiers. Use when rendering KML from
    /// untrusted sources.
    pub fn new_safe() -> Self {
        Self {
            footnote_count: 0,
            heading_ids: HashMap::new(),
            safe: true,
        }
    }

    fn render_href<'a>(&self, href: &'a str) -> Cow<'a, str> {
        if self.safe {
            Cow::Owned(sanitize_url(href))
        } else {
            Cow::Borrowed(href)
        }
    }

    pub fn emit_html(&mut self, blocks: &[Block], _frontmatter: Option<&str>) -> String {
        self.footnote_count = 0;
        self.heading_ids.clear();
        blocks
            .iter()
            .map(|b| self.emit_block(b))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn emit_block(&mut self, block: &Block) -> String {
        match block {
            Block::Heading { level, id, text } => {
                let id_slug = match id {
                    Some(ref id) => id.clone(),
                    None => {
                        let s: String = text
                            .to_lowercase()
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() || c == '-' || c == ' ' {
                                    c
                                } else {
                                    '-'
                                }
                            })
                            .collect::<String>()
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join("-");
                        s.chars()
                            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                            .collect::<String>()
                    }
                };
                let id_slug = if id_slug.is_empty() {
                    "heading".to_string()
                } else {
                    id_slug
                };
                self.heading_ids.insert(text.clone(), id_slug.clone());
                let heading_inlines = parse_inline(text).unwrap_or_else(|_| {
                    vec![Inline::Text {
                        content: text.clone(),
                    }]
                });
                let inner: String = heading_inlines
                    .iter()
                    .map(|inl| self.emit_inline(inl))
                    .collect();
                format!(
                    "<h{level} id=\"{}\">{inner}</h{level}>",
                    escape_html(&id_slug)
                )
            }
            Block::Paragraph { inlines } => {
                let inner: String = inlines.iter().map(|inl| self.emit_inline(inl)).collect();
                format!("<p>{inner}</p>")
            }
            Block::List { ordered, items } => {
                if *ordered {
                    let mut out = String::from("<ol class=\"kml-ordered-list\">");
                    for item in items {
                        out.push_str("<li>");
                        if let Some(marker) = item.marker.as_deref() {
                            out.push_str(&format!(
                                "<span class=\"kml-list-marker\">{}</span>",
                                escape_html(marker)
                            ));
                        }
                        out.push_str("<div class=\"kml-list-body\">");
                        for b in &item.blocks {
                            out.push_str(&self.emit_block(b));
                        }
                        out.push_str("</div></li>");
                    }
                    out.push_str("</ol>");
                    out
                } else {
                    let mut out = String::from("<ul>");
                    for item in items {
                        out.push_str("<li>");
                        for b in &item.blocks {
                            out.push_str(&self.emit_block(b));
                        }
                        out.push_str("</li>");
                    }
                    out.push_str("</ul>");
                    out
                }
            }
            Block::Blockquote { blocks } => {
                let inner = blocks
                    .iter()
                    .map(|b| self.emit_block(b))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("<blockquote>{inner}</blockquote>")
            }
            Block::Table { rows, header_rows } => {
                let mut out = String::from("<table>");
                if *header_rows > 0 {
                    out.push_str("<thead>");
                    for row in rows.iter().take(*header_rows) {
                        out.push_str("<tr>");
                        for cell in &row.cells {
                            out.push_str(&self.emit_table_cell(cell));
                        }
                        out.push_str("</tr>");
                    }
                    out.push_str("</thead>");
                }
                if rows.len() > *header_rows {
                    out.push_str("<tbody>");
                    for row in rows.iter().skip(*header_rows) {
                        out.push_str("<tr>");
                        for cell in &row.cells {
                            out.push_str(&self.emit_table_cell(cell));
                        }
                        out.push_str("</tr>");
                    }
                    out.push_str("</tbody>");
                }
                out.push_str("</table>");
                out
            }
            Block::CodeBlock { lang, content } => {
                let lang_attr = if lang.is_empty() || (self.safe && !is_safe_lang(lang)) {
                    String::new()
                } else {
                    format!(" class=\"language-{}\"", escape_html(lang))
                };
                format!(
                    "<pre><code{lang_attr}>{}</code></pre>",
                    escape_html(content)
                )
            }
            Block::DisplayMath { content } => {
                format!(
                    "<div class=\"math math-display\">\\[{}\\]</div>",
                    escape_html(content)
                )
            }
            Block::HtmlBlock { content } => {
                if self.safe {
                    "<!-- kml: raw HTML block stripped in safe mode -->".to_string()
                } else {
                    content.clone()
                }
            }
        }
    }

    fn emit_table_cell(&mut self, cell: &TableCell) -> String {
        let tag = if cell.header { "th" } else { "td" };
        let mut attrs = String::new();
        if cell.rowspan > 1 {
            attrs.push_str(&format!(" rowspan=\"{}\"", cell.rowspan));
        }
        if cell.colspan > 1 {
            attrs.push_str(&format!(" colspan=\"{}\"", cell.colspan));
        }
        if let Some(align) = cell.align {
            let value = match align {
                TableAlignment::Left => "left",
                TableAlignment::Center => "center",
                TableAlignment::Right => "right",
            };
            attrs.push_str(&format!(" style=\"text-align: {value}\""));
        }
        let inner: String = cell
            .inlines
            .iter()
            .map(|inl| self.emit_inline(inl))
            .collect();
        format!("<{tag}{attrs}>{inner}</{tag}>")
    }

    /// A footnote's note is inline markup. Its href is either the note's own
    /// first link or a separate `(url)`, which links the whole note.
    fn emit_note_body(&mut self, note: &str, href: &str) -> String {
        let inlines = parse_inline(note).unwrap_or_else(|_| {
            vec![Inline::Text {
                content: note.to_string(),
            }]
        });
        let note_hrefs: Vec<&str> = inlines
            .iter()
            .filter_map(|inl| match inl {
                Inline::Link { href, .. } => Some(href.as_str()),
                _ => None,
            })
            .collect();
        let body: String = inlines.iter().map(|inl| self.emit_inline(inl)).collect();
        if href.is_empty() || note_hrefs.contains(&href) {
            return body;
        }
        let safe_href = escape_html(self.render_href(href).as_ref());
        if !note_hrefs.is_empty() {
            // Links can't nest, so a second target follows the note.
            format!("{body} <a href=\"{safe_href}\">{safe_href}</a>")
        } else {
            format!("<a href=\"{safe_href}\">{body}</a>")
        }
    }

    fn emit_inline(&mut self, inline: &Inline) -> String {
        match inline {
            Inline::Text { content } => escape_html(content),
            Inline::LineBreak => "<br>".to_string(),
            Inline::Bold { children } => {
                let inner: String = children.iter().map(|c| self.emit_inline(c)).collect();
                format!("<strong>{inner}</strong>")
            }
            Inline::Italic { children } => {
                let inner: String = children.iter().map(|c| self.emit_inline(c)).collect();
                format!("<em>{inner}</em>")
            }
            Inline::Code { content } => format!("<code>{}</code>", escape_html(content)),
            Inline::InlineMath { content } => {
                format!(
                    "<span class=\"math math-inline\">\\({}\\)</span>",
                    escape_html(content)
                )
            }
            Inline::Link { text, href } => {
                let safe_href = self.render_href(href);
                format!(
                    "<a href=\"{}\">{}</a>",
                    escape_html(safe_href.as_ref()),
                    escape_html(text)
                )
            }
            Inline::Footnote { note, href } => {
                self.footnote_count += 1;
                let num = self.footnote_count;
                format!(
                    "<sup class=\"sn-ref\" id=\"fnref-{num}\">{num}</sup>\
                     <span class=\"sidenote\" id=\"fn-{num}\" role=\"note\">\
                     <span class=\"sn-num\">{num}</span> {}</span>",
                    self.emit_note_body(note, href)
                )
            }
            Inline::Superscript { content } => format!("<sup>{}</sup>", escape_html(content)),
            Inline::Subscript { content } => format!("<sub>{}</sub>", escape_html(content)),
        }
    }
}

impl Default for Emitter {
    fn default() -> Self {
        Self::new()
    }
}
