//! Internal links, end to end. Off by default.

use crate::*;

const ON: CompileOptions = CompileOptions {
    safe: false,
    wiki_links: true,
};

fn html(source: &str) -> String {
    compile_with(source, ON, None).expect("compile")
}

fn resolved(source: &str, resolver: &LinkResolver) -> String {
    compile_with(source, ON, Some(resolver)).expect("compile")
}

/// The source text of every link.
fn link_sources(source: &str) -> Vec<&str> {
    find_wiki_links(source)
        .expect("links")
        .into_iter()
        .map(|link| &source[link.range])
        .collect()
}

#[test]
fn links_are_text_by_default() {
    for source in ["See [[Page#Part|label]] and ![[figure.png]].", "[[#H]]"] {
        assert_eq!(compile_inner(source).unwrap(), format!("<p>{source}</p>"));
    }
}

#[test]
fn option_changes_nothing_without_links() {
    let source = include_str!("../spec/showcase.kml").replace("[[", "[ [");
    assert_eq!(html(&source), compile_inner(&source).unwrap());
    let source = r"\! ! [a](b) [c] ![d](e)";
    assert_eq!(html(source), compile_inner(source).unwrap());
}

#[test]
fn links_go_to_their_target_without_a_resolver() {
    assert_eq!(
        html("[[My Page]]"),
        r#"<p><a class="wikilink" href="My%20Page" data-target="My Page">My Page</a></p>"#
    );
    assert_eq!(
        html("[[ dir/Page # Some Part | the label ]]"),
        concat!(
            r#"<p><a class="wikilink" href="dir/Page#some-part" data-target="dir/Page" "#,
            r#"data-heading="Some Part">the label</a></p>"#
        )
    );
    assert_eq!(
        html("[[Page#Part#Detail]]"),
        concat!(
            r#"<p><a class="wikilink" href="Page#detail" data-target="Page" "#,
            r#"data-heading="Part#Detail">Page &gt; Part &gt; Detail</a></p>"#
        )
    );
}

