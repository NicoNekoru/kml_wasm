//! HTML emitter: walk AST and emit HTML.
//! Math nodes emitted as \( \) / \[ \] for client-side MathJax.

use crate::ast::{plain_text, Block, Inline, TableAlignment, TableCell};
use crate::options::CompileOptions;
use crate::wiki::{LinkResolver, ResolvedLink, WikiLink};
use std::borrow::Cow;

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

/// The fragment that a heading, or a link to one, gets from its text.
fn heading_slug(text: &str) -> String {
    let spaced: String = text
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == ' ' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let slug = spaced.split_whitespace().collect::<Vec<_>>().join("-");
    if slug.is_empty() {
        "heading".to_string()
    } else {
        slug
    }
}

fn heading_id<'a>(id: Option<&'a str>, text: &str) -> Cow<'a, str> {
    match id {
        Some("") => Cow::Borrowed("heading"),
        Some(id) => Cow::Borrowed(id),
        None => Cow::Owned(heading_slug(text)),
    }
}

/// A heading that a `[[#link]]` in the same document can point to.
struct HeadingTarget {
    id: String,
    text: String,
}

fn collect_headings(blocks: &[Block], headings: &mut Vec<HeadingTarget>) {
    for block in blocks {
        match block {
            Block::Heading {
                id, text, inlines, ..
            } => headings.push(HeadingTarget {
                id: heading_id(id.as_deref(), text).into_owned(),
                text: plain_text(inlines).to_lowercase(),
            }),
            Block::Blockquote { blocks } => collect_headings(blocks, headings),
            Block::List { items, .. } => {
                for item in items {
                    collect_headings(&item.blocks, headings);
                }
            }
            _ => {}
        }
    }
}

/// Every link in `inlines`: its URL, or `None` for an internal link.
fn link_hrefs(inlines: &[Inline]) -> Vec<Option<&str>> {
    inlines
        .iter()
        .flat_map(|inline| match inline {
            Inline::Link { href, .. } => vec![Some(href.as_str())],
            Inline::WikiLink { .. } => vec![None],
            Inline::Bold { children } | Inline::Italic { children } | Inline::Mark { children } => {
                link_hrefs(children)
            }
            _ => Vec::new(),
        })
        .collect()
}

pub struct Emitter<'a> {
    options: CompileOptions,
    resolver: Option<&'a LinkResolver<'a>>,
    /// Footnotes emitted so far; numbers run in document order.
    footnote_count: usize,
    headings: Vec<HeadingTarget>,
}

impl<'a> Emitter<'a> {
    pub fn new(options: CompileOptions, resolver: Option<&'a LinkResolver<'a>>) -> Self {
        Self {
            options,
            resolver,
            footnote_count: 0,
            headings: Vec::new(),
        }
    }

    fn render_href<'h>(&self, href: &'h str) -> Cow<'h, str> {
        if self.options.safe {
            Cow::Owned(sanitize_url(href))
        } else {
            Cow::Borrowed(href)
        }
    }

    pub fn emit_html(&mut self, blocks: &[Block], _frontmatter: Option<&str>) -> String {
        self.footnote_count = 0;
        self.headings.clear();
        if self.options.wiki_links {
            collect_headings(blocks, &mut self.headings);
        }
        blocks
            .iter()
            .map(|b| self.emit_block(b))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn emit_block(&mut self, block: &Block) -> String {
        match block {
            Block::Heading {
                level,
                id,
                text,
                inlines,
            } => {
                let id = heading_id(id.as_deref(), text);
                let inner = self.emit_inlines(inlines);
                format!("<h{level} id=\"{}\">{inner}</h{level}>", escape_html(&id))
            }
            Block::Paragraph { inlines } => {
                format!("<p>{}</p>", self.emit_inlines(inlines))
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
                let lang_attr = if lang.is_empty() || (self.options.safe && !is_safe_lang(lang)) {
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
                if self.options.safe {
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
        let inner = self.emit_inlines(&cell.inlines);
        format!("<{tag}{attrs}>{inner}</{tag}>")
    }

    /// A footnote's note is inline markup. Its href is either the note's own
    /// first link or a separate `(url)`, which links the whole note.
    fn emit_note_body(&mut self, note: &[Inline], href: &str) -> String {
        let body = self.emit_inlines(note);
        let note_hrefs = link_hrefs(note);
        if href.is_empty() || note_hrefs.contains(&Some(href)) {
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

    /// Where an internal link goes, or `None` if it goes nowhere.
    fn resolve(&self, link: &WikiLink) -> Option<ResolvedLink> {
        let heading = link.last_heading();
        if link.target.is_empty() {
            return self.heading_fragment(heading?).map(ResolvedLink::from);
        }
        let mut resolved = match self.resolver {
            Some(resolver) => resolver(&link.target, link.heading.as_deref())?,
            None => link.default_href().into(),
        };
        if let Some(heading) = heading.filter(|_| !resolved.href.contains('#')) {
            resolved.href.push('#');
            resolved.href.push_str(&heading_slug(heading));
        }
        resolved.href = self.render_href(&resolved.href).into_owned();
        Some(resolved).filter(|resolved| !resolved.href.is_empty())
    }

    /// Find a heading of this document by its ID or its text.
    fn heading_fragment(&self, heading: &str) -> Option<String> {
        let text = heading.to_lowercase();
        let slug = heading_slug(heading);
        self.headings
            .iter()
            .find(|target| target.id == heading || target.text == text)
            .or_else(|| self.headings.iter().find(|target| target.id == slug))
            .map(|target| format!("#{}", target.id))
    }

    fn emit_wiki_link(&self, link: &WikiLink) -> String {
        let resolved = self.resolve(link);
        let mut attrs = match &resolved {
            Some(ResolvedLink { href, .. }) => {
                format!("class=\"wikilink\" href=\"{}\"", escape_html(href))
            }
            None => "class=\"wikilink wikilink-unresolved\"".to_string(),
        };
        attrs.push_str(&format!(" data-target=\"{}\"", escape_html(&link.target)));
        if let Some(heading) = &link.heading {
            attrs.push_str(&format!(" data-heading=\"{}\"", escape_html(heading)));
        }
        let text = link
            .label
            .clone()
            .or_else(|| resolved.and_then(|resolved| resolved.text))
            .unwrap_or_else(|| link.default_text());
        format!("<a {attrs}>{}</a>", escape_html(&text))
    }

    fn emit_inlines(&mut self, inlines: &[Inline]) -> String {
        inlines
            .iter()
            .map(|inline| self.emit_inline(inline))
            .collect()
    }

    fn emit_inline(&mut self, inline: &Inline) -> String {
        match inline {
            Inline::Text { content } => escape_html(content),
            Inline::LineBreak => "<br>".to_string(),
            Inline::Bold { children } => {
                format!("<strong>{}</strong>", self.emit_inlines(children))
            }
            Inline::Italic { children } => {
                format!("<em>{}</em>", self.emit_inlines(children))
            }
            Inline::Mark { children } => {
                format!("<mark>{}</mark>", self.emit_inlines(children))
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
            Inline::WikiLink { link } => self.emit_wiki_link(link),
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
