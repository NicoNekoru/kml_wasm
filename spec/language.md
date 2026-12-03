# Intro
We are designing a markup language that is designed for technical blogposts which will eventually be compiled into html. Technical blogposts have some minimal kinds of actual rich text formatting -- code, bold, italics, lists, hyperlinks, and footnotes -- but might also include math display environments via tex as well as potentially interactive canvases or embeded iframes.

# Parsing Model
1. Parsing is two-phase:  
   a. **Block phase** – recognises block constructs (headings, lists, code fences, display-math, raw HTML blocks, iframe blocks).  
   b. **Inline phase** – runs inside paragraphs only; code and math suppress all further inline parsing.  
2. A paragraph is any sequence of lines terminated by **two consecutive newlines** or the macro `\n`.  
   - `\n` expands to `<br>` and **does not** end the paragraph.  
   - `\n\n` (or blank line) ends the paragraph and starts a new one.  
3. Indentation is **strict after the first nested list**:  
   - The first indented list item sets the file-wide indent unit (tab, 2-spaces, 4-spaces, …).  
   - Any later inconsistent indentation is a compile-time error.  
4. Macro expansion is a single pass after pre-lexing and before block/inline parsing.
   - Document macros use `\name`; they **do not** expand inside math regions.  
   - Math regions are identified **before** macro expansion by a fast pre-lexer that only looks for unescaped `$...$`, `$$...$$`, `\(...\)`, `\[...\]`.
   - Inside math, only TeX macros (loaded from sty files) are recognised.  

# Syntax
All of these will be given in some regular expression, since it is an easy way to represent the specific pattern. This does not necessarily imply that parsing should be done via regular expression

## Escapes

In normal text, a backslash escapes the next delimiter character. The backslash is removed and the next character is emitted literally. Escape handling is based on an odd number of immediately preceding backslashes: `\$` is a literal dollar sign, while `\\$...$` leaves the dollar sign active because the dollar is preceded by two backslashes.

Escapable inline characters are `\`, `$`, `*`, `=`, `` ` ``, `[`, `]`, `^`, `_`, `{`, `}`, `(`, `)`, `<`, `>`, `|`, and `.`.

Important cases:
- `\$50` renders as `$50` and does not start inline math.
- `\\n` renders as the literal text `\n`; unescaped `\n` expands to `<br>`.
- `[label]` is ordinary text unless it is immediately followed by `(url)`.
- `[label](url)` is a hyperlink. To write literal link-shaped text, escape the closing bracket: `[label\](url)`.
- `A\. Turing` and `12\) twelve` are ordinary text; without the escape they start an ordered list.
- `\[` and `\]` are display-math delimiters, not the preferred way to write literal brackets. Use plain brackets for ordinary text, or `\\[` / `\\]` if the literal backslash-bracket sequence is required.

* /\*(.+?)\*/ -- (*text*) for italics.
* /\*\*(.+?)\*\*/ -- (**text**) for bold.
    - Bold may contain italics; italics may contain bold.  
    - Chronological left-to-right tokenisation; longest delimiter wins.  
    - A run of asterisks closes the innermost open emphasis first, then opens new emphasis with the rest. `***text***` is bold and italic, `**bold *italic***` and `*italic **bold***` close both, and after an opening `***` either one may close first.
    - Asterisks inside code, math, links, and footnotes are not emphasis delimiters.
    - Unbalanced delimiters are a compile-time error, reported at the unclosed delimiter.  
* /==(.+?)==/ -- (==text==) for highlighted text, emitted as `<mark>`.
    - The opening `==` must be directly followed by text and the closing `==` directly preceded by it, so `a == b` is not a highlight.
    - Highlights may contain bold, italics, code, math, links, and footnotes, and may appear inside bold and italics.
    - Unlike `*`, a `==` without a partner is not an error, because `==` is also ordinary text (`x==y`). It is emitted as written. A `==` whose partner is on the other side of a bold or italic delimiter counts as unpartnered: `**==a** b==`.
    - Only a run of exactly two `=` is a delimiter; `===` is text. Write `\==` for a literal `==`.
