//! Makes the text of the editor look the same in other mail programs.
//!
//! On the screen, its look comes from the style sheet of the application, which the message does
//! not have. Many programs drop `<style>` elements, so every element gets its own style. Without
//! them, paragraphs would be far apart, empty ones would vanish, and tables would have no lines.

/// Around everything, because the default font of some programs is a serif one.
const FRAME: &str = "font-family:Arial,'Microsoft YaHei','PingFang SC',sans-serif;\
                     font-size:14px;line-height:1.6";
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
pub(crate) fn with_styles(html: &str) -> String {
    let mut out = format!("<div style=\"{FRAME}\">");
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
        match style(&name, is_in_pre) {
            Some(style) if !inner.contains(" style=") => {
                let (head, end) = tag.split_at(1 + name.len());
                out.push_str(head);
                out.push_str(" style=\"");
                out.push_str(style);
                out.push('"');
                out.push_str(end);
            }
            _ => out.push_str(tag),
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
fn end_of_tag(tag: &str) -> usize {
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
        let html = with_styles(html);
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
        assert_eq!(styled("<p style=\"x\">a</p>").matches("style=").count(), 1);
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
    fn odd_html_does_not_fail() {
        for html in [
            "", "<", "<p", "</", "a<b c=\"", "<>", "<é>", "<p é=1>", "</p>",
        ] {
            with_styles(html);
        }
    }
}
