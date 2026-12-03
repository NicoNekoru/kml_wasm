//! The JavaScript API.

use crate::json::{json_optional_string, json_string};
use crate::wiki::{LinkResolver, ResolvedLink};
use crate::{compile_with, find_wiki_links, format_compile_error};
use crate::{CompileError, CompileOptions, LiveCompilerInner, WikiLink};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

#[wasm_bindgen(typescript_custom_section)]
const TYPES: &str = r#"
export interface CompileOptions {
    /** Strip raw HTML, allowlist link schemes, and validate code-fence languages. */
    safe?: boolean;
    /** Parse `[[internal links]]`. Off by default. */
    wikiLinks?: boolean;
    /**
     * Where an internal link goes: a URL, or a URL and the text to show when
     * the link has no label. Return `null` or `undefined` if there is no such
     * page. The link's heading becomes a fragment unless the URL has one.
     */
    resolveLink?: (
        target: string,
        heading?: string,
    ) => string | { href: string; text?: string } | null | undefined;
}

export interface WikiLink {
    /** The page. Empty for `[[#heading]]`. */
    target: string;
    heading: string | null;
    label: string | null;
    /** Range of the link in the source string, brackets included. */
    from: number;
    to: number;
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "CompileOptions")]
    pub type JsCompileOptions;

    #[wasm_bindgen(method, getter, structural)]
    fn safe(this: &JsCompileOptions) -> Option<bool>;

    #[wasm_bindgen(method, getter, structural, js_name = wikiLinks)]
    fn wiki_links(this: &JsCompileOptions) -> Option<bool>;

    #[wasm_bindgen(method, getter, structural, js_name = resolveLink)]
    fn resolve_link(this: &JsCompileOptions) -> JsValue;

    #[wasm_bindgen(method, catch, structural, js_name = resolveLink)]
    fn call_resolve_link(
        this: &JsCompileOptions,
        target: &str,
        heading: Option<&str>,
    ) -> Result<JsValue, JsValue>;

    type JsResolvedLink;

    #[wasm_bindgen(method, getter, structural)]
    fn href(this: &JsResolvedLink) -> JsValue;

    #[wasm_bindgen(method, getter, structural)]
    fn text(this: &JsResolvedLink) -> JsValue;

    #[wasm_bindgen(js_namespace = JSON, js_name = parse, catch)]
    fn parse_json(json: &str) -> Result<JsValue, JsValue>;
}

impl JsCompileOptions {
    fn to_options(&self) -> CompileOptions {
        CompileOptions {
            safe: self.safe().unwrap_or_default(),
            wiki_links: self.wiki_links().unwrap_or_default(),
        }
    }

    fn resolve(
        &self,
        target: &str,
        heading: Option<&str>,
    ) -> Result<Option<ResolvedLink>, JsValue> {
        let result = self.call_resolve_link(target, heading)?;
        if result.is_null() || result.is_undefined() {
            return Ok(None);
        }
        if let Some(href) = result.as_string() {
            return Ok(Some(href.into()));
        }
        let result = result.unchecked_into::<JsResolvedLink>();
        let href = result.href().as_string().ok_or_else(|| {
            JsValue::from_str("resolveLink must return a string, { href, text }, null or undefined")
        })?;
        Ok(Some(ResolvedLink {
            href,
            text: result.text().as_string(),
        }))
    }
}

/// Run `render` with the link resolver in `options`, if any. What the resolver
/// throws is rethrown.
fn render_with(
    source: &str,
    options: Option<&JsCompileOptions>,
    render: impl FnOnce(Option<&LinkResolver>) -> Result<String, CompileError>,
) -> Result<String, JsValue> {
    let thrown = RefCell::new(None);
    let resolver = |target: &str, heading: Option<&str>| {
        if thrown.borrow().is_some() {
            return None;
        }
        let resolved = options.map_or(Ok(None), |options| options.resolve(target, heading));
        resolved.unwrap_or_else(|error| {
            thrown.replace(Some(error));
            None
        })
    };
    let has_resolver = options.is_some_and(|options| !options.resolve_link().is_falsy());
    let html = render(has_resolver.then_some(&resolver as &LinkResolver))
        .map_err(|error| to_js_error(source, &error))?;
    match thrown.into_inner() {
        Some(error) => Err(error),
        None => Ok(html),
    }
}

