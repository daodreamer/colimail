//! Gives the links in what was copied out of a message their real addresses, for other programs (DESIGN.md
//! section 7, D-143). Unlike [`with_real_links`](crate::with_real_links), nothing else may change: pictures,
//! texts and formats have to be what the user has copied.

use std::ops::Range;

use crate::{
    links::{attribute, escape, real_link},
    outgoing::{end_of_tag, unescape},
};

/// The lines at the beginning that say where something is, in bytes.
const PLACES: [&str; 6] = [
    "StartHTML",
    "EndHTML",
    "StartFragment",
    "EndFragment",
    "StartSelection",
    "EndSelection",
];

struct Header {
    html: Range<usize>,
    /// Where the numbers are, and what they say.
    places: Vec<(Range<usize>, usize)>,
}

/// Only what is exactly as the browser writes it.
fn header(text: &str) -> Option<Header> {
    let (mut start, mut end, mut places) = (None, None, Vec::new());
    let mut at = 0;
    while start != Some(at) {
        let line = text[at..].split_inclusive('\n').next()?;
        let (name, value) = line.trim_end().split_once(':')?;
        if PLACES.contains(&name) {
            let place = value.parse().ok().filter(|it| text.is_char_boundary(*it))?;
            let digits = at + name.len() + 1;
            places.push((digits..digits + value.len(), place));
            match name {
                "StartHTML" => start = Some(place),
                "EndHTML" => end = Some(place),
                _ => {}
            }
        }
        at += line.len();
    }
    let html = start?..end?;
    (html.start <= html.end).then_some(Header { html, places })
}

/// Where the addresses of links are in the text, and what has to be there instead.
fn changes(html: &str) -> Vec<(Range<usize>, String)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = html[at..].find('<') {
        at += start;
        let rest = &html[at..];
        if rest.starts_with("<!--") {
            at += rest.find("-->").unwrap_or(rest.len());
            continue;
        }
        let tag = &rest[..end_of_tag(rest)];
        let name = tag[1..]
            .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or_default();
        let is_link = name.eq_ignore_ascii_case("a") || name.eq_ignore_ascii_case("area");
        if is_link && let Some(place) = attribute(tag, "href") {
            let address = unescape(&tag[place.clone()]);
            // Without a real address, such as a link within the message, it stays.
            if let Some(real) = real_link(&address).filter(|it| it != address.trim()) {
                found.push((at + place.start..at + place.end, escape(&real)));
            }
        }
        at += tag.len();
    }
    found
}

