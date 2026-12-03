```
Source text
    │
    ▼
┌─────────────┐
│  Pre-lexer  │  Identifies math/code region boundaries only.
│             │  Output: source text annotated with region types.
└─────────────┘
    │
    ▼
┌──────────────────┐
│  Macro expander  │  Textual substitution, top-to-bottom.
│                  │  Skips annotated math/code regions.
└──────────────────┘
    │
    ▼
┌──────────────────┐
│   Block parser   │  Consumes lines. Produces block-level AST nodes.
│                  │  Handles indentation, fences, headings, lists.
│                  │  Math/code blocks are opaque leaf nodes at this stage.
└──────────────────┘
    │
    ▼
┌───────────────────┐
│   Inline parser   │  Runs over paragraph text nodes only.
│                   │  Left-to-right, stack-based.
│                   │  Produces inline AST nodes.
└───────────────────┘
    │
    ▼
┌────────────────────┐
│   Math renderer    │  Walks AST, finds math leaf nodes, calls WASM.
│                    │  Replaces opaque nodes with rendered output.
└────────────────────┘
    │
    ▼
┌──────────────────┐
│   HTML emitter   │  Walks final AST, emits HTML string.
│                  │  Resolves footnote numbering, heading IDs, labels.
└──────────────────┘
    │
    ▼
HTML output
```

# Pre-lexer

Single forward scan over the raw source characters. At each character, `match_region` checks for an opening delimiter and, if there is one, finds its closing delimiter; the scan then continues after the region. The inline parser, table row splitter, and display-math splitter call the same `match_region`, so every stage agrees on where code and math end. Outputs a flat list of annotated spans:

```text
Span { start: usize, end: usize, kind: SpanKind }
```

where `SpanKind ∈ { Normal, MathInline, MathDisplay, CodeInline, CodeDisplay }`.

Key rules:
- Code delimiters take priority over math delimiters (checked first).
- Regions do not nest: nothing inside a region opens another.
- Opening and closing delimiters only count when they are unescaped. Escaping is defined by an odd number of immediately preceding backslashes.
- Inline code closes at a run of exactly as many backticks as opened it.
- Unmatched delimiters -> immediate compile error with position.

---

# Macro Expander

Iterates over the span list from the pre-lexer. For `Normal` spans only, performs a single top-to-bottom linear scan, maintaining a macro table built up as macros are encountered. Each macro definition is consumed and added to the table; each macro invocation is replaced with its expansion text. Non-normal spans are passed through verbatim.

Key rules:
- Macro table is append-only and ordered.
- A macro may only reference macros defined strictly before it.
- Expansion is single-depth textual substitution — no re-scanning of expanded text.
- Normal-span macro expansion is escape-aware: unescaped `\n` becomes `<br>`, while `\\n` remains literal text.
- Output is a new source string with the same span annotations adjusted for any length changes.

---

# Block Parser

Consumes the post-expansion source line by line. Maintains an indentation stack. Produces a tree of block nodes.

```text
Block =
  | Heading { level, id, text, inlines }
  | Paragraph { inlines }
  | List { ordered, items: [ListItem] }
  | ListItem { marker, blocks: [Block] }
  | Blockquote { blocks: [Block] }
  | Table { rows: [TableRow], header_rows }
  | CodeBlock { lang, content }
  | DisplayMath { content }
  | HtmlBlock { content }
  | FrontMatter { content }
```

