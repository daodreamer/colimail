//! The part of an answer that shows the original (DESIGN.md section 5). The editor cannot represent
//! it, so it stays apart from the text and is only joined with it in the message.
//!
//! In the HTML, the elements around it keep the original from covering the text of the user: it can
//! neither get out of its frame, nor do its styles apply outside of its own element, which is made
//! by [`crate::quote_html`].

use mail_parser::html_to_text;

/// What finds a quotation again in a draft from the server. The text before it comes from the
/// editor, which does not know classes, so the first one is ours.
const START: &str = "<div class=\"colimail-quote\">";
const INTRO: &str = "<div class=\"colimail-intro\">";
/// Contains the original, even if that moves its parts around. The styles of mail programs for
/// quotations do not apply to a `<div>`.
const FRAME: &str = "position:relative;display:flow-root;overflow-x:visible;overflow-y:clip";
const LINE: &str = "margin:0 0 0 0.8ex;border-left:2px solid #ccc;padding-left:1ex";

/// A message in another one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quotation {
    /// Who wrote it and when, as plain text with one or more lines.
    pub intro: String,
    /// From [`crate::quote_html`]: a `<style>` element, if there are styles, and one with the rest.
    pub html: String,
    /// Whether it is answered. Otherwise it is forwarded, and not marked as a quotation.
    pub is_answered: bool,
}

/// A quotation in the HTML of a message, which must be cleaned before it is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// What comes before it.
    pub text: String,
    pub intro: String,
    pub is_answered: bool,
    /// The original as a page of its own, for [`crate::quote_html`].
    pub html: String,
    /// The class that its styles are for.
    pub scope: String,
}

impl Quotation {
    /// The styles, which belong into the head of the page, and what belongs at the end of its body.
    /// Mail programs often ignore styles elsewhere.
    pub fn html(&self) -> (&str, String) {
        let (style, original) = self.parts();
        let intro: Vec<_> = self.intro.lines().map(escape).collect();
        let intro = intro.join("<br>");
        let (start, end) = if self.is_answered {
            let start = format!("<blockquote type=\"cite\" style=\"{LINE};{FRAME}\">");
            (start, "</blockquote>")
        } else {
            (format!("<div style=\"{FRAME}\">"), "</div>")
        };
        let html = format!("{START}{INTRO}{intro}</div><br>{start}{original}{end}</div>");
        (style, html)
    }

    fn parts(&self) -> (&str, &str) {
        let end = self.html.find("</style>").map(|start| start + 8);
        match end.filter(|_| self.html.starts_with("<style>")) {
            Some(end) => self.html.split_at(end),
            None => ("", &self.html),
        }
    }

    /// The same as plain text. The lines end with LF.
    pub fn text(&self) -> String {
        let original = quoted_text(self.parts().1);
        let original = original.trim_matches('\n');
        let mut text = self.intro.trim().to_owned();
        text.push_str("\n\n");
        if self.is_answered {
            text.push_str(&quote_lines(original));
        } else {
            text.push_str(original);
        }
        text.truncate(text.trim_end().len());
        text
    }
}

/// Finds what [`Quotation::html`] has written, in a whole page.
pub fn find_quotation(html: &str) -> Option<Found> {
    let (before, rest) = html.split_once(START)?;
    let (intro, rest) = rest.split_once(INTRO)?.1.split_once("</div>")?;
    let scope_start = rest.find("<div class=\"cq-")?;
    let (frame, original) = rest.split_at(scope_start);
    // Another program has moved things around. Then it stays a part of the text, with all of it.
    if frame.matches('<').count() != 2 || !html_to_text(frame).trim().is_empty() {
        return None;
    }
    let (tag, content) = original.split_once('>')?;
    let content = content
        .rfind("</body>")
        .map_or(content, |end| &content[..end]);
    let attributes = tag.strip_prefix("<div")?;
    let scope = attributes.strip_prefix(" class=\"")?;
    let scope = scope.split([' ', '"']).next()?;
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if !scope.chars().all(is_plain) {
        return None;
    }
    // Only the styles from there matter. The original has its other parts in `content`, and what
    // ends the elements around it does nothing.
    let styles: String = before
        .split("<style")
        .skip(1)
        .filter_map(|part| Some(format!("<style{}</style>", part.split_once("</style>")?.0)))
        .collect();
    let text = match before.rfind("</style>") {
        Some(end) => before[end + 8..].to_owned(),
        None => before.to_owned(),
    };
    Some(Found {
        text,
        intro: html_to_text(intro).trim().to_owned(),
        is_answered: frame.contains("<blockquote"),
        html: format!("<html><head>{styles}</head><body{attributes}>{content}"),
        scope: scope.to_owned(),
    })
}

/// Turns plain text into HTML that keeps its lines and spaces, for [`crate::quote_html`].
pub fn text_to_quote(text: &str) -> String {
    let lines: Vec<_> = text
        .trim_end()
        .lines()
        .map(|line| {
            let line = escape(&line.replace('\t', "        "));
            // Of several spaces, every second one must not be left out.
            let line = line.replace("  ", " \u{a0}");
            match line.strip_prefix(' ') {
                Some(rest) => format!("\u{a0}{rest}"),
                None => line,
            }
        })
        .collect();
    lines.join("<br>")
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The text of HTML that ammonia or the editor has written, with a mark before each line of a
/// quotation for every level.
pub(crate) fn quoted_text(html: &str) -> String {
    // The text so far of every quotation that is open.
    let mut levels = vec![String::new()];
    let mut start = 0;
    let mut position = 0;
    let end_level = |levels: &mut Vec<String>, piece: &str, opens: bool| {
        let text = html_to_text(piece).replace('\u{a0}', " ");
        append(levels.last_mut().expect("one always stays"), &text);
        if opens {
            levels.push(String::new());
        } else if levels.len() > 1 {
            let inner = levels.pop().expect("there are two");
            let outer = levels.last_mut().expect("one always stays");
            append(outer, &quote_lines(inner.trim_matches('\n')));
        }
    };
    while let Some(found) = html[position..].find('<') {
        let at = position + found;
        position = at + 1;
        let is_start = html[at..].starts_with("<blockquote");
        if is_start || html[at..].starts_with("</blockquote") {
            end_level(&mut levels, &html[start..at], is_start);
            start = html[at..].find('>').map_or(html.len(), |end| at + end + 1);
            position = start;
        }
    }
    end_level(&mut levels, &html[start..], false);
    // What was never closed.
    while levels.len() > 1 {
        end_level(&mut levels, "", false);
    }
    levels.swap_remove(0)
}

/// Adds text that starts on a line of its own.
fn append(text: &mut String, more: &str) {
    let more = more.trim_end();
    if more.trim().is_empty() {
        return;
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(more);
}

fn quote_lines(text: &str) -> String {
    let quoted = text.lines().map(|line| {
        // Those of several levels stay together.
        let space = if line.is_empty() || line.starts_with('>') {
            ""
        } else {
            " "
        };
        format!(">{space}{line}")
    });
    quoted.collect::<Vec<_>>().join("\n")
}
