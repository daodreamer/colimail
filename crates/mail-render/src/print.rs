//! The page of a message as it is printed. Unlike on the screen, everything is in one document,
//! because browsers do not divide frames into pages. So the styles of the message only apply to its
//! part, as in a quotation, and cannot change what is said about it above.

use crate::{
    Pictures,
    html::{Addresses, scoped},
    quotation::escape,
};

const SCOPE: &str = "colimail-print";
/// Selects only what is above the message, which can have elements of the same names. The message cannot
/// cover that, wherever it puts something.
const STYLE: &str = ":root{color-scheme:light}@page{margin:15mm}\
    html,body{margin:0;background:#fff;color:#000}body{padding:24px}@media print{body{padding:0}}\
    body>header{position:relative;z-index:1;break-after:avoid;margin-bottom:16px;\
    padding-bottom:12px;border-bottom:1px solid #999;background:#fff;\
    font:13px/1.5 system-ui,sans-serif}\
    body>header>h1{margin:0 0 8px;font-size:18px;line-height:1.3;overflow-wrap:anywhere}\
    body>header>dl{display:grid;grid-template-columns:auto 1fr;gap:2px 16px;margin:0}\
    body>header>dl>dt{color:#555}\
    body>header>dl>dd{margin:0;overflow-wrap:anywhere;white-space:pre-wrap}\
    body>main{position:relative;z-index:0;isolation:isolate}\
    body>main>pre{margin:0;font:14px/1.6 system-ui,sans-serif;white-space:pre-wrap;\
    overflow-wrap:anywhere}";

/// What is said about a message above it, as plain text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heading {
    pub subject: String,
    /// What each line is about, and its text.
    pub lines: Vec<(String, String)>,
}

/// Makes a page of a message, whose addresses become the same as in [`crate::sanitize_html`]. The
/// title of the page is left out, because browsers keep that in their history.
pub fn print_html(html: &str, pictures: Pictures, heading: &Heading) -> String {
    let addresses = Addresses::shown(pictures);
    // As at the screen, before the styles of the sender.
    let base = format!(
        "<style>.{SCOPE}{{font:14px/1.5 system-ui,sans-serif;overflow-wrap:break-word}}\
         .{SCOPE} blockquote{{margin-inline:0;padding-inline-start:12px;\
         border-inline-start:2px solid #ccc}}</style>"
    );
    page(
        &format!("{base}{}", scoped(html, SCOPE, &addresses)),
        heading,
    )
}

/// The same for a message, or a view of it, that has no formats.
pub fn print_text(text: &str, heading: &Heading) -> String {
    page(&format!("<pre>{}</pre>", escape(text)), heading)
}

fn page(message: &str, heading: &Heading) -> String {
    let lines: String = heading
        .lines
        .iter()
        .map(|(label, text)| format!("<dt>{}</dt><dd>{}</dd>", escape(label), escape(text)))
        .collect();
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Colimail</title>\
         <style>{STYLE}</style></head><body><header><h1>{}</h1><dl>{lines}</dl></header>\
         <main>{message}</main></body></html>",
        escape(&heading.subject)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heading() -> Heading {
        Heading {
            subject: "A <b> & c".to_owned(),
            lines: vec![("From".to_owned(), "Ann <ann@x.example>".to_owned())],
        }
    }

    #[test]
    fn the_heading_is_text_and_out_of_reach_for_the_styles() {
        let html = "<style>header,h1,dl{display:none}body{color:red}@page{size:1cm}\
                    *{position:static!important}</style>\
                    <body bgcolor=ffffcc><p>Hello</p></body>";
        let page = print_html(html, Pictures::default(), &heading());
        let expected = "<header><h1>A &lt;b&gt; &amp; c</h1><dl><dt>From</dt>\
                        <dd>Ann &lt;ann@x.example&gt;</dd></dl></header>";
        assert!(page.contains(expected), "{page}");
        let (_, message) = page.split_once("<main>").unwrap();
        let (_, styles) = message.split_once("</style>").unwrap();
        let (styles, _) = styles.split_once("</style>").unwrap();
        for rule in styles.trim_start_matches("<style>").split('}') {
            assert!(
                rule.trim().is_empty() || rule.trim_start().starts_with(".colimail-print"),
                "{rule}"
            );
        }
        assert!(message.contains("background-color:#ffffcc"), "{message}");
        assert!(!message.contains("@page") && !message.contains("size:1cm"));
    }

    #[test]
    fn pictures_and_links_are_as_on_the_screen() {
        let html = "<img src=cid:a><img src=https://x.example/b.png><a href=https://x.example>c</a>\
                    <script>d</script>";
        let pictures = |remote| Pictures {
            remote,
            attached: [("a".to_owned(), "/picture/7".to_owned())].into(),
        };
        let page = print_html(html, pictures(None), &heading());
        assert!(
            page.contains("/picture/7") && !page.contains("/remote/"),
            "{page}"
        );
        assert!(
            !page.contains("script") && !page.contains("href=\"https:"),
            "{page}"
        );
        assert!(print_html(html, pictures(Some(1)), &heading()).contains("/remote/"));
    }

    #[test]
    fn plain_text_keeps_its_lines() {
        let page = print_text("a\n  <b>", &heading());
        assert!(page.contains("<pre>a\n  &lt;b&gt;</pre>"));
    }
}
