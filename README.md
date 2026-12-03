# Kernel ML (KML) parser

Canonical Rust implementation of **Kernel ML** (KML). The package exposes a native compiler API and a WASM build for browser clients. It emits body-only HTML snippets, leaving full-page rendering, styling, sanitisation policy, and MathJax loading to the host application.

The KML language spec, implementation notes, tests, and showcase fixture are vendored in [`spec/`](spec/), so the crate can be cloned, tested, and built without relying on sibling directories.

## Prerequisites

- [Rust](https://www.rust-lang.org/) and `cargo`
- [`wasm-pack`](https://rustwasm.github.io/wasm-pack/) for WASM builds

## Native compiler

```bash
cargo run --bin compile_kml -- path/to/file.kml
# or:
cat path/to/file.kml | cargo run --bin compile_kml
```

Add `--safe` for untrusted input, or `--wiki-links` to turn on [internal links](#internal-links).

The command prints the compiled body HTML snippet to stdout and reports compile errors with line, column, and byte offset diagnostics.

## Linter

`kml-lint` validates a file without emitting HTML and reports the original
source line, column, caret, expected delimiter, and a corrective hint:

```bash
cargo run --bin kml-lint -- path/to/file.kml
cargo run --bin kml-lint -- --json path/to/file.kml
```

Pass `--wiki-links` if the host turns internal links on.

The JSON form is intended for editor integrations. Inline math is line-scoped,
so a missing `$` or `\)` is reported at its opening delimiter instead of being
incorrectly paired with a later display-math block.

## Rust API

```rust
let html = kml_wasm::compile_inner("# Title")?;
let safe = kml_wasm::compile_inner_safe(untrusted_source)?;
```

Use `compile_inner(source)` from native Rust code when you want a `Result<String, CompileError>`. Use `compile_inner_safe(source)` for KML from untrusted sources — it strips raw `:::html` blocks, allowlists link URL schemes, and validates code-fence language identifiers. See [`spec/language.md`](spec/language.md#safe-mode) for the full safe-mode contract.

## Internal links

`[[Page]]`, `[[Page#Heading]]`, and `[[Page|label]]` link documents by name, which is what a wiki or an Obsidian-style notebook needs. They are **off by default**: without the option, `[[...]]` is ordinary text. The full syntax is in [`spec/language.md`](spec/language.md#internal-links).

The compiler does not know which pages exist. The host tells it with a resolver. Return a URL, or a URL and the text to show, or nothing if there is no such page. Without a resolver, the page name becomes a relative URL.

```rust
use kml_wasm::{compile_with, find_wiki_links, CompileOptions};

let options = CompileOptions { wiki_links: true, ..Default::default() };
let html = compile_with(source, options, Some(&|target, _heading| {
    pages.get(target).map(|page| page.url.as_str().into())
}))?;

// For backlinks, a link graph, or renaming a page:
for link in find_wiki_links(source)? {
    println!("{} at {:?}", link.target, link.range); // byte range in `source`
}
```

```ts
import { compile, LiveCompiler, wiki_links } from 'kml_wasm'

const options = {
  wikiLinks: true,
  resolveLink: (target, heading) => {
    const page = pages.get(target)
    return page && { href: page.url, text: page.title }
  },
}
const html = compile(source, options)
const live = new LiveCompiler(options)

wiki_links(source) // [{ target, heading, label, from, to }]
```

- `resolveLink` must answer right away, so look pages up before compiling. An error it throws is thrown from `compile`.
- `LiveCompiler` asks the resolver again on every `render`, so a link updates once its page exists. The resolver must not use that same `LiveCompiler`.
- `from` and `to` count UTF-16 units, so `source.slice(from, to)` is the link.
- Links are emitted as `<a class="wikilink" href data-target data-heading>`. A link to a missing page also has the class `wikilink-unresolved`, and no `href`.
- `![[...]]` is left as text for the host to turn into an embed.

## WASM build

```bash
rustup target add wasm32-unknown-unknown
wasm-pack build --target bundler
```

Output is written to `pkg/` (`kml_wasm.js`, `kml_wasm_bg.wasm`, and package metadata). `pkg/` is generated and intentionally ignored by git.

Browser/bundler usage:

```ts
import init, { compile, compile_safe } from 'kml_wasm'

await init()
const html = compile('# Title')
const safeHtml = compile_safe(untrustedSource) // same as compile(source, { safe: true })
```

`compile(source, options)` and `new LiveCompiler(options)` accept the options `safe`, `wikiLinks`, and `resolveLink`. All are optional.

For interactive editors, use the stateful `LiveCompiler` export. It keeps parsed
AST blocks for unchanged top-level chunks and re-emits the full document so
global output such as footnote numbering remains correct.

```ts
import init, { LiveCompiler } from 'kml_wasm'

await init()
const compiler = new LiveCompiler()
const html = compiler.render(source)
const stats = JSON.parse(compiler.stats_json())

// Or, for untrusted input:
const safeCompiler = LiveCompiler.new_safe()
const safeHtml = safeCompiler.render(source)
```

Host applications can consume the generated package through a file dependency, a workspace package, a published package, or by serving the generated files from a public assets directory.

## KML spec

- [`spec/language.md`](spec/language.md): user-facing syntax and parsing model.
- [`spec/implementation.md`](spec/implementation.md): compiler pipeline notes.
- [`spec/tests.md`](spec/tests.md): language behavior test notes.
- [`spec/showcase.kml`](spec/showcase.kml): canonical showcase fixture used by tests.

## Tests

```bash
cargo test
```

## Troubleshooting

- **`linker wasm-ld not found` / missing WASM target:** Run `rustup target add wasm32-unknown-unknown`. If you use Homebrew Rust instead of Rustup, see the wasm-pack documentation for non-rustup setups.
- **Host app cannot import `kml_wasm`:** Build the WASM package first with `wasm-pack build --target bundler`, then point the host dependency or alias at the generated `pkg/` directory.
