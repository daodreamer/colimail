//! Builds the messages that the user writes, both drafts and those that are sent.

use base64::{Engine, engine::general_purpose::STANDARD};
use mail_builder::{
    MessageBuilder,
    headers::{
        address::{Address as Header, EmailAddress},
        message_id::MessageId,
        raw::Raw,
    },
    mime::MimePart,
};
use mail_parser::{DateTime, Message, html_to_text};
use url::Host;

use crate::{
    Address, BaseFont, Quotation, links::with_real_links, outgoing::with_styles,
    quotation::quoted_text, signature::without_marks,
};

/// Marks a draft of ours, so that it can be recognized on the server.
pub const DRAFT_HEADER: &str = "X-Colimail-Draft";
/// What is only of use to continue a draft, see [`Purpose::Draft`].
pub const UNFINISHED_HEADER: &str = "X-Colimail-Unfinished";
pub const ORIGIN_HEADER: &str = "X-Colimail-Origin";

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
    /// The time zone of the sender, in seconds east of UTC.
    pub utc_offset: i32,
    pub from: Option<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// What belongs into the body of the page. The plain text is made from it.
    pub html: String,
    /// For the text of the user, without the quotation.
    pub font: BaseFont,
    /// The message that this one answers or forwards. It follows the text.
    pub quotation: Option<Quotation>,
    /// Pictures that the HTML shows, also in the quotation.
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
        /// What it answers or forwards. The same rules apply.
        origin: Option<&'a str>,
    },
}

/// Adds a Bcc header to a message from [`build_message`], for the copy that only the sender gets.
/// The addresses must be [`mailable`].
pub fn with_bcc(message: &str, bcc: &[String]) -> String {
    if bcc.is_empty() {
        return message.to_owned();
    }
    format!("Bcc: {}\r\n{message}", bcc.join(",\r\n "))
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

/// The plain text version for programs that do not show HTML.
pub fn plain_text(html: &str) -> String {
    html_to_text(html).trim().to_owned()
}

/// Reads the headers that only our drafts have: the revision, what was unfinished, and what it
/// answers or forwards.
pub(crate) fn draft_headers(message: &Message<'_>) -> [Option<String>; 3] {
    let value = |name: &'static str| {
        let header = message.headers().get(name)?;
        let value = String::from_utf8_lossy(header.raw_value());
        // Undoes the folding, also that of servers.
        let value: String = value.split_whitespace().collect();
        (!value.is_empty()).then_some(value)
    };
    [DRAFT_HEADER, UNFINISHED_HEADER, ORIGIN_HEADER].map(value)
}

fn date(time: i64, utc_offset: i32) -> String {
    let minutes = utc_offset / 60;
    let local = DateTime::from_timestamp(time + i64::from(minutes) * 60);
    let zone = |value: i32| u8::try_from(value.unsigned_abs()).unwrap_or_default();
    DateTime {
        tz_before_gmt: minutes < 0,
        tz_hour: zone(minutes / 60),
        tz_minute: zone(minutes % 60),
        ..local
    }
    .to_rfc822()
}

/// Gives a message from [`build_message`] another date. Nothing else changes. `utc_offset` is the one
/// of [`NewMessage`].
pub fn with_date(message: &[u8], time: i64, utc_offset: i32) -> Vec<u8> {
    let (mut start, mut end) = (0, 0);
    let mut is_date = false;
    let mut position = 0;
    for line in message.split_inclusive(|byte| *byte == b'\n') {
        let is_continued = line.starts_with(b" ") || line.starts_with(b"\t");
        if is_date && !is_continued || line.trim_ascii().is_empty() {
            break;
        }
        if !is_date && line.len() > 5 && line[..5].eq_ignore_ascii_case(b"date:") {
            (is_date, start) = (true, position);
        }
        position += line.len();
        if is_date {
            end = position;
        }
    }
    let header = format!("Date: {}\r\n", date(time, utc_offset));
    [&message[..start], header.as_bytes(), &message[end..]].concat()
}