* /^(#{1,6}) / -- repeated hashes select heading levels 1 through 6 (`# text`, `## text`, …, `###### text`).
    * /^#\[(\d+)\]/ -- `#[n] text` remains an explicit form for an n-th level heading.
    - Optional explicit ID: `### text {#id}` or `#[3] text {#id}`.
* /^\s*- / -- (- text) at the start of the line for unordered list
    * /^\s*(\d{1,3}|[A-Za-z]|[ivx]+|[IVX]+)[.)] / -- visible ordered markers such as `1.`, `2)`, `a.`, or `iv)` infer their numeric, alphabetic, or roman continuation template.
        * Letters beyond the first must form a roman numeral. Words (`etc.`), years (`1995.`), and other longer counters are ordinary text; use an explicit marker such as `=[1995]` to number an item that way.
        * Escape the suffix to keep a line that does match as text: `A\. Turing`, `12\) twelve`.
    * /^\s*= / -- (`= text`) for an ordered-list item that continues the current marker template. If it starts a new ordered list, it uses arabic markers beginning at `1.`.
    * /^\s*=\[(.+?)\] / -- explicit ordered-list marker template. Simple shorthands are `=[1]`, `=[a]`, `=[A]`, `=[i]`, `=[I]`, and suffix forms such as `=[a)]`; bare shorthands default to a trailing dot.
    * A colon supplies the starting value for the template: `=[1:4]` renders `4.`, `=[a:i]` renders `i.`, and `=[a):i]` renders `i)`.
    * Verbose labels must use exactly one counter slot to avoid ambiguity: `=[Problem {a}:i]` renders `Problem i`, then bare `=` continues as `Problem j`. Slots are `{1}`, `{a}`, `{A}`, `{i}`, and `{I}`.
    * Explicit and inferred markers update the continuation state for later bare `=` items. This supports gaps and style switches inside one semantic ordered list: `3) third` followed by `= fourth` renders `4)`.
    * NOTE: List depth is determined by the file-wide indent unit set at the first nested list.
    * NOTE: For some level of list depth, that number of tabs/spaces is treated as the start of the line. This means that we can next code blocks, lists, math environments, etc. within some list level.
* /^\s*> / -- (`> text`) for blockquotes.
    - Each quoted line strips one `>` marker and an optional following space, then the stripped content is parsed as a fresh block list.
    - Nested blockquotes are just repeated quote markers: `> > quoted`.
    - Code fences, lists, headings, tables, and display math are legal inside blockquotes. For quoted code fences, the opening and closing fence must be quoted at the same depth; after quote stripping, normal code-block indentation trimming applies.
* Markdown tables use pipe-delimited rows and a dash delimiter row: `| H1 | H2 |\n| --- | --- |\n| A | B |`.
    - Delimiter cells may use `:---`, `:---:`, or `---:` for left, center, and right alignment.
    - Multiple rows before the delimiter row are emitted as header rows.
    - A one-column table needs both outer pipes on every row, including the delimiter row: `| H |\n| --- |\n| A |`.
    - Inline parsing runs inside table cells. Pipes inside inline code and math do not split cells: `| $|x|$ |` is one cell. Escape other table pipes as `\|`.
    - `\|` is a plain `|` anywhere in a cell, code and math included, so write a norm as `\Vert x \Vert` there.
    - A cell containing only `>` or `<` merges into the visible cell to its left; a cell containing only `^` merges into the visible cell above it. Use `\>`, `\<`, or `\^` for literal markers.
    - Merge markers must describe a rectangular HTML span. Non-rectangular spans are compile errors.
    - A column whose cells are all dashes, e.g. `-`, is a vertical header separator. The separator column is omitted; body cells to its left are emitted as row headers.