fn to_js_error(source: &str, error: &CompileError) -> JsValue {
    JsValue::from_str(&format_compile_error(source, error, None))
}

fn to_options(options: Option<&JsCompileOptions>) -> CompileOptions {
    options
        .map(JsCompileOptions::to_options)
        .unwrap_or_default()
}

#[wasm_bindgen]
pub fn compile(source: &str, options: Option<JsCompileOptions>) -> Result<String, JsValue> {
    let options = options.as_ref();
    render_with(source, options, |resolver| {
        compile_with(source, to_options(options), resolver)
    })
}

/// `compile` with the `safe` option.
#[wasm_bindgen]
pub fn compile_safe(source: &str) -> Result<String, JsValue> {
    crate::compile_inner_safe(source).map_err(|error| to_js_error(source, &error))
}

/// Every internal link in the source, in order. Use it to build backlinks or a
/// link graph, or to rewrite links when a page is renamed.
#[wasm_bindgen(unchecked_return_type = "WikiLink[]")]
pub fn wiki_links(source: &str) -> Result<JsValue, JsValue> {
    let links = find_wiki_links(source).map_err(|error| to_js_error(source, &error))?;
    parse_json(&wiki_links_json(source, &links))
}

/// Ranges are in UTF-16 code units, as JavaScript counts. Links are in order.
fn wiki_links_json(source: &str, links: &[WikiLink]) -> String {
    let (mut byte, mut utf16) = (0, 0);
    let mut to_utf16 = |offset: usize| {
        utf16 += source[byte..offset].encode_utf16().count();
        byte = offset;
        utf16
    };
    let links: Vec<String> = links
        .iter()
        .map(|link| {
            format!(
                "{{\"target\":{},\"heading\":{},\"label\":{},\"from\":{},\"to\":{}}}",
                json_string(&link.target),
                json_optional_string(link.heading.as_deref()),
                json_optional_string(link.label.as_deref()),
                to_utf16(link.range.start),
                to_utf16(link.range.end),
            )
        })
        .collect();
    format!("[{}]", links.join(","))
}

#[wasm_bindgen]
pub struct LiveCompiler {
    inner: LiveCompilerInner,
    options: Option<JsCompileOptions>,
}

#[wasm_bindgen]
impl LiveCompiler {
    #[wasm_bindgen(constructor)]
    pub fn new(options: Option<JsCompileOptions>) -> Self {
        Self {
            inner: LiveCompilerInner::with_options(to_options(options.as_ref())),
            options,
        }
    }

    /// JS-visible factory: `LiveCompiler.new_safe()` constructs a renderer that
    /// strips raw HTML and sanitises link URLs / code-fence languages.
    pub fn new_safe() -> Self {
        Self {
            inner: LiveCompilerInner::new_safe(),
            options: None,
        }
    }

    pub fn render(&mut self, source: &str) -> Result<String, JsValue> {
        let Self { inner, options } = self;
        render_with(source, options.as_ref(), |resolver| {
            inner.render_with(source, resolver)
        })
    }

    pub fn stats_json(&self) -> String {
        self.inner.stats_json()
    }

    pub fn clear_cache(&mut self) {
        self.inner.clear_cache();
    }
}

impl Default for LiveCompiler {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiki_link_json_counts_utf16_units() {
        let source = "é🙂 [[A]] \u{1F600} [[B#\"C\"|d]]";
        let links = find_wiki_links(source).expect("links");
        assert_eq!(
            wiki_links_json(source, &links),
            concat!(
                r#"[{"target":"A","heading":null,"label":null,"from":4,"to":9},"#,
                r#"{"target":"B","heading":"\"C\"","label":"d","from":13,"to":24}]"#,
            )
        );
    }
}