/// Returns a whole message. It only consists of ASCII, and its lines end with CRLF.
pub fn build_message(message: NewMessage, purpose: Purpose<'_>) -> String {
    let mut builder = MessageBuilder::new()
        .header("Date", Raw::new(date(message.date, message.utc_offset)))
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
        origin,
    } = purpose
    {
        if let Some(bcc) = addresses(message.bcc) {
            builder = builder.bcc(bcc);
        }
        builder = builder.header(DRAFT_HEADER, Raw::new(one_line(revision)));
        for (name, value) in [(UNFINISHED_HEADER, unfinished), (ORIGIN_HEADER, origin)] {
            let Some(value) = value else {
                continue;
            };
            // Lines can only be folded where there is a space.
            let parts: Vec<_> = value
                .as_bytes()
                .chunks(64)
                .map(String::from_utf8_lossy)
                .collect();
            builder = builder.header(name, Raw::new(parts.join(" ")));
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

    // The last chance to find an internal address. The quotation has none: `quote_html` refuses
    // them.
    let own = with_real_links(&message.html);
    let (style, quotation) = match &message.quotation {
        Some(quotation) => quotation.html(),
        None => Default::default(),
    };
    let body = match purpose {
        Purpose::Send => with_styles(&without_marks(&own), &message.font),
        // It should come back as it was.
        Purpose::Draft { .. } => own.clone().into_owned(),
    };
    let page = format!(
        "<!DOCTYPE html>\r\n<html><head><meta charset=\"utf-8\">{style}</head><body>{body}{quotation}\
         </body></html>\r\n"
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
    let mut text = quoted_text(&without_marks(&own)).trim().to_owned();
    if let Some(quotation) = &message.quotation {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&quotation.text());
    }
    text.push('\n');
    let text = MimePart::new("text/plain", text);
    let body = MimePart::new("multipart/alternative", vec![text, html]);
    let body = if message.attachments.is_empty() {
        body
    } else {
        let mut parts = vec![body];
        for file in message.attachments {
            let is_message = file.mime_type == "message/rfc822";
            let name = match file.filename.as_deref() {
                Some(name) => one_line(name),
                None if is_message => "message.eml".to_owned(),
                None => "attachment".to_owned(),
            };
            let mut part = if is_message && is_mailable(&file.data) {
                // It must not be encoded (RFC 2046).
                MimePart::new("message/rfc822", file.data).transfer_encoding("7bit")
            } else {
                // The builder would leave text that is almost ASCII as it is, also single line
                // feeds, which servers may change. A file has to arrive unchanged.
                MimePart::new(kind(&file.mime_type), base64_lines(&file.data))
                    .transfer_encoding("base64")
            };
            part = part.attachment(name);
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

/// About how many bytes [`build_message`] returns for texts and files with so many bytes, but never
/// much less.
pub fn encoded_size(text: u64, files: impl IntoIterator<Item = u64>) -> u64 {
    // The headers.
    const REST: u64 = 2000;
    // The headers of a part with a long name.
    const PART: u64 = 600;
    // The text is there twice, as HTML with styles and as plain text.
    let text = 5 * text + REST;
    files.into_iter().fold(text, |sum, size| {
        let encoded = size.div_ceil(3) * 4;
        // Each line has 76 letters and a line break.
        sum + encoded + encoded.div_ceil(76) * 2 + PART
    })
}

fn base64_lines(data: &[u8]) -> Vec<u8> {
    // Three bytes become four letters.
    const LINE: usize = 57;
    let mut lines = String::with_capacity(data.len().div_ceil(LINE) * 78);
    for line in data.chunks(LINE) {
        STANDARD.encode_string(line, &mut lines);
        lines.push_str("\r\n");
    }
    lines.into_bytes()
}

/// Whether every server takes this as it is.
fn is_mailable(data: &[u8]) -> bool {
    let lines = data.strip_suffix(b"\r\n").unwrap_or(data);
    lines.is_ascii()
        && !lines.contains(&0)
        && lines.split(|b| *b == b'\n').all(|line| line.len() <= 998)
        // Neither half of a line break can be alone.
        && lines.iter().filter(|b| **b == b'\r').count()
            == lines.windows(2).filter(|pair| pair == b"\r\n").count()
        && lines.iter().filter(|b| **b == b'\n').count()
            == lines.windows(2).filter(|pair| pair == b"\r\n").count()
}

/// Only a valid name of a type, in the form that parsers use. Containers, and messages that cannot
/// be sent as they are, become ordinary files.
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
