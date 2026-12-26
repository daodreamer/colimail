//! Makes the text of the editor look the same in other mail programs.
//!
//! On the screen, its look comes from the style sheet of the application, which the message does
//! not have. Many programs drop `<style>` elements, so every element gets its own style. Without
//! them, paragraphs would be far apart, empty ones would vanish, and tables would have no lines.

use std::fmt::Write;

use crate::fonts::{BaseFont, FontKind, font_stack, is_font_name, is_font_size};

const LINE_HEIGHT: &str = "1.6";
/// How far a level of indentation goes, in `em`, and how many there are at most.
const INDENT: u32 = 2;
const MAX_INDENT: u32 = 8;
/// How wide a tab is, in spaces.
const TAB: usize = 4;

fn style(name: &str, is_in_pre: bool) -> Option<&'static str> {
    Some(match name {
        "p" => "margin:0",
        "h1" => "margin:0.5em 0 0.25em;font-size:1.5em;font-weight:600",
        "h2" => "margin:0.5em 0 0.25em;font-size:1.25em;font-weight:600",
        "h3" => "margin:0.5em 0 0.25em;font-size:1.1em;font-weight:600",
        "ul" | "ol" => "margin:0;padding-left:1.75em",
        "blockquote" => "margin:0.25em 0;border-left:3px solid #ccc;padding-left:0.75em;color:#666",
        "pre" => {
            "margin:0;padding:0.5em 0.75em;background:#f4f4f4;white-space:pre-wrap;\
             font-family:Consolas,monospace;font-size:0.925em"
        }
        "code" if !is_in_pre => {
            "padding:0 0.25em;background:#f4f4f4;font-family:Consolas,monospace;font-size:0.925em"
        }
        "hr" => "margin:0.75em 0;border:0;border-top:1px solid #ccc",
        "img" => "max-width:100%;height:auto;vertical-align:bottom",
        "table" => "margin:0.5em 0;border-collapse:collapse",
        "td" | "th" => {
            "border:1px solid #ccc;padding:0.2em 0.5em;text-align:left;vertical-align:top"
        }
        _ => return None,
    })
}

/// What the user has chosen for a part of the text, written anew. The editor writes styles as well, but
/// only what is known here gets into a message, in the way that old programs understand.
fn chosen(name: &str, style: &str) -> String {
    let mut out = String::new();
    let style = unescape(style);
    for declaration in style.split(';') {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let (property, value) = (property.trim().to_ascii_lowercase(), value.trim());
        let value = match (name, &*property) {
            ("span", "font-family") => font(value),
            ("span", "font-size") => pixels(value).map(|size| format!("{size}px")),
            ("span", "color" | "background-color") => color(value),
            ("p" | "h1" | "h2" | "h3", "text-align") => ["center", "right"]
                .contains(&value)
                .then(|| value.to_owned()),
            ("p" | "h1" | "h2" | "h3", "margin-left") => value
                .strip_suffix("em")
                .and_then(|number| number.parse::<u32>().ok())
                .filter(|width| width % INDENT == 0 && (1..=MAX_INDENT).contains(&(width / INDENT)))
                .map(|width| format!("{width}em")),
            _ => None,
        };
        if let Some(value) = value {
            let separator = if out.is_empty() { "" } else { ";" };
            let _ = write!(out, "{separator}{property}:{value}");
        }
    }
    out
}

/// The editor writes the name of a font, and what kind it is.
fn font(value: &str) -> Option<String> {
    let names: Vec<_> = value
        .split(',')
        .map(|name| {
            let name = name.trim();
            ['"', '\'']
                .into_iter()
                .find_map(|quote| name.strip_prefix(quote)?.strip_suffix(quote))
                .unwrap_or(name)
        })
        .collect();
    let family = names.first().filter(|name| is_font_name(name))?;
    let kind = names
        .iter()
        .skip(1)
        .find_map(|name| FontKind::from_keyword(name));
    Some(font_stack(family, kind.unwrap_or_default()))
}

fn pixels(value: &str) -> Option<u32> {
    let size = value.strip_suffix("px")?.parse().ok()?;
    is_font_size(size).then_some(size)
}

/// Browsers turn `#rrggbb` into `rgb(r, g, b)`.
fn color(value: &str) -> Option<String> {
    if let Some(digits) = value.strip_prefix('#') {
        let is_valid = digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit());
        return is_valid.then(|| value.to_ascii_lowercase());
    }
    let parts = value.strip_prefix("rgb(")?.strip_suffix(')')?;
    let parts: Option<Vec<u8>> = parts.split(',').map(|n| n.trim().parse().ok()).collect();
    let [r, g, b] = parts?[..] else {
        return None;
    };
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