* /(`)+(.+?)\1/ -- (`text` or ``text``) for code/inline monospaced
    * The closing run has exactly as many backticks as the opening run, so shorter and longer runs can appear inside: ``` ``a ` b`` ``` contains a backtick.
    * Inside double backticks, one space of padding on each side is dropped, so `` `` `code` `` `` renders as `` `code` ``.
    * Inside single backticks, `` \` `` renders as a backtick.
* /```(.*?)\n((.|\n)+?)\n``` -- (```code \n text \n ```) for multiline code/monospaced formatted according to the code language (hljs)
    * NOTE: If the code block "```" starts at some indentation, then the rendered code should trim that much internal indentation as well, unlike existing code blocks/verbatim/minted environments in md and latex.
    * NOTE: Closing fence must match the indentation of the opening fence.
* /\[(.+?)\]\(.*?\)/ -- ([link](href)) for hyperlinks
    - URLs may contain literal parentheses; unmatched closing parentheses are **kept** in the URL (author must encode if full match is desired).  
    - Plain brackets without a following URL, e.g. `[label]`, are normal text.
    - Escape the closing bracket for literal link-shaped text: `[label\](href)`.
* /\[\[(.+?)\]\]/ -- ([[page]]) for internal links. **Off by default**; see [Internal links](#internal-links).
* /\^\{(.*?)\}/ -- (text^{sup}) for superscript
* /\_\{(.*?)\}/ -- (text_{sub}) for subscript
    - Braces must be balanced; `\{` and `\}` are allowed.  
* /\^\[(.*?)\]\((.*?)\)/ -- (text^[note](url)) for footnotes/citations
    * NOTE: Citations automatically order/enumerate
    * NOTE: The note is inline markup. A separate `(url)` links the whole note; without one, links inside the note stand on their own.
    * NOTE: Each note is emitted right after its superscript as `<span class="sidenote">`. The site floats it into the margin beside the line on wide screens and shows it as a block under the line on narrow ones. There is no end-of-document list.
    * NOTE: Perhaps we will use a proper bibliography with bibtex citation formats later on.
* /\\\((.*?)\\\)|\$(.*?)\$/ -- (\(text\) or $text$) for inline math environments
    - Inline math is line-scoped. Its closing `$` or `\)` must occur before the
      next line break; otherwise compilation fails at the opening delimiter.
    - The first unescaped closing delimiter ends the formula, whatever follows it, so formulas may be adjacent: `$f$ $g$` and `$f$$g$`.
* /\\\[((.|\n)*?)\\\]|\$\$((.|\n)*?)\$\$/ -- (\[ \n text\] or $$text\n$$) for display math environments
    - Display math is a block; its bounding box inherits the indentation of its opening delimiter.  
    - Content may start on the opening delimiter's line and end on the closing delimiter's line.
    - A display-math span may appear inside paragraph text; it splits the surrounding text into paragraph/display/paragraph blocks.
    - Display math cannot appear in table cells or on a list item's marker line; put it on its own indented line in the item.
* /\(\w+) / -- (\macro) for document macros
    - Expanded only outside math; inside math, only TeX macros are recognised.  
* /\n\n|\\n/ -- (\n\n) for newlines
    - `\n` is a literal `<br>` and does **not** end the paragraph.

# Latex
For the math parsing, we effectively only care about things within latex math environments. Yes, we need to write logic to parse the bare minimum latex commands to load any sty file (latex.ltx), however we do not need to care about non-math things i.e. no `align`, yes `aligned`. We only need to parse the sty files into a modular/reusable format once per sty file, then use that modular extension for compilation for future documents. 

Again, we compile these to HTML. Mathjax chooses to do this by parsing as svgs, which can allow copy paste with annotation and carefully used user-select. However, we should consider that this may not be optimal.

# HTML
Using explicit HTML is allowed. No sanitisation is performed in the default mode; trust level is the same as raw HTML.

## Raw HTML fence (compiler)
A block starting with a line `:::html` and closed by a line containing only `:::` passes the inner lines through verbatim into the HTML output (no escaping). Use this for trusted embeds—for example a `<div class="kml-playground-embed" data-kml-default-b64="…">` marker that the site hydrates with the live KML editor (see project README).

## Safe mode
Callers rendering untrusted KML can opt into safe mode via `compile_safe` (and `LiveCompiler.new_safe()` for the stateful renderer). Safe mode:

- Replaces the contents of `:::html` raw HTML blocks with a stripped-out marker comment.
- Restricts `[text](url)` and `^[note](url)` link/footnote schemes to an allowlist (`http`, `https`, `mailto`, `tel`, `ftp`, `ftps`, `sms`) plus fragment, query, absolute-path, and protocol-relative URLs. Disallowed schemes (e.g. `javascript:`, `data:`, `vbscript:`) collapse to an empty `href`.
- Drops the `class="language-…"` attribute on code fences whose language identifier contains anything outside `[A-Za-z0-9._+-]`.

Safe mode only changes emission; the parser and AST are identical between modes, so the live renderer's chunk cache stays valid if a host toggles safety per-compiler instance. The lang attribute is HTML-escaped in both modes.

# Internal links
Internal links connect documents by name, as in a wiki. They are opt-in: the host turns them on with the `wiki_links` option (`wikiLinks` in JavaScript). When the option is off, `[[...]]` is ordinary text.

| Source | Links to | Shows |
| --- | --- | --- |
| `[[Page]]` | the page | `Page` |
| `[[Page\|label]]` | the page | `label` |
| `[[Page#Part]]` | a heading on the page | `Page > Part` |
| `[[Page#Part#Detail]]` | a heading under another heading | `Page > Part > Detail` |
| `[[#Part]]` | a heading in this document | `Part` |

(The `\|` above is only there because the example is in a table. Both `|` and `\|` work inside a KML table.)

Writing them:
- A link must close on the line it opens on, cannot contain `[`, and needs a page or a heading. Anything else is text.
- Spaces around each part are dropped. Escape `|`, `#`, or `]` to use it in a part: `[[C\#]]`.
- The label is plain text, like the text of `[label](url)`.
- Inside code and math, `[[...]]` is not a link. To write one literally elsewhere, escape a closing bracket: `[[Page\]]`.
- Links work wherever inline markup does, including headings, table cells, and footnotes. Right after `^`, a bracket still opens a footnote.
- `![[...]]` is not a link. It is emitted as plain text so that the host can turn it into an embed. Write `\![[Page]]` for an exclamation mark followed by a link.

Where they go:
- The host can pass a **resolver**, a function that gets the page and the heading and returns a URL, optionally with the text to show. It returns nothing if there is no such page.
- Without a resolver, the page name becomes a relative URL: `[[My Page]]` goes to `My%20Page`.
- The last heading is added to the URL as a fragment, made the same way as heading IDs. If the resolver's URL already contains `#`, it is used as is. Heading IDs are made from the heading's source, so a link to `# My **Part**` on another page must be written `[[Page#My **Part**]]`. An explicit `{#id}` avoids this: `[[Page#id]]`.
- `[[#Part]]` never reaches the resolver. It matches a heading in the same document by ID or by visible text, ignoring case.
- In safe mode, a resolved URL must pass the same scheme check as other links.

What they become:

```html
<a class="wikilink" href="/page#part" data-target="Page" data-heading="Part">Page &gt; Part</a>
<a class="wikilink wikilink-unresolved" data-target="Missing">Missing</a>
```

The second form has no `href`. It is used when the resolver returns nothing, when `[[#Part]]` matches no heading, or when safe mode rejects the URL. `data-target` is empty for `[[#Part]]`.

# Parsing
If there is invalid syntax or a parsing error, do not try to error correct. Fail quickly. Whether the HTML be invalid, or the tex be invalid, fail to compile.

Compilation order:
1. Pre-lex to identify math/code regions.
2. Expand document macros (top-to-bottom, no recursion).
3. Block-phase parsing.
4. Inline-phase parsing inside paragraphs.
5. Math rendering (external WASM).
6. Final HTML emission.
