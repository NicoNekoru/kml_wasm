//! Internal links: `[[target]]`, `[[target#heading]]`, `[[target|label]]`.
//! Opt-in syntax; see `CompileOptions::wiki_links`.

use crate::escape::{find_unescaped_sequence, is_escaped_at};
use crate::prelex::match_region;
use std::ops::Range;

/// An internal link as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiLink {
    /// The page. Empty for `[[#heading]]`, which stays in the document.
    pub target: String,
    /// What follows the first `#`, e.g. `Part#Detail`.
    pub heading: Option<String>,
    /// What follows the first `|`.
    pub label: Option<String>,
    /// Byte range of the link, brackets included.
    pub range: Range<usize>,
}

/// Where a host sends an internal link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLink {
    /// The link's heading is added as a fragment unless this already has one.
    pub href: String,
    /// Text to show when the link has no label of its own.
    pub text: Option<String>,
}

impl<T: Into<String>> From<T> for ResolvedLink {
    fn from(href: T) -> Self {
        Self {
            href: href.into(),
            text: None,
        }
    }
}

/// Maps a link's target and heading to its destination. `None` means there is
/// no such page.
pub type LinkResolver<'a> = dyn Fn(&str, Option<&str>) -> Option<ResolvedLink> + 'a;

impl WikiLink {
    /// Match the link that opens at byte `at`. It must close on the same line
    /// and cannot contain `[`.
    pub(crate) fn match_at(text: &str, at: usize) -> Option<Self> {
        if !text[at..].starts_with("[[") {
            return None;
        }
        let start = at + 2;
        let mut close = start;
        while !text[close..].starts_with("]]") {
            // Code and math hide a `]]`, as they hide other markup.
            if let Some(region) = match_region(text, close).ok()? {
                close = region.end;
                continue;
            }
            let mut rest = text[close..].chars();
            close += match rest.next()? {
                '[' | '\n' => return None,
                '\\' => 1 + rest.next()?.len_utf8(),
                c => c.len_utf8(),
            };
        }
        let content = &text[start..close];
        if content.contains('\n') {
            return None;
        }

        let (destination, label) = split_at_unescaped(content, "|");
        let (target, heading) = split_at_unescaped(destination, "#");
        let part = |raw: &str| Some(unescape(raw.trim())).filter(|part| !part.is_empty());
        let link = Self {
            target: part(target).unwrap_or_default(),
            heading: heading.and_then(part),
            label: label.and_then(part),
            range: at..close + 2,
        };
        (!link.target.is_empty() || link.heading.is_some()).then_some(link)
    }

    pub(crate) fn map_range(&mut self, map: impl Fn(usize) -> usize) {
        self.range = map(self.range.start)..map(self.range.end);
    }

    /// Whether the link at byte `at` is written `![[...]]`. Embeds are left as
    /// text for the host.
    pub(crate) fn is_embed_at(text: &str, at: usize) -> bool {
        text[..at].ends_with('!') && !is_escaped_at(text, at - 1)
    }

    /// The innermost heading: `Detail` for `Part#Detail`.
    pub(crate) fn last_heading(&self) -> Option<&str> {
        let heading = self.heading.as_deref()?;
        heading.rsplit('#').next().map(str::trim)
    }

    /// `Page > Part > Detail`, for a link that names no text of its own.
    pub(crate) fn default_text(&self) -> String {
        let headings = self.heading.iter().flat_map(|heading| heading.split('#'));
        std::iter::once(self.target.as_str())
            .chain(headings)
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" > ")
    }

    /// The target as a relative URL, for hosts that do not resolve links.
    pub(crate) fn default_href(&self) -> String {
        let mut href = String::with_capacity(self.target.len());
        for byte in self.target.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
                href.push(byte as char);
            } else {
                href.push_str(&format!("%{byte:02X}"));
            }
        }
        href
    }
}

fn split_at_unescaped<'a>(text: &'a str, separator: &str) -> (&'a str, Option<&'a str>) {
    match find_unescaped_sequence(text, 0, separator) {
        Some(at) => (&text[..at], Some(&text[at + separator.len()..])),
        None => (text, None),
    }
}

/// Drop the backslash from escaped punctuation.
pub(crate) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.next_if(|next| c == '\\' && next.is_ascii_punctuation()) {
            Some(escaped) => out.push(escaped),
            None => out.push(c),
        }
    }
    out
}
