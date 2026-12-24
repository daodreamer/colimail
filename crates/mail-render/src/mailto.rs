//! Links that start a message (`mailto:`, RFC 6068). They come from messages and web pages, so only
//! what the user sees and can change before sending is taken from them.

use percent_encoding::percent_decode_str;

use crate::{Address, parse_headers, quotation::escape};

/// Longer links are not read at all.
const MAX_LENGTH: usize = 64 * 1024;
const MAX_ADDRESSES: usize = 100;
const MAX_SUBJECT: usize = 1000;

/// What a link fills in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MailTo {
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    /// Plain text.
    pub body: String,
}

/// Reads a link. Everything but recipients, the subject and the text is left out, for example files
/// to attach. Returns `None` if it is no such link or too long.
pub fn parse_mailto(link: &str) -> Option<MailTo> {
    if link.len() > MAX_LENGTH {
        return None;
    }
    let (scheme, rest) = link.trim().split_once(':')?;
    if !scheme.eq_ignore_ascii_case("mailto") {
        return None;
    }
    let rest = rest.split_once('#').map_or(rest, |(rest, _)| rest);
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut mail = MailTo::default();
    // Commas inside of an address are encoded, unlike those between two of them.
    for address in path.split(',') {
        let left = MAX_ADDRESSES.saturating_sub(mail.to.len());
        add(&mut mail.to, &decode(address), left);
    }
    for field in query.split('&') {
        let (name, value) = field.split_once('=').unwrap_or((field, ""));
        let value = decode(value);
        let count = mail.to.len() + mail.cc.len() + mail.bcc.len();
        let left = MAX_ADDRESSES.saturating_sub(count);
        match decode(name).to_ascii_lowercase().as_str() {
            "to" => add(&mut mail.to, &value, left),
            "cc" => add(&mut mail.cc, &value, left),
            "bcc" => add(&mut mail.bcc, &value, left),
            "subject" => mail.subject = one_line(&value).chars().take(MAX_SUBJECT).collect(),
            "body" => {
                if !mail.body.is_empty() {
                    mail.body.push('\n');
                }
                mail.body.push_str(&lines(&value));
            }
            _ => {}
        }
    }
    Some(mail)
}

impl MailTo {
    /// The text as the editor takes it.
    pub fn html(&self) -> String {
        let lines = self.body.lines();
        lines
            .map(|line| format!("<p>{}</p>", escape(line)))
            .collect()
    }
}

fn decode(text: &str) -> String {
    percent_decode_str(text).decode_utf8_lossy().into_owned()
}

/// Without line breaks, so that nothing can add another header.
fn one_line(text: &str) -> String {
    let words: Vec<_> = text.split(|c: char| c.is_control() || c == ' ').collect();
    let words: Vec<_> = words.into_iter().filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

fn lines(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let is_kept = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    text.chars().filter(is_kept).collect()
}

/// Adds the addresses in a text like `Name <a@example.com>, b@example.com`.
fn add(list: &mut Vec<Address>, text: &str, limit: usize) {
    let line = one_line(text);
    if line.is_empty() {
        return;
    }
    let found = parse_headers(format!("To: {line}\r\n\r\n").as_bytes()).to;
    list.extend(found.into_iter().take(limit));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emails(list: &[Address]) -> Vec<&str> {
        list.iter().map(|address| &*address.email).collect()
    }

    #[test]
    fn links_fill_in_a_message() {
        let link = "MAILTO:a@x.example,b%2Bc@x.example?subject=Hello%20World&cc=c@x.example&\
                    bcc=%22D%2C%20E%22%20%3Cd@x.example%3E&to=e@x.example&body=One%0D%0ATwo+3%0A%0A%E4%B8%AD";
        let mail = parse_mailto(link).unwrap();
        assert_eq!(
            emails(&mail.to),
            ["a@x.example", "b+c@x.example", "e@x.example"]
        );
        assert_eq!(emails(&mail.cc), ["c@x.example"]);
        assert_eq!(emails(&mail.bcc), ["d@x.example"]);
        assert_eq!(mail.bcc[0].name.as_deref(), Some("D, E"));
        assert_eq!(mail.subject, "Hello World");
        assert_eq!(mail.body, "One\nTwo+3\n\n中");
        assert_eq!(mail.html(), "<p>One</p><p>Two+3</p><p></p><p>中</p>");
    }

    #[test]
    fn a_link_can_be_almost_empty() {
        for link in [
            "mailto:",
            "mailto:?",
            "mailto:?subject=",
            "mailto:,#x",
            " mailto:?&&=&a",
        ] {
            assert_eq!(parse_mailto(link), Some(MailTo::default()), "{link}");
        }
        for link in [
            "",
            "mailto",
            "https://x.example",
            "xmailto:a@x.example",
            "a@x.example",
        ] {
            assert_eq!(parse_mailto(link), None, "{link}");
        }
    }

    /// Web pages can write any link.
    #[test]
    fn links_can_only_do_what_the_user_sees() {
        let link = "mailto:a@x.example?attach=C:%5Csecret&attachment=/etc/passwd&from=boss@x.example&\
                    in-reply-to=1&subject=A%0D%0ABcc:%20z@x.example&body=%3Cscript%3E%00%1B%3C/script%3E";
        let mail = parse_mailto(link).unwrap();
        assert_eq!(emails(&mail.to), ["a@x.example"]);
        assert!(mail.cc.is_empty() && mail.bcc.is_empty());
        assert_eq!(mail.subject, "A Bcc: z@x.example");
        assert_eq!(mail.html(), "<p>&lt;script&gt;&lt;/script&gt;</p>");
        let injected = parse_mailto("mailto:a@x.example%0D%0ABcc:z@x.example").unwrap();
        assert!(injected.bcc.is_empty());
    }

    #[test]
    fn long_links_are_cut_or_refused() {
        let many = vec!["a@x.example"; 80].join(",");
        let mail = parse_mailto(&format!("mailto:{many}?cc={many}&bcc={many}")).unwrap();
        assert_eq!((mail.to.len(), mail.cc.len(), mail.bcc.len()), (80, 20, 0));
        let body = |length| format!("mailto:?body={}", "a".repeat(length));
        assert!(parse_mailto(&body(MAX_LENGTH - 13)).is_some());
        assert!(parse_mailto(&body(MAX_LENGTH)).is_none());
        // Broken encoding.
        assert_eq!(
            parse_mailto("mailto:?subject=%FF%zz%").unwrap().subject,
            "\u{fffd}%zz%"
        );
    }
}