/// `copied` is what the browser has put into the clipboard as `HTML Format`. Returns what belongs there
/// instead, or `None` if it has no such links, or is not as expected.
pub fn copied_links(copied: &[u8]) -> Option<Vec<u8>> {
    let end = copied.iter().position(|it| *it == 0);
    let text = str::from_utf8(&copied[..end.unwrap_or(copied.len())]).ok()?;
    let Header { html, places } = header(text)?;
    let changes: Vec<_> = changes(&text[html.clone()])
        .into_iter()
        .map(|(place, new)| (html.start + place.start..html.start + place.end, new))
        .collect();
    if changes.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(copied.len());
    let mut done = 0;
    for (place, new) in &changes {
        out.extend_from_slice(&copied[done..place.start]);
        out.extend_from_slice(new.as_bytes());
        done = place.end;
    }
    out.extend_from_slice(&copied[done..]);
    for (digits, old) in places {
        let mut new = old;
        // A real address can be longer, because all of the browser's have `%3A` and the like.
        for (place, real) in changes.iter().take_while(|(place, _)| place.start < old) {
            if place.end > old {
                return None;
            }
            new = new + real.len() - place.len();
        }
        let width = digits.len();
        let written = format!("{new:0width$}");
        if written.len() != width {
            return None;
        }
        // The numbers are before all that has changed.
        out[digits].copy_from_slice(written.as_bytes());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "http://mail.localhost/link?https%3A%2F%2Fexample%2Ecom%2F%3Fa%3D1%26b%3D2";
    const REAL: &str = "https://example.com/?a=1&amp;b=2";

    /// As Chromium writes it.
    fn copied(fragment: &str) -> Vec<u8> {
        let source = "SourceURL:http://mail.localhost/message/1\r\n";
        let (before, after) = (
            "<html>\r\n<body>\r\n<!--StartFragment-->",
            "<!--EndFragment-->\r\n</body>\r\n</html>",
        );
        let start = 105 + source.len();
        let first = start + before.len();
        let last = first + fragment.len();
        let end = last + after.len();
        let header = format!(
            "Version:0.9\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\nStartFragment:{first:010}\r\n\
             EndFragment:{last:010}\r\n{source}"
        );
        assert_eq!(header.len(), start);
        format!("{header}{before}{fragment}{after}\0").into_bytes()
    }

    /// The whole expected result shows that the numbers are right, and that nothing else has changed.
    #[test]
    fn copied_links_get_their_real_addresses() {
        let mac = LINK.replace("http://mail.localhost", "mail://localhost");
        let long = "http://mail.localhost/link?https%3A%2F%2Fexample.com%2F".to_owned() + "é中😀";
        for (html, wanted) in [
            (
                format!("<p>港口 😀 <a href=\"{LINK}\" title=\"x\">港<b>口</b></a> é</p>"),
                format!("<p>港口 😀 <a href=\"{REAL}\" title=\"x\">港<b>口</b></a> é</p>"),
            ),
            (
                format!("<a href=\"{LINK}\">a</a><!-- it's --><A x='>' HREF='{mac}'>b</A>"),
                format!("<a href=\"{REAL}\">a</a><!-- it's --><A x='>' HREF='{REAL}'>b</A>"),
            ),
            (
                format!("<map name=\"m\"><area shape=\"rect\" href=\"{LINK}\"></map>"),
                format!("<map name=\"m\"><area shape=\"rect\" href=\"{REAL}\"></map>"),
            ),
            // A real address that is longer than the one of the browser.
            (
                format!("<a href=\"{long}\">x</a>"),
                "<a href=\"https://example.com/%C3%A9%E4%B8%AD%F0%9F%98%80\">x</a>".to_owned(),
            ),
            // Only links change: no text, no picture and no link within the message.
            (
                format!(
                    "{LINK}<img src=\"http://mail.localhost/picture/1\" alt=\"<a href='{LINK}'>\">\
                     <a href=\"http://mail.localhost/message/1#x\">c</a><a href=\"{LINK}\">{LINK}</a>"
                ),
                format!(
                    "{LINK}<img src=\"http://mail.localhost/picture/1\" alt=\"<a href='{LINK}'>\">\
                     <a href=\"http://mail.localhost/message/1#x\">c</a><a href=\"{REAL}\">{LINK}</a>"
                ),
            ),
        ] {
            let new = copied_links(&copied(&html)).expect(&html);
            assert_eq!(
                String::from_utf8(new.clone()).unwrap(),
                String::from_utf8(copied(&wanted)).unwrap()
            );
            assert_eq!(copied_links(&new), None, "it is done");
        }
    }

    #[test]
    fn what_has_no_links_of_ours_stays() {
        for html in [
            "",
            "a",
            "<p>港口 http://mail.localhost/link?https%3A%2F%2Fexample%2Ecom</p>",
            "<a href=\"https://example.com/?u=mail.localhost\">a</a><a name=\"x\">b</a>",
            "<a href=\"http://mail.localhost:8080/link?https%3A%2F%2Fexample%2Ecom\">a</a>",
            "<img src=\"http://mail.localhost/picture/1\">",
            "<a href=\"http://mail.localhost/link?javascript%3Aalert(1)\">a</a>",
            "<",
            "<a href=\"",
            "<!-- <a href=\"http://mail.localhost/link?https%3A%2F%2Fexample%2Ecom\">",
        ] {
            assert_eq!(copied_links(&copied(html)), None, "{html}");
        }
    }

    /// Better an address that leads nowhere than something broken.
    #[test]
    fn what_is_not_as_expected_stays() {
        let good = String::from_utf8(copied(&format!("<a href=\"{LINK}\">é</a>"))).unwrap();
        assert!(copied_links(good.as_bytes()).is_some());
        let number = |name: &str| {
            let at = good.find(name).unwrap() + name.len() + 1;
            good[at..at + 10].to_owned()
        };
        let (start, end) = (number("StartHTML"), number("EndHTML"));
        let within = format!("{:010}", good.find("example").unwrap());
        for bad in [
            String::new(),
            "\0".to_owned(),
            "Version:0.9\r\n".to_owned(),
            good.replace("StartHTML", "Start"),
            good.replace("EndHTML", "End"),
            good.replacen(&start, "-000000001", 1),
            good.replacen(&start, "0000000000", 1),
            good.replacen(&start, "0000000149", 1),
            good.replacen(&end, "0000000001", 1),
            good.replacen(&end, "0000099999", 1),
            good.replacen(&number("StartFragment"), &within, 1),
            good[..good.len() / 2].to_owned(),
        ] {
            assert_eq!(copied_links(bad.as_bytes()), None, "{bad}");
        }
        let mut broken = good.into_bytes();
        let at = broken.len() - 45;
        broken[at] = 0xff;
        assert_eq!(copied_links(&broken), None);
    }
}