Algorithm:
1. If first line is `---`, consume until closing `---` as frontmatter.
2. For each line, determine its indent level against the indent stack.
3. Dispatch to sub-parsers based on the line's leading token or row shape (`#`, `-`, an inferred ordered marker such as `1.`, `>`, table rows, ` ``` `, `$$`, `\[`, or plain text).
4. Paragraph accumulates lines until a blank line or block-level token is encountered.
5. List items push/pop the indent stack as depth changes.
6. Ordered list parsing maintains a per-list marker state. Visible markers such as `1.`, `c)`, or `iv.` infer a counter template. Explicit markers such as `=[4]`, `=[a:i]`, `=[a):i]`, or `=[Problem {a}:i]` do the same with additional control. Bare `=` renders the current template at the next value; at list start it defaults to arabic `1.`.
7. Code and math blocks are consumed as opaque content — no further parsing inside them at this stage.
8. Table parsing recognizes pipe-delimited Markdown rows with a dash delimiter row. Rows before the delimiter are table headers; multiple pre-delimiter rows create multi-row headers. Delimiter colons set per-column alignment. Cells split at unescaped pipes outside code and math regions. A row with one cell counts as a table row only if it has both outer pipes.
9. Table cell merge markers are resolved during block parsing. `>` and `<` extend the visible cell to the left, and `^` extends the visible cell above. Escaped `\>`, `\<`, and `\^` remain literal content. The resolved span grid must be rectangular, otherwise parsing fails.
10. A dash-only column across table rows is treated as a vertical header separator. The separator column is omitted, and body cells to its left are emitted as row header cells.
11. Paragraph text is split around unescaped `$$...$$` and `\[...\]` display-math spans. Text before and after the span becomes paragraph blocks.
12. Blockquotes strip one `>` marker and an optional following space from each quoted line, then recursively run block parsing on the stripped content. This is why `> > > ```lang` works: each quote layer removes one marker, then the code fence is parsed normally with its raw content padding stripped by the code-block parser.
13. Every error and every internal link carries byte offsets into the text it was parsed from. The block parser maps them through joined lines, stripped quote markers, and unescaped table pipes to the expanded source, and the macro map takes them from there to the original source.

---

# Inline Parser

Runs over paragraph, heading, table cell, and footnote text while blocks are parsed. Left-to-right character scan with an explicit stack.

```text
Inline =
  | Text { content }
  | Bold { children: [Inline] }
  | Italic { children: [Inline] }
  | Mark { children: [Inline] }
  | Code { content }
  | InlineMath { content }
  | Link { text, href }
  | WikiLink { target, heading, label, range }
  | Footnote { note: [Inline], href }
  | Superscript { content }
  | Subscript { content }
```

Algorithm:
1. Scan left to right, tokenizing unescaped delimiters (`**`, `*`, `==`, `` ` ``, `$`, `\(`, `[`, `^{`, `_{`).
2. Emphasis keeps a stack of open frames, at most one bold, one italic, and one mark. A run of `*` closes the top frame first, then opens frames with what is left, bold before italic.
3. `***` opens bold and italic together; if bold closes first, the two frames swap so that italic is the outer one.
4. If a closing token matches a frame below the top -> compile error at the top frame.
5. If end of input with non-empty stack -> compile error at the first open frame.
6. Mark frames never cause an error. `==` closes a mark only if it is the top frame; otherwise it is text. A mark frame that is on top when a bold or italic frame below it closes, or that is still open at the end, is turned back into `==` and its children.
7. Code, math, links, footnotes, and sup/sub are consumed whole, so nothing inside them opens or closes emphasis.
8. Internal links are matched by `WikiLink::match_at` only when `Syntax::wiki_links` is set. The table row splitter calls it too, so a pipe in a link does not split a cell.
9. Headings and footnotes fall back to plain text if their inline markup is invalid.
10. Escaped delimiters are emitted as text with the escape backslash removed. Plain `[label]` is text; only `[label](url)` emits a link. Literal link-shaped text is written by escaping the closing bracket: `[label\](url)`.

---

# Math Renderer

Walks the AST looking for `DisplayMath`, `InlineMath`, and `CodeBlock` nodes. For math nodes, calls the WASM renderer synchronously with the raw content string. Replaces the node in-place with a `RenderedMath { html: string }` node. Errors from the WASM renderer propagate as compile errors.

---

# HTML Emitter

Single recursive AST walk. It keeps:
- `headings` — the ID and visible text of every heading, collected before the walk so that `[[#heading]]` can point forward. Only filled when internal links are on.
- `footnote_count` — footnotes are numbered in order of encounter and each note is emitted in place, right after its superscript, as a `.sidenote` span.

Internal links are resolved here, not in the parser. The live renderer therefore reuses its parsed chunks and still asks the resolver about every link on each render.

Emission rules are straightforward node-to-tag mappings. Frontmatter metadata becomes the appropriate `<meta>` tags.

---

# Options

`CompileOptions { safe, wiki_links }` is plain data that a host passes to `compile_with`, `lint_with`, or `LiveCompilerInner::with_options`. Its default is plain KML.

- `safe` only affects the emitter.
- `wiki_links` affects the parser, which sees it as `Syntax`, and the emitter.

`find_wiki_links` parses a document with internal links on and returns each link with its byte range in the original source. `src/wasm.rs` holds everything that faces JavaScript: option objects, resolver callbacks, and UTF-16 ranges.
