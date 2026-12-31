//! How to leave the mailing list that a message comes from (RFC 2369 and RFC 8058). The sender has
//! written all of it, so nothing here is more than an offer to the user.

use mail_parser::{Message, MessageParser};
use url::Url;

use crate::{
    Sender, parse_mailto, safe_link,
    sender::{Passed, passed_signatures},
};

const ADDRESSES: &str = "List-Unsubscribe";
const ONE_CLICK: &str = "List-Unsubscribe-Post";
/// Longer headers and addresses are not read at all.
const MAX_HEADER: usize = 64 * 1024;
const MAX_ADDRESS: usize = 8 * 1024;
const MAX_LIST: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsubscribe {
    pub way: Way,
    /// The name that the list has for programs, in lower case. Empty if it has none.
    pub list: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// A request to this address is enough. It is always one of `https`.
    OneClick(Url),
    /// A message has to be sent. This is a link that [`parse_mailto`] understands.
    Mail(String),
    /// The user has to open this page. It is always one of `https`.
    Page(Url),
}

/// Finds the best way that a message offers. There is none if it is not clear who has sent it,
/// because an answer only tells such senders that somebody reads their messages.
pub fn find_unsubscribe(raw: &[u8], sender: &Sender) -> Option<Unsubscribe> {
    if sender.doubt.is_some() {
        return None;
    }
    let message = MessageParser::default().parse(raw)?;
    let addresses: Vec<_> = values(&message, ADDRESSES)
        .iter()
        .flat_map(|value| in_brackets(value))
        .collect();
    let page = addresses.iter().find_map(|address| page(address));
    let way = match page {
        // Without a sender, nobody could tell later whose list it was.
        Some(page) if sender.address.is_some() && allows_one_click(&message) => Way::OneClick(page),
        page => {
            let mail = addresses.into_iter().find(|address| is_mail(address));
            mail.map(Way::Mail).or(page.map(Way::Page))?
        }
    };
    Some(Unsubscribe {
        way,
        list: list(&message),
    })
}

/// The values of all headers with this name. Those that no server would send are empty.
fn values(message: &Message<'_>, name: &str) -> Vec<String> {
    let headers = message.headers();
    let value = |raw: &[u8]| {
        let text = std::str::from_utf8(raw).ok()?;
        (raw.len() <= MAX_HEADER).then(|| text.to_owned())
    };
    headers
        .all(name)
        .map(|header| value(header.raw_value()).unwrap_or_default())
        .collect()
}

/// The addresses between `<` and `>`. Lines can be broken anywhere in them. Everything else is a
/// comment, or not meant for programs.
fn in_brackets(value: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut address: Option<String> = None;
    let mut depth = 0_usize;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match (&mut address, c) {
            (Some(_), '>') => found.extend(address.take()),
            (Some(text), _) => text.push(c),
            (None, '\\') if depth > 0 => drop(chars.next()),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, '<') if depth == 0 => address = Some(String::new()),
            (None, _) => {}
        }
    }
    let is_broken = |c: char| c.is_control() || c == '<';
    found
        .into_iter()
        .map(|address| address.replace([' ', '\t', '\r', '\n'], ""))
        .filter(|address| address.len() <= MAX_ADDRESS && !address.contains(is_broken))
        .collect()
}

/// International names become ASCII here, as everywhere.
fn page(address: &str) -> Option<Url> {
    let is_complete = address
        .get(..8)
        .is_some_and(|start| start.eq_ignore_ascii_case("https://"));
    let url = safe_link(address).filter(|url| is_complete && url.scheme() == "https")?;
    let has_login = !url.username().is_empty() || url.password().is_some();
    (!has_login).then_some(url)
}

fn is_mail(address: &str) -> bool {
    let mail = parse_mailto(address);
    mail.is_some_and(|mail| {
        !mail.to.is_empty() && mail.to.iter().all(|person| person.email.contains('@'))
    })
}

/// Whether the sender has asked for it and signed that. With a second header of one kind, it would
/// not be clear which one was signed.
fn allows_one_click(message: &Message<'_>) -> bool {
    let is_asked = match &*values(message, ONE_CLICK) {
        [value] => value.trim() == "List-Unsubscribe=One-Click",
        _ => false,
    };
    is_asked && values(message, ADDRESSES).len() == 1 && is_signed(message)
}

/// Whether a valid signature covers both headers.
fn is_signed(message: &Message<'_>) -> bool {
    let signatures: Vec<_> = values(message, "DKIM-Signature")
        .iter()
        .filter_map(|value| Signature::parse(value))
        .collect();
    passed_signatures(message).iter().any(|passed| {
        let mut candidates = signatures
            .iter()
            .filter(|signature| signature.may_be(passed))
            .peekable();
        // The server may not say exactly which one it means.
        candidates.peek().is_some()
            && candidates.all(|it| it.covers(ADDRESSES) && it.covers(ONE_CLICK))
    })
}

/// What matters here of a DKIM signature (RFC 6376).
struct Signature {
    domain: String,
    selector: String,
    data: String,
    headers: String,
}

impl Signature {
    /// Returns `None` if a tag is missing or there twice.
    fn parse(value: &str) -> Option<Self> {
        let tags: Vec<_> = value
            .split(';')
            .filter_map(|tag| tag.split_once('='))
            .map(|(name, value)| (name.trim(), value))
            .collect();
        let tag = |wanted: &str| {
            let mut found = tags.iter().filter(|(name, _)| *name == wanted);
            let (_, value) = found.next()?;
            let is_only = found.next().is_none();
            is_only.then(|| value.split_whitespace().collect::<String>())
        };
        Some(Self {
            domain: tag("d")?,
            selector: tag("s")?,
            data: tag("b")?,
            headers: tag("h")?,
        })
    }

    fn may_be(&self, passed: &Passed) -> bool {
        let is_domain = match (&passed.domain, &passed.identity) {
            (Some(domain), _) => domain.eq_ignore_ascii_case(&self.domain),
            // This can be below the domain that has signed.
            (None, Some(identity)) => {
                let domain = identity.rsplit('@').next().unwrap_or_default();
                let (domain, own) = (
                    domain.to_ascii_lowercase(),
                    self.domain.to_ascii_lowercase(),
                );
                let rest = domain.strip_suffix(&own);
                rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
            }
            (None, None) => false,
        };
        let is_selector = |selector: &String| selector.eq_ignore_ascii_case(&self.selector);
        let is_start = |start: &String| self.data.starts_with(&**start);
        is_domain
            && passed.selector.as_ref().is_none_or(is_selector)
            && passed.start.as_ref().is_none_or(is_start)
    }

    fn covers(&self, header: &str) -> bool {
        let mut names = self.headers.split(':');
        names.any(|name| name.eq_ignore_ascii_case(header))
    }
}

/// From `List-Id: A name <list.example>`.
fn list(message: &Message<'_>) -> String {
    let id = match &*values(message, "List-Id") {
        [value] => in_brackets(value).pop().unwrap_or_default(),
        _ => String::new(),
    };
    if id.len() > MAX_LIST {
        return String::new();
    }
    id.to_lowercase()
}
