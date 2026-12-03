//! AST types for Kernel ML / KML (see `spec/implementation.md`).

use crate::wiki::WikiLink;

#[derive(Debug, Clone)]
pub enum Block {
    Heading {
        level: u8,
        id: Option<String>,
        /// Source text, from which the default ID is made.
        text: String,
        inlines: Vec<Inline>,
    },
    Paragraph {
        inlines: Vec<Inline>,
    },
    /// List of items at a single indentation level.
    /// Nested lists appear as `Block::List` entries inside `ListItem.blocks`.
    List {
        /// `true` for `<ol>`, `false` for `<ul>`.
        ordered: bool,
        items: Vec<ListItem>,
    },
    Blockquote {
        blocks: Vec<Block>,
    },
    Table {
        rows: Vec<TableRow>,
        header_rows: usize,
    },
    CodeBlock {
        lang: String,
        content: String,
    },
    DisplayMath {
        content: String,
    },
    HtmlBlock {
        content: String,
    },
}

#[derive(Debug, Clone)]
pub struct ListItem {
    /// Visible marker for ordered lists. `None` for unordered list items.
    pub marker: Option<String>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
}

#[derive(Debug, Clone)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub header: bool,
    pub align: Option<TableAlignment>,
    pub rowspan: usize,
    pub colspan: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlignment {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone)]
pub enum Inline {
    Text { content: String },
    LineBreak,
    Bold { children: Vec<Inline> },
    Italic { children: Vec<Inline> },
    Mark { children: Vec<Inline> },
    Code { content: String },
    InlineMath { content: String },
    Link { text: String, href: String },
    WikiLink { link: WikiLink },
    Footnote { note: Vec<Inline>, href: String },
    Superscript { content: String },
    Subscript { content: String },
}

/// Call `visit` on every internal link in `blocks`, in document order.
pub fn visit_links(blocks: &mut [Block], visit: &mut dyn FnMut(&mut WikiLink)) {
    for block in blocks {
        match block {
            Block::Heading { inlines, .. } | Block::Paragraph { inlines } => {
                visit_inline_links(inlines, visit);
            }
            Block::List { items, .. } => {
                for item in items {
                    visit_links(&mut item.blocks, visit);
                }
            }
            Block::Blockquote { blocks } => visit_links(blocks, visit),
            Block::Table { rows, .. } => {
                for cell in rows.iter_mut().flat_map(|row| &mut row.cells) {
                    visit_inline_links(&mut cell.inlines, visit);
                }
            }
            Block::CodeBlock { .. } | Block::DisplayMath { .. } | Block::HtmlBlock { .. } => {}
        }
    }
}

pub fn visit_inline_links(inlines: &mut [Inline], visit: &mut dyn FnMut(&mut WikiLink)) {
    for inline in inlines {
        match inline {
            Inline::WikiLink { link } => visit(link),
            Inline::Bold { children } | Inline::Italic { children } | Inline::Mark { children } => {
                visit_inline_links(children, visit);
            }
            Inline::Footnote { note, .. } => visit_inline_links(note, visit),
            Inline::Text { .. }
            | Inline::LineBreak
            | Inline::Code { .. }
            | Inline::InlineMath { .. }
            | Inline::Link { .. }
            | Inline::Superscript { .. }
            | Inline::Subscript { .. } => {}
        }
    }
}

/// The text a reader sees, without markup or footnotes.
pub fn plain_text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Text { content }
            | Inline::Code { content }
            | Inline::InlineMath { content }
            | Inline::Superscript { content }
            | Inline::Subscript { content } => content.clone(),
            Inline::LineBreak => " ".to_string(),
            Inline::Bold { children } | Inline::Italic { children } | Inline::Mark { children } => {
                plain_text(children)
            }
            Inline::Link { text, .. } => text.clone(),
            Inline::WikiLink { link } => link.label.clone().unwrap_or_else(|| link.default_text()),
            Inline::Footnote { .. } => String::new(),
        })
        .collect()
}
