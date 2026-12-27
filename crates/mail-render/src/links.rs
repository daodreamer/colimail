//! Finds the real addresses of links that were copied out of a message (DESIGN.md section 7, D-134). The
//! browser never learns them (D-23), so what it copies has addresses that mean nothing outside of this
//! application. They must not get into messages. `compose/links.ts` does the same for what is pasted.

use std::borrow::Cow;

use url::Url;

use crate::{
    html::link_address,
    outgoing::{end_of_tag, unescape},
    signature::with_digests,
};

/// The protocols of the application. On Windows they are hosts instead, such as `mail.localhost`.
const PROTOCOLS: [&str; 4] = ["mail", "draft", "tauri", "ipc"];

/// Which protocol of the application an address belongs to, on any system.
fn protocol(url: &Url) -> Option<&'static str> {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    let name = match url.scheme() {
        // With a port, it is a server of somebody who develops something.
        "http" | "https" if url.port().is_none() => host.strip_suffix(".localhost")?,
        scheme => scheme,
    };
    PROTOCOLS
        .into_iter()
        .find(|it| name.eq_ignore_ascii_case(it))
}

/// The address that a link really leads to. `None` if the address only means something here, and it is not
/// that of a link which can be opened. All others stay as they are.
pub fn real_link(address: &str) -> Option<Cow<'_, str>> {
    let address = address.trim();
    let Some((url, protocol)) = Url::parse(address)
        .ok()
        .and_then(|url| protocol(&url).map(|protocol| (url, protocol)))
    else {
        return Some(Cow::Borrowed(address));
    };
    if protocol != "mail" || url.path() != "/link" {
        return None;
    }
    link_address(url.query()?).map(|url| Cow::Owned(url.into()))
}

pub(crate) fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Where the value of an attribute is in a tag, without its quotes.
pub(crate) fn attribute(tag: &str, wanted: &str) -> Option<std::ops::Range<usize>> {
    let bytes = tag.as_bytes();
    let is_space = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_whitespace);
    let mut at = tag.find(|c: char| c.is_ascii_whitespace() || c == '/')?;
    loop {
        while is_space(at) || bytes.get(at) == Some(&b'/') {
            at += 1;
        }
        let start = at;
        while bytes.get(at).is_some_and(|b| !b"=>/ \t\r\n".contains(b)) {
            at += 1;
        }
        let name = &tag[start..at];
        while is_space(at) {
            at += 1;
        }
        let mut value = at..at;
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            while is_space(at) {
                at += 1;
            }
            let quote = bytes.get(at).copied().filter(|b| b"\"'".contains(b));
            at += usize::from(quote.is_some());
            let start = at;
            while bytes.get(at).is_some_and(|b| match quote {
                Some(quote) => *b != quote,
                None => !b"> \t\r\n".contains(b),
            }) {
                at += 1;
            }
            value = start..at;
            at += usize::from(quote.is_some());
        } else if name.is_empty() {
            return None;
        }
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value);
        }
    }
}

/// Gives the links in a text of the user their real addresses. A link without one becomes text, and a
/// picture that can only be seen here is left out. Other text stays, whatever it looks like. `html` is
/// from the editor, or at least its `<` only start tags.
pub fn with_real_links(html: &str) -> Cow<'_, str> {
    let lower = html.to_ascii_lowercase();
    let is_ours = |name: &str| {
        lower.contains(&format!("{name}://")) || lower.contains(&format!("{name}.localhost"))
    };
    // Almost always there are none.
    if !PROTOCOLS.iter().any(|name| is_ours(name)) {
        return Cow::Borrowed(html);
    }
    Cow::Owned(with_digests(html, replace))
}

