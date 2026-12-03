//! Choices a host makes about a compile. The default is plain KML.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompileOptions {
    /// Strip raw HTML, allowlist link schemes, and validate code-fence
    /// languages. Use for KML from untrusted sources.
    pub safe: bool,
    /// Parse `[[internal links]]`.
    pub wiki_links: bool,
}

impl CompileOptions {
    /// Turn on the option a command-line flag names. `false` if there is none.
    pub fn apply_flag(&mut self, flag: &str) -> bool {
        match flag {
            "--safe" => self.safe = true,
            "--wiki-links" => self.wiki_links = true,
            _ => return false,
        }
        true
    }

    pub(crate) fn syntax(self) -> Syntax {
        Syntax {
            wiki_links: self.wiki_links,
        }
    }
}

/// The part of the options that changes how source is parsed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Syntax {
    pub wiki_links: bool,
}
