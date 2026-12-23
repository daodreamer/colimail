//! Builds the messages that the user writes. This is the only place that does, for drafts as well as
//! for messages that are sent.

use mail_builder::{
    MessageBuilder,
    headers::{
        address::{Address as Header, EmailAddress},
        message_id::MessageId,
        raw::Raw,
    },
    mime::MimePart,
};
use mail_parser::{Message, html_to_text};
use url::Host;

use crate::Address;

/// Marks a draft of ours, so that it can be recognized on the server.
pub const DRAFT_HEADER: &str = "X-Colimail-Draft";
/// What is only of use to continue a draft, see [`Purpose::Draft`].
pub const UNFINISHED_HEADER: &str = "X-Colimail-Unfinished";

/// A file in a message.
#[derive(Clone, Debug)]
pub struct Part {
    /// What `cid:` addresses in the HTML refer to.
    pub content_id: Option<String>,
    pub filename: Option<String>,
    pub mime_type: String,
    pub data: Vec<u8>,
}

/// Everything that a message consists of. Message-IDs are without their angle brackets.
#[derive(Clone, Debug, Default)]
pub struct NewMessage {
    pub message_id: String,
    /// In Unix seconds.
    pub date: i64,
    pub from: Option<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// What belongs into the body of the page. The plain text is made from it.
    pub html: String,
    /// Pictures that the HTML shows.
    pub pictures: Vec<Part>,
    pub attachments: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose<'a> {
    /// Leaves out everything that the recipients must not see, such as Bcc.
    Send,
    Draft {
        /// Another one for every version.
        revision: &'a str,
        /// Anything in ASCII, without spaces and line breaks.
        unfinished: Option<&'a str>,
    },
}

/// Returns the address as it can be sent, or `None` if that is not possible. Domains in other
/// scripts are written with their ASCII name.
pub fn mailable(address: &str) -> Option<String> {
    let (local, domain) = address.rsplit_once('@')?;
    let is_plain = |c: char| c.is_ascii_graphic() && !r#"()<>[]:;@\,""#.contains(c);
    if local.is_empty() || !local.chars().all(is_plain) {
        return None;
    }
    match Host::parse(domain).ok()? {
        Host::Domain(domain) => Some(format!("{local}@{domain}")),
        _ => None,
    }
}

fn addresses(list: Vec<Address>) -> Option<Header<'static>> {
    let list: Vec<_> = list
        .into_iter()
        .filter_map(|address| {
            Some(Header::Address(EmailAddress {
                name: address.name.map(|name| one_line(&name).into()),
                email: mailable(&address.email)?.into(),
            }))
        })
        .collect();
    (!list.is_empty()).then_some(Header::List(list))
}

/// A line break would start another header.
fn one_line(text: &str) -> String {
    text.split(char::is_control)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text of what the user wrote, as those see it who do not show HTML.
pub fn plain_text(html: &str) -> String {
    html_to_text(html).trim().to_owned()
}

/// Reads the headers that only drafts of ours have: the revision, and what was unfinished.
pub(crate) fn draft_headers(message: &Message<'_>) -> (Option<String>, Option<String>) {
    let value = |name: &'static str| {
        let header = message.headers().get(name)?;
        let value = String::from_utf8_lossy(header.raw_value());
        // Undoes the folding, also that of servers.
        let value: String = value.split_whitespace().collect();
        (!value.is_empty()).then_some(value)
    };
    (value(DRAFT_HEADER), value(UNFINISHED_HEADER))
}

/// Returns a whole message. It only consists of ASCII, and its lines end with CRLF.
pub fn build_message(message: NewMessage, purpose: Purpose<'_>) -> String {
    let mut builder = MessageBuilder::new()
        .date(message.date)
        .message_id(one_line(&message.message_id));
    if let Some(from) = addresses(message.from.into_iter().collect()) {
        builder = builder.from(from);
    }
    if let Some(to) = addresses(message.to) {
        builder = builder.to(to);
    }
    if let Some(cc) = addresses(message.cc) {
        builder = builder.cc(cc);
    }
    if let Purpose::Draft {
        revision,
        unfinished,
    } = purpose
    {
        if let Some(bcc) = addresses(message.bcc) {
            builder = builder.bcc(bcc);
        }
        builder = builder.header(DRAFT_HEADER, Raw::new(one_line(revision)));
        if let Some(unfinished) = unfinished {
            // Lines can only be folded where there is a space.
            let parts: Vec<_> = unfinished
                .as_bytes()
                .chunks(64)
                .map(String::from_utf8_lossy)
                .collect();
            builder = builder.header(UNFINISHED_HEADER, Raw::new(parts.join(" ")));
        }
    }
    if let Some(id) = message.in_reply_to {
        builder = builder.in_reply_to(one_line(&id));
    }
    if !message.references.is_empty() {
        let ids = message.references.iter().map(|id| one_line(id));
        builder = builder.references(MessageId::new_list(ids));
    }
    builder = builder.subject(one_line(&message.subject));

    let page = format!(
        "<!DOCTYPE html>\r\n<html><head><meta charset=\"utf-8\"></head><body>{}</body></html>\r\n",
        message.html
    );
    let html = MimePart::new("text/html", page);
    let html = if message.pictures.is_empty() {
        html
    } else {
        let mut parts = vec![html];
        for picture in message.pictures {
            let mut part = MimePart::new(kind(&picture.mime_type), picture.data).inline();
            if let Some(id) = picture.content_id {
                part = part.cid(one_line(&id));
            }
            parts.push(part);
        }
        MimePart::new("multipart/related", parts)
    };
    let text = MimePart::new("text/plain", plain_text(&message.html) + "\r\n");
    let body = MimePart::new("multipart/alternative", vec![text, html]);
    let body = if message.attachments.is_empty() {
        body
    } else {
        let mut parts = vec![body];
        for file in message.attachments {
            let name = one_line(file.filename.as_deref().unwrap_or("attachment"));
            let mut part = MimePart::new(kind(&file.mime_type), file.data).attachment(name);
            if let Some(id) = file.content_id {
                part = part.cid(one_line(&id));
            }
            parts.push(part);
        }
        MimePart::new("multipart/mixed", parts)
    };
    let mut raw = Vec::new();
    builder.body(body).serialize(&mut raw);
    String::from_utf8(raw).expect("everything is encoded as ASCII")
}

/// Only what is certainly the name of a type, in the form that parsers use. Whole messages and containers would need another
/// encoding, so they are sent as ordinary files.
fn kind(mime_type: &str) -> String {
    let is_token = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
    };
    match mime_type.split_once('/') {
        Some((kind, subtype))
            if is_token(kind) && is_token(subtype) && !["multipart", "message"].contains(&kind) =>
        {
            mime_type.to_owned()
        }
        _ => "application/octet-stream".to_owned(),
    }
}