/// The value of an attribute as it is meant.
pub(crate) fn unescape(value: &str) -> String {
    ["&quot;", "&#34;"]
        .iter()
        .fold(value.to_owned(), |text, code| text.replace(code, "\""))
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Splits the `style` attribute out of a tag. Returns the tag without it.
fn split_style(tag: &str) -> (String, Option<&str>) {
    let mut quote = None;
    for (index, c) in tag.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            (None, ' ') if tag[index..].starts_with(" style=\"") => {
                let start = index + " style=\"".len();
                if let Some(length) = tag[start..].find('"') {
                    let end = start + length;
                    let rest = format!("{}{}", &tag[..index], &tag[end + 1..]);
                    return (rest, Some(&tag[start..end]));
                }
            }
            _ => {}
        }
    }
    (tag.to_owned(), None)
}

/// Whether text after the tag starts a new line, where spaces are dropped.
fn starts_line(name: &str) -> bool {
    !matches!(
        name,
        "a" | "b"
            | "code"
            | "del"
            | "em"
            | "i"
            | "img"
            | "s"
            | "span"
            | "strong"
            | "sub"
            | "sup"
            | "u"
    )
}

/// `html` is from the editor, or was cleaned like that: its elements are complete, and `<` only
/// starts tags.
pub(crate) fn with_styles(html: &str, base: &BaseFont) -> String {
    let size = Some(base.size).filter(|&size| is_font_size(size));
    let mut out = format!(
        "<div style=\"font-family:{};font-size:{}px;line-height:{LINE_HEIGHT}\">",
        font_stack(&base.family, base.kind),
        size.unwrap_or(BaseFont::default().size)
    );
    let mut rest = html;
    let mut is_in_pre = false;
    // Whether another space would not be shown.
    let mut after_space = true;
    while let Some(start) = rest.find('<') {
        text(&rest[..start], is_in_pre, &mut after_space, &mut out);
        rest = &rest[start..];
        let tag = &rest[..end_of_tag(rest)];
        rest = &rest[tag.len()..];
        let inner = tag.trim_start_matches('<').trim_end_matches('>');
        let name = inner
            .split([' ', '/', '\n', '\t'])
            .next()
            .unwrap_or_default();
        let name = name.to_ascii_lowercase();
        if let Some(name) = inner.strip_prefix('/') {
            is_in_pre &= !name.eq_ignore_ascii_case("pre");
            after_space |= starts_line(&name.to_ascii_lowercase());
            out.push_str(tag);
            continue;
        }
        if starts_line(name.as_str()) {
            after_space = true;
        } else if name == "img" {
            after_space = false;
        }
        let (tag, own) = split_style(tag);
        let own = own.map(|own| chosen(&name, own)).unwrap_or_default();
        let styles = [style(&name, is_in_pre).unwrap_or_default(), &own];
        let styles: Vec<_> = styles.into_iter().filter(|s| !s.is_empty()).collect();
        if styles.is_empty() {
            out.push_str(&tag);
        } else {
            let (head, end) = tag.split_at(1 + name.len());
            let _ = write!(out, "{head} style=\"{}\"{end}", styles.join(";"));
        }
        is_in_pre |= name == "pre";
        // An empty line is only as high as what is in it.
        if matches!(name.as_str(), "p" | "h1" | "h2" | "h3") && rest.starts_with("</") {
            out.push_str("<br>");
        }
    }
    text(rest, is_in_pre, &mut after_space, &mut out);
    out.push_str("</div>");
    out
}

/// Attributes can contain `>`.
pub(crate) fn end_of_tag(tag: &str) -> usize {
    let mut quote = None;
    for (index, c) in tag.char_indices() {
        match (quote, c) {
            (None, '>') => return index + 1,
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            _ => {}
        }
    }
    tag.len()
}