#[test]
fn targets_cannot_inject_markup_or_schemes() {
    assert_eq!(
        html("[[javascript:alert(1)|<b>]]"),
        concat!(
            r#"<p><a class="wikilink" href="javascript%3Aalert%281%29" "#,
            r#"data-target="javascript:alert(1)">&lt;b&gt;</a></p>"#
        )
    );
    assert!(html(r#"[[a" onclick="x]]"#).contains(r#"data-target="a&quot; onclick=&quot;x""#));
}

#[test]
fn malformed_links_are_text() {
    for source in [
        "[[]]",
        "[[ ]]",
        "[[|label]]",
        "[[#]]",
        "[[open",
        "[[two\nlines]]",
        "[[a[b]]",
        "[[a",
        "[[`]]`",
    ] {
        assert!(!html(source).contains("<a"), "{source}");
    }
    assert!(html("[[[A]]]").starts_with("<p>[<a "));
    assert!(html("[[A]]]").ends_with("</a>]</p>"));
    assert_eq!(link_sources("[[a [[b]]"), ["[[b]]"]);
    assert_eq!(link_sources("[[A]][[B]]"), ["[[A]]", "[[B]]"]);
}

#[test]
fn links_can_be_escaped() {
    assert_eq!(html(r"[[A\]]"), "<p>[[A]]</p>");
    let out = html(r"[[A\|B\#C|D]]");
    assert!(out.contains(r#"data-target="A|B#C""#) && out.contains(">D</a>"));
}

#[test]
fn code_and_math_hide_links() {
    assert!(!html("`[[A]]` $[[B]]$ ``[[C]]``").contains("<a"));
    assert!(!html("```\n[[A]]\n```").contains("<a"));
    // Math in a target or label is plain text, as in other links.
    assert!(html("[[A|case $n$]]").contains(">case $n$</a>"));
}

#[test]
fn embeds_are_left_as_text() {
    assert_eq!(html("![[fig_*1.png|*x*]]"), "<p>![[fig_*1.png|*x*]]</p>");
    let out = html(r"Wow\![[A]]");
    assert!(out.starts_with("<p>Wow!<a "), "{out}");
}

#[test]
fn links_nest_in_other_markup() {
    assert!(html("**[[A]]** and *==[[B]]==*").contains("<em><mark><a "));
    assert!(html("# See [[A]]").starts_with(r#"<h1 id="see---a--">See <a "#));
    assert!(html("- [[A]]\n- b\n\n> [[C]]").matches("<a ").count() == 2);
    let note = html("x^[see [[A]]].");
    assert!(
        note.contains(r#"</span> see <a class="wikilink""#),
        "{note}"
    );
    // Links cannot nest, so the note's own URL follows it.
    let note = html("x^[[[A]]](https://b.c).");
    assert!(
        note.contains(r#">A</a> <a href="https://b.c">https://b.c</a>"#),
        "{note}"
    );
}

#[test]
fn pipes_in_links_do_not_split_cells() {
    let out = html("| a | b |\n| - | - |\n| [[A|x]] | [[B\\|y]] |");
    assert_eq!(out.matches("<td>").count(), 2);
    assert!(out.contains(">x</a>") && out.contains(">y</a>"), "{out}");
    // Without the option, the first pipe still separates cells.
    assert!(compile_inner("| a | b |\n| - | - |\n| [[A|x]] | c |").is_err());
}

#[test]
fn local_links_find_headings_by_text_or_id() {
    let source = concat!(
        "[[#My *Part*]] [[#my part]] [[#custom]] [[#Other]] [[#nope]]\n\n",
        "# My **Part**\n\n> ## Other {#custom}\n"
    );
    let out = html(source);
    assert!(out.contains(r##"href="#my---part--""##), "{out}");
    assert_eq!(out.matches(r##"href="#custom""##).count(), 2);
    assert_eq!(out.matches("wikilink-unresolved").count(), 2, "{out}");
}

#[test]
fn local_links_do_not_use_the_resolver() {
    let out = resolved("# A\n\n[[#a]]", &|_, _| panic!("not a page"));
    assert!(out.contains(r##"href="#a""##));
}

#[test]
fn resolver_decides_where_links_go() {
    let resolver = |target: &str, heading: Option<&str>| match (target, heading) {
        ("Titled", _) => Some(ResolvedLink {
            href: "/t".into(),
            text: Some("Its Title".into()),
        }),
        ("Own", Some(_)) => Some("/own#anchor".into()),
        ("Page", _) => Some("/page?a=1&b=2".into()),
        _ => None,
    };
    let out = resolved("[[Titled]] [[Titled|mine]]", &resolver);
    assert!(out.contains(">Its Title</a>") && out.contains(">mine</a>"));
    assert!(resolved("[[Own#X]]", &resolver).contains(r#"href="/own#anchor""#));
    assert!(resolved("[[Page#A B]]", &resolver).contains(r#"href="/page?a=1&amp;b=2#a-b""#));
    assert_eq!(
        resolved("[[Missing|gone]]", &resolver),
        r#"<p><a class="wikilink wikilink-unresolved" data-target="Missing">gone</a></p>"#
    );
}

#[test]
fn safe_mode_checks_resolved_urls() {
    let options = CompileOptions { safe: true, ..ON };
    let resolver = |_: &str, _: Option<&str>| Some(ResolvedLink::from("javascript:alert(1)"));
    let out = compile_with("[[A]] [[A#b]]", options, Some(&resolver)).unwrap();
    assert!(!out.contains("href"), "{out}");
    assert_eq!(out.matches("wikilink-unresolved").count(), 2);
}

#[test]
fn live_render_matches_full_compile() {
    let source = "[[#Later]] [[A]]\n\n- [[B|c]]\n\n# Later\n\nx^[[[D]]]";
    let mut live = LiveCompilerInner::with_options(ON);
    assert_eq!(live.render(source).unwrap(), html(source));
    // Cached chunks are still resolved afresh.
    let resolver = |_: &str, _: Option<&str>| None;
    let again = live.render_with(source, Some(&resolver)).unwrap();
    assert_eq!(again, resolved(source, &resolver));
    assert_eq!(live.stats().parsed_chunks, 0);
}

#[test]
fn ranges_point_at_the_source() {
    for newline in ["\n", "\r\n"] {
        let source = concat!(
            "---\ntitle: x\n---\n\n",
            "# é🙂 [[A]]\n\n",
            "macro\\n then [[B#H|b]] and\ntext^[note [[C]] [d](e)]\n\n",
            "> quote\n> > [[D]]\n> > - [[E]]\n\n",
            "- one\n  two **[[F]]**\n  - ==[[G]]==\n\n",
            "| h | [[H]] |\n| - | - |\n| a \\| b [[I]] | [[J|x]] |\n\n",
            "$$x$$ tail [[K]]\n",
        )
        .replace('\n', newline);
        let expected = [
            "[[A]]",
            "[[B#H|b]]",
            "[[C]]",
            "[[D]]",
            "[[E]]",
            "[[F]]",
            "[[G]]",
            "[[H]]",
            "[[I]]",
            "[[J|x]]",
            "[[K]]",
        ];
        assert_eq!(link_sources(&source), expected);
    }
}

#[test]
fn found_links_have_their_parts() {
    let links = find_wiki_links("[[A#B#C|d]] [[#E]]").expect("links");
    assert_eq!(links[0].target, "A");
    assert_eq!(links[0].heading.as_deref(), Some("B#C"));
    assert_eq!(links[0].label.as_deref(), Some("d"));
    assert_eq!((links[1].target.as_str(), &links[1].label), ("", &None));
}

#[test]
fn lint_follows_the_option() {
    let source = "[[a*b]]";
    assert_eq!(lint_source(source).len(), 1);
    assert!(lint_with(source, ON).is_empty());
}