fn replace(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let tag = &rest[..end_of_tag(rest)];
        rest = &rest[tag.len()..];
        let name = tag[1..]
            .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or_default();
        let is_link = name.eq_ignore_ascii_case("a");
        let place = match name {
            _ if is_link => attribute(tag, "href"),
            _ if name.eq_ignore_ascii_case("img") => attribute(tag, "src"),
            _ => None,
        };
        let Some(place) = place else {
            out.push_str(tag);
            continue;
        };
        let written = &tag[place.clone()];
        let address = unescape(written);
        let real = real_link(&address);
        if real.as_deref() == Some(address.trim()) {
            out.push_str(tag);
            continue;
        }
        if !is_link {
            continue;
        }
        // A link ends before the next one, and the text can be the address itself.
        let ends = ["</a>", "</A>"]
            .into_iter()
            .filter_map(|end| rest.find(end));
        let end = ends.min().unwrap_or(rest.len());
        let content = &rest[..end];
        match real {
            Some(real) => {
                let real = escape(&real);
                out.push_str(&tag[..place.start]);
                out.push_str(&real);
                out.push_str(&tag[place.end..]);
                out.push_str(&content.replace(written, &real));
                rest = &rest[end..];
            }
            None => {
                out.push_str(content);
                rest = &rest[end..];
                rest = &rest[end_of_tag(rest)..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `links.test.ts` reads the same ones.
    #[test]
    fn addresses_are_found_as_in_the_page() {
        let cases: Vec<(String, Option<String>)> =
            serde_json::from_str(include_str!("../tests/links.json")).unwrap();
        assert!(cases.len() > 30);
        for (address, wanted) in cases {
            assert_eq!(
                real_link(&address).as_deref(),
                wanted.as_deref(),
                "{address}"
            );
        }
    }

    const LINK: &str = "http://mail.localhost/link?https%3A%2F%2Fexample%2Ecom%2F%3Fa%3D1%26b%3D2";
    const REAL: &str = "https://example.com/?a=1&amp;b=2";

    #[test]
    fn links_in_a_text_get_their_real_addresses() {
        let mac = LINK.replace("http://mail.localhost", "mail://localhost");
        for (html, wanted) in [
            (
                format!("<p>a <a href=\"{LINK}\"><strong>b</strong></a> c</p>"),
                format!("<p>a <a href=\"{REAL}\"><strong>b</strong></a> c</p>"),
            ),
            (
                format!("<A class='x>y' HREF='{mac}' title=\"t\">b</A>"),
                format!("<A class='x>y' HREF='{REAL}' title=\"t\">b</A>"),
            ),
            (
                format!("<a href={LINK}>b</a>"),
                format!("<a href={REAL}>b</a>"),
            ),
            // The address was copied as text and then made a link.
            (
                format!("<a href=\"{LINK}\">{LINK}</a>"),
                format!("<a href=\"{REAL}\">{REAL}</a>"),
            ),
            // Two of them, one without an address outside.
            (
                format!(
                    "<a href=\"http://mail.localhost/message/1\">x</a><a href=\"{LINK}\">y</a>"
                ),
                format!("x<a href=\"{REAL}\">y</a>"),
            ),
            (
                "<p>a<img src=\"http://mail.localhost/picture/1\" alt=\"\">b</p>".to_owned(),
                "<p>ab</p>".to_owned(),
            ),
        ] {
            assert_eq!(with_real_links(&html), wanted, "{html}");
        }
    }

    #[test]
    fn everything_else_stays() {
        for html in [
            "",
            "<p>a</p>",
            // Somebody writes about it.
            "<p>See http://mail.localhost/link?https%3A%2F%2Fexample%2Ecom or mail://localhost/x</p>",
            "<p>mail.localhost</p><a href=\"https://example.com/?u=mail.localhost\">x</a>",
            "<a href=\"http://mail.localhost:8080/\">x</a><a name=\"mail.localhost\">y</a>",
            "<img src=\"cid:0123456789abcdef0123456789abcdef\" alt=\"mail.localhost\">",
            "mail.localhost <",
            "mail.localhost <a",
            "mail.localhost <a href",
            "mail.localhost <a href=",
            "mail.localhost <a href=\"é",
            "mail.localhost <é é=1>",
            "mail.localhost </a>",
            "mail.localhost <a / = >",
        ] {
            assert_eq!(with_real_links(html), html);
        }
        // It never ends.
        let html = format!("<a href=\"{LINK}\">é");
        assert_eq!(with_real_links(&html), format!("<a href=\"{REAL}\">é"));
    }
}