/// Keeps spaces that HTML would drop. `white-space` is not known everywhere.
fn text(text: &str, is_in_pre: bool, after_space: &mut bool, out: &mut String) {
    if is_in_pre {
        out.push_str(text);
        return;
    }
    for c in text.chars() {
        let width = match c {
            ' ' => 1,
            '\t' => TAB,
            _ => {
                out.push(c);
                *after_space = c == '\n';
                continue;
            }
        };
        for _ in 0..width {
            out.push_str(if *after_space { "&nbsp;" } else { " " });
            *after_space = !*after_space;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(html: &str) -> String {
        let html = with_styles(html, &BaseFont::default());
        let start = html.find('>').unwrap() + 1;
        html[start..].strip_suffix("</div>").unwrap().to_owned()
    }

    #[test]
    fn elements_bring_their_look_along() {
        assert_eq!(
            styled("<p>a</p><p></p><p>b</p>"),
            "<p style=\"margin:0\">a</p><p style=\"margin:0\"><br></p><p style=\"margin:0\">b</p>"
        );
        let table =
            styled("<table><tbody><tr><td colspan=\"2\"><p>x</p></td></tr></tbody></table>");
        assert!(table.starts_with("<table style=\"margin"), "{table}");
        assert!(table.contains("border:1px solid #ccc"), "{table}");
        assert!(table.contains(" colspan=\"2\">"), "{table}");
        let picture = "<p><img src=\"cid:1\" alt=\"a > b\" width=\"3\">c</p>";
        assert!(styled(picture).contains(" src=\"cid:1\" alt=\"a > b\" width=\"3\">c</p>"));
        assert_eq!(styled("<hr>").matches("style=").count(), 1);
        // One style only, and nothing where there is no need.
        assert_eq!(styled("<p style=\"x\">a</p>"), styled("<p>a</p>"));
        let link = "<a href=\"https://example.com/?a=1&amp;b\">x</a>";
        assert_eq!(styled(link), link);
    }

    #[test]
    fn spaces_stay() {
        assert_eq!(styled("a  b   c"), "a &nbsp;b &nbsp; c");
        assert_eq!(
            styled("<li> a <b> b</b></li>"),
            "<li>&nbsp;a <b>&nbsp;b</b></li>"
        );
        assert_eq!(styled("a\tb"), "a &nbsp; &nbsp;b");
        assert_eq!(styled("a<br> b"), "a<br>&nbsp;b");
        assert!(styled("<pre><code>a  b\n  c</code></pre>").contains("<code>a  b\n  c</code>"));
        assert_eq!(styled("中文  &lt;x&gt;"), "中文 &nbsp;&lt;x&gt;");
    }

    #[test]
    fn what_the_user_has_chosen_is_added() {
        assert_eq!(
            styled("<p style=\"text-align: center; margin-left: 4em;\">a</p>"),
            "<p style=\"margin:0;text-align:center;margin-left:4em\">a</p>"
        );
        assert_eq!(
            styled(
                "<span style=\"font-family: &quot;Modern No. 20&quot;, serif;\">a</span>\
                 <span style=\"font-size: 18px\">b</span>\
                 <span style=\"color: rgb(197, 34, 31)\">c</span>\
                 <span style=\"background-color:#FFF2A8\">d</span>"
            ),
            "<span style=\"font-family:'Modern No. 20','Times New Roman',SimSun,'Songti SC',serif\">\
             a</span><span style=\"font-size:18px\">b</span><span style=\"color:#c5221f\">c</span>\
             <span style=\"background-color:#fff2a8\">d</span>"
        );
        // Other attributes stay, wherever they are.
        assert_eq!(
            styled("<a href=\"https://x.example/ style=&quot;\" style=\"color:#000000\">a</a>"),
            "<a href=\"https://x.example/ style=&quot;\">a</a>"
        );
        // Spaces around it stay as well.
        assert_eq!(
            styled("<p>a <span style=\"font-size:18px\"> b</span></p>"),
            "<p style=\"margin:0\">a <span style=\"font-size:18px\">&nbsp;b</span></p>"
        );
    }

    #[test]
    fn no_other_style_gets_into_a_message() {
        for style in [
            "position:fixed",
            "background:url(https://x.example)",
            "background-color:url(https://x.example)",
            "color:expression(1)",
            "color:rgb(1,2)",
            "color:rgb(1,2,300)",
            "color:#12345",
            "font-size:5000px",
            "font-size:5px",
            "font-size:2em",
            "font-family:&quot;a;b&quot;",
            "font-family:url(x):",
            "text-align:center",
            "margin-left:4em",
        ] {
            let html = format!("<span style=\"{style}\">a</span>");
            assert_eq!(styled(&html), "<span>a</span>", "{style}");
        }
        for style in [
            "margin-left:3em",
            "margin-left:18em",
            "margin-left:-2em",
            "color:#000000",
        ] {
            let html = format!("<p style=\"{style}\">a</p>");
            assert_eq!(styled(&html), "<p style=\"margin:0\">a</p>", "{style}");
        }
    }

    #[test]
    fn the_text_has_the_font_that_the_user_prefers() {
        let base = BaseFont {
            family: "SimSun".to_owned(),
            kind: FontKind::Serif,
            size: 16,
        };
        let html = with_styles("<p>a</p>", &base);
        let start = "<div style=\"font-family:SimSun,'Times New Roman','Songti SC',serif;\
                     font-size:16px;line-height:1.6\">";
        assert!(html.starts_with(start), "{html}");
        let odd = BaseFont {
            family: "x\"y".to_owned(),
            size: 0,
            ..base
        };
        let usual = with_styles("", &BaseFont::default());
        assert_eq!(with_styles("", &odd), usual);
        assert!(usual.contains(
            "font-family:Arial,'Microsoft YaHei','PingFang SC',sans-serif;font-size:14px"
        ));
    }

    #[test]
    fn odd_html_does_not_fail() {
        for html in [
            "",
            "<",
            "<p",
            "</",
            "a<b c=\"",
            "<>",
            "<é>",
            "<p é=1>",
            "</p>",
            "<p style=\"",
            "<p style=\"é",
            "<p style=\"é\"",
            "<é style=\"color:é\">",
        ] {
            with_styles(html, &BaseFont::default());
        }
    }
}
