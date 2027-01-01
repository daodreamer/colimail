//! What a draft consists of, for the interface, the database and the server.

use std::collections::{HashMap, HashSet};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Local};
use mail_render::{
    Address, BaseFont, Content as Parsed, NewMessage, Part, Purpose, Quotation, attachment_data,
    build_message, encoded_size, find_quotation, mailable, own_html, parse_content, parse_headers,
    picture_type, plain_text, quote_html, with_real_links,
};
use mail_store::{
    Blobs,
    accounts::{Account, Provider},
    drafts::{Content, Draft, File, FileKind, Import, Origin, OriginKind, Sizes, Summary, Whole},
    search::Words,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use tracing::warn;
use ts_rs::TS;

use crate::{Error, Result, compose::random_id, sync::json};

/// Somebody to send to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Recipient {
    pub name: Option<String>,
    /// What was typed, if that is not a valid address.
    pub address: String,
    pub is_valid: bool,
}

/// The line for To, Cc or Bcc.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Recipients {
    pub list: Vec<Recipient>,
    /// What is still being typed.
    pub text: String,
}

impl Recipients {
    /// The addresses as servers get them, or `None` if something is not an address.
    fn envelope(&self) -> Option<Vec<String>> {
        if self.is_unfinished() {
            return None;
        }
        let list = self.list.iter();
        list.map(|recipient| mailable(&recipient.address)).collect()
    }

    fn is_empty(&self) -> bool {
        self.list.is_empty() && self.text.trim().is_empty()
    }

    pub(crate) fn addresses(&self) -> Vec<Address> {
        let valid = self.list.iter().filter(|recipient| recipient.is_valid);
        let address = |recipient: &Recipient| Address {
            name: recipient.name.clone(),
            email: recipient.address.clone(),
        };
        valid.map(address).collect()
    }

    /// Whether a message has less than this.
    fn is_unfinished(&self) -> bool {
        let is_whole = |recipient: &Recipient| {
            recipient.is_valid && mailable(&recipient.address).is_some_and(|a| a.is_ascii())
        };
        !self.text.trim().is_empty() || !self.list.iter().all(is_whole)
    }

    fn from_json(json: Option<&str>) -> Self {
        json.and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }

    pub(crate) fn to_json(&self) -> Option<String> {
        (!self.is_empty()).then(|| serde_json::to_string(self).expect("plain strings serialize"))
    }
}

impl From<Vec<Address>> for Recipients {
    fn from(addresses: Vec<Address>) -> Self {
        let recipient = |address: Address| Recipient {
            is_valid: mailable(&address.email).is_some(),
            name: address.name,
            address: address.email,
        };
        Self {
            list: addresses.into_iter().map(recipient).collect(),
            text: String::new(),
        }
    }
}

/// Everything that the user can change about a draft.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DraftContent {
    pub account_id: i64,
    pub to: Recipients,
    pub cc: Recipients,
    pub bcc: Recipients,
    pub subject: String,
    /// The text from the editor. It refers to pictures as `cid:<id>`.
    pub html: String,
    /// The introduction of the quoted message, as plain text. `null` leaves that message out.
    pub quote_intro: Option<String>,
    /// The IDs of attachments that were removed in this window.
    pub removed_files: Vec<String>,
}

impl DraftContent {
    pub(crate) fn of(draft: &Draft) -> Self {
        let content = &draft.content;
        Self {
            account_id: content.account_id,
            to: Recipients::from_json(content.to_json.as_deref()),
            cc: Recipients::from_json(content.cc_json.as_deref()),
            bcc: Recipients::from_json(content.bcc_json.as_deref()),
            subject: content.subject.clone(),
            // Older drafts can contain unclean pasted HTML.
            html: with_real_links(&content.body_html).into_owned(),
            quote_intro: content.quote_intro.clone(),
            removed_files: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        let html = ["<p>", "</p>", "<br>"]
            .iter()
            .fold(own_html(&self.html), |html, tag| html.replace(tag, ""));
        [&self.to, &self.cc, &self.bcc].iter().all(|r| r.is_empty())
            && self.subject.trim().is_empty()
            && html.trim().is_empty()
            && self.quote_intro.is_none()
    }

    pub(crate) fn into_stored(self) -> Content {
        Content {
            account_id: self.account_id,
            to_json: self.to.to_json(),
            cc_json: self.cc.to_json(),
            bcc_json: self.bcc.to_json(),
            subject: self.subject,
            body_html: self.html,
            quote_intro: self.quote_intro,
            removed_files: self.removed_files,
        }
    }

    /// Long texts take a while.
    pub(crate) fn summary(&self, account: &Account) -> Summary {
        let text = plain_text(&self.html);
        Summary {
            from_json: json(&[sender(account)]),
            to_json: json(&self.to.addresses()),
            cc_json: json(&self.cc.addresses()),
            words: Words::new(&text),
            preview: Parsed {
                text,
                ..Parsed::default()
            }
            .preview(),
            is_empty: self.is_empty(),
        }
    }
}

/// Whom a server is told to send a message to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Envelope {
    /// Everybody, only once.
    pub recipients: Vec<String>,
    /// Those that nobody else learns about.
    pub bcc: Vec<String>,
}

impl DraftContent {
    pub(crate) fn envelope(&self) -> Result<Envelope> {
        let [to, cc, bcc] = [&self.to, &self.cc, &self.bcc].map(Recipients::envelope);
        let (Some(to), Some(cc), Some(bcc)) = (to, cc, bcc) else {
            return Err(Error::InvalidRecipients);
        };
        let mut seen = HashSet::new();
        // Nobody uses two addresses that only differ in this.
        let mut new = |address: &String| seen.insert(address.to_ascii_lowercase());
        let mut recipients: Vec<_> = to.into_iter().chain(cc).filter(&mut new).collect();
        let bcc: Vec<_> = bcc.into_iter().filter(&mut new).collect();
        recipients.extend(bcc.iter().cloned());
        if recipients.is_empty() {
            return Err(Error::NoRecipients);
        }
        Ok(Envelope { recipients, bcc })
    }
}

fn sender(account: &Account) -> Address {
    Address {
        name: account.display_name.clone(),
        email: account.email.clone(),
    }
}

/// What a message cannot express about its recipients, see [`mail_render::UNFINISHED_HEADER`].
#[derive(Default, Serialize, Deserialize)]
struct Unfinished {
    to: Recipients,
    cc: Recipients,
    bcc: Recipients,
}

/// See [`mail_render::ORIGIN_HEADER`].
#[derive(Serialize, Deserialize)]
struct SavedOrigin {
    is_forwarded: bool,
    message_id: Option<String>,
}

/// The message that a draft quotes, if it does.
pub(crate) fn quotation(draft: &Draft, quote_html: Option<String>) -> Option<Quotation> {
    Some(Quotation {
        intro: draft.content.quote_intro.clone()?,
        html: quote_html?,
        is_answered: !is_forwarded(draft),
    })
}

pub(crate) fn is_forwarded(draft: &Draft) -> bool {
    let origin = draft.origin.as_ref();
    origin.is_some_and(|origin| origin.kind == OriginKind::Forwarded)
}

/// A Message-ID that nobody else has. The domain is that of the sender, as usual.
pub(crate) fn new_message_id(account: &Account) -> String {
    let domain = mailable(&account.email).and_then(|address| {
        let (_, domain) = address.rsplit_once('@')?;
        Some(domain.to_owned())
    });
    format!(
        "{}@{}",
        random_id(),
        domain.as_deref().unwrap_or("localhost")
    )
}

/// The largest message that is ever built. It is in memory as a whole.
const MAX_MESSAGE_BYTES: u64 = 150 * 1024 * 1024;

/// How many bytes an encoded message of the account can have. Until its server has said so, these
/// are the announced limits of the providers. There is no usual limit for others.
pub(crate) fn max_size(account: &Account) -> u64 {
    let announced = account
        .max_message_size
        .and_then(|size| size.try_into().ok());
    let usual = match account.provider {
        Provider::Gmail => 35_882_577,
        Provider::Gmx => 141_557_760,
        Provider::Outlook | Provider::Other => MAX_MESSAGE_BYTES,
    };
    announced.unwrap_or(usual).min(MAX_MESSAGE_BYTES)
}

/// About how large the message is that a draft becomes.
pub(crate) fn message_size(sizes: &Sizes) -> u64 {
    let files = sizes.files.iter().map(|&size| size.unsigned_abs());
    encoded_size(sizes.text.unsigned_abs(), files)
}

/// Whether it is too large even before the message is built.
pub(crate) fn is_surely_above(estimate: u64, limit: u64) -> bool {
    estimate - estimate / 20 > limit
}

/// How many seconds the time zone of this computer is ahead of UTC at a time, which depends on
/// daylight saving.
pub(crate) fn utc_offset(time: i64) -> i32 {
    DateTime::from_timestamp(time, 0).map_or(0, |time| {
        time.with_timezone(&Local).offset().local_minus_utc()
    })
}

/// Returns the message that is sent. This blocks.
pub(crate) fn build_outgoing(
    whole: Whole,
    account: &Account,
    blobs: &Blobs,
    font: BaseFont,
    now: i64,
) -> Result<String> {
    let message = NewMessage {
        utc_offset: utc_offset(now),
        font,
        ..compose(whole, account, blobs, now, true)?
    };
    Ok(build_message(message, Purpose::Send))
}

/// Collects everything that a message consists of, reading its files. This blocks. An unreadable
/// picture is only left out if the message is not final.
fn compose(
    whole: Whole,
    account: &Account,
    blobs: &Blobs,
    now: i64,
    is_final: bool,
) -> Result<NewMessage> {
    let Whole {
        draft,
        files,
        quote_html,
    } = whole;
    let content = DraftContent::of(&draft);
    let quotation = quotation(&draft, quote_html);
    let (mut pictures, mut attachments) = (Vec::new(), Vec::new());
    for file in files {
        let is_picture = file.kind != FileKind::Attachment;
        let is_quoted = quotation
            .as_ref()
            .is_some_and(|q| q.html.contains(&file.id));
        if is_picture && !is_quoted && !content.html.contains(&file.id) {
            // It was deleted from the text.
            continue;
        }
        let data = match blobs.read(&file.blob_key) {
            Ok(data) => data,
            Err(mail_store::Error::BlobUnreadable) if is_picture && !is_final => {
                // The text is worth more than waiting for something that will not come back.
                warn!(draft = draft.id, "a picture of a draft is unreadable");
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let part = Part {
            content_id: is_picture.then(|| file.id.clone()),
            filename: file.filename.clone(),
            mime_type: file.mime_type.clone(),
            data,
        };
        if is_picture {
            pictures.push(part);
        } else {
            attachments.push(part);
        }
    }
    let references = draft.references_json.as_deref();
    Ok(NewMessage {
        message_id: draft.message_id_header,
        date: now,
        utc_offset: 0,
        from: Some(sender(account)),
        to: content.to.addresses(),
        cc: content.cc.addresses(),
        bcc: content.bcc.addresses(),
        subject: content.subject,
        in_reply_to: draft.in_reply_to,
        references: references
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default(),
        html: content.html,
        // Only matters for a message that is sent.
        font: BaseFont::default(),
        quotation,
        pictures,
        attachments,
    })
}

/// Returns the message that the server gets as a draft. This blocks.
pub(crate) fn build_draft(
    whole: Whole,
    account: &Account,
    blobs: &Blobs,
    revision: &str,
    now: i64,
) -> Result<String> {
    let DraftContent { to, cc, bcc, .. } = DraftContent::of(&whole.draft);
    let origin = whole.draft.origin.as_ref().map(|origin| {
        let json = serde_json::to_vec(&SavedOrigin {
            is_forwarded: origin.kind == OriginKind::Forwarded,
            message_id: origin.message_id_header.clone(),
        });
        STANDARD.encode(json.expect("plain strings serialize"))
    });
    let message = compose(whole, account, blobs, now, false)?;
    let is_unfinished = [&to, &cc, &bcc].iter().any(|r| r.is_unfinished());
    let unfinished = is_unfinished.then(|| {
        let json = serde_json::to_vec(&Unfinished { to, cc, bcc });
        STANDARD.encode(json.expect("plain strings serialize"))
    });
    let purpose = Purpose::Draft {
        revision,
        unfinished: unfinished.as_deref(),
        origin: origin.as_deref(),
    };
    Ok(build_message(message, purpose))
}

/// Reads a draft that the server has, and keeps its files. This blocks.
pub(crate) fn read_draft(raw: &[u8], blobs: &Blobs) -> Result<Import> {
    let headers = parse_headers(raw);
    let parsed = parse_content(raw);
    let mut html = match parsed.html {
        Some(html) => html,
        None => paragraphs(&parsed.text),
    };
    let mut files = Vec::new();
    for attachment in &parsed.attachments {
        let Some(data) = attachment_data(raw, &attachment.path) else {
            continue;
        };
        let id = random_id();
        // What the text does not show would otherwise be lost.
        let kind = picture_type(&data).filter(|_| {
            let content_id = attachment.content_id.as_deref();
            content_id.is_some_and(|old| refer_to(&mut html, old, &id))
        });
        files.push(File {
            id,
            kind: match kind {
                Some(_) => FileKind::Picture,
                None => FileKind::Attachment,
            },
            size: i64::try_from(data.len()).unwrap_or(i64::MAX),
            blob_key: blobs.write(&data)?,
            filename: attachment.filename.clone(),
            mime_type: kind.unwrap_or(&attachment.mime_type).to_owned(),
        });
    }

    let mut origin = headers.draft_origin.and_then(|text| {
        let origin: SavedOrigin = serde_json::from_slice(&STANDARD.decode(text).ok()?).ok()?;
        Some(Origin {
            kind: if origin.is_forwarded {
                OriginKind::Forwarded
            } else {
                OriginKind::Answered
            },
            message_id: None,
            message_id_header: origin.message_id,
        })
    });
    if origin.is_none() && headers.in_reply_to.is_some() {
        origin = Some(Origin {
            kind: OriginKind::Answered,
            message_id: None,
            message_id_header: headers.in_reply_to.clone(),
        });
    }
    let (mut quote_intro, mut quoted) = (None, None);
    if let Some(found) = find_quotation(&html) {
        let pictures = files.iter().filter(|file| file.kind == FileKind::Picture);
        let pictures: HashMap<_, _> = pictures
            .map(|file| (file.id.clone(), file.id.clone()))
            .collect();
        let quote = quote_html(&found.html, &found.scope, pictures, random_id);
        for file in &mut files {
            if file.kind == FileKind::Picture && quote.shown.contains(&file.id) {
                file.kind = FileKind::QuotedPicture;
            }
        }
        for (id, data) in quote.embedded {
            files.push(File {
                id,
                kind: FileKind::QuotedPicture,
                size: i64::try_from(data.len()).unwrap_or(i64::MAX),
                blob_key: blobs.write(&data)?,
                filename: None,
                mime_type: picture_type(&data).unwrap_or_default().to_owned(),
            });
        }
        html = found.text;
        quote_intro = Some(found.intro);
        quoted = Some(quote.html);
        origin.get_or_insert(Origin {
            kind: if found.is_answered {
                OriginKind::Answered
            } else {
                OriginKind::Forwarded
            },
            message_id: None,
            message_id_header: None,
        });
    }
    let unfinished = headers.draft_unfinished.and_then(|text| {
        let json = STANDARD.decode(text).ok()?;
        serde_json::from_slice::<Unfinished>(&json).ok()
    });
    let Unfinished { to, cc, bcc } = unfinished.unwrap_or_else(|| Unfinished {
        to: headers.to.into(),
        cc: headers.cc.into(),
        bcc: headers.bcc.into(),
    });
    let content = DraftContent {
        to,
        cc,
        bcc,
        subject: headers.subject.unwrap_or_default(),
        html,
        quote_intro,
        ..DraftContent::default()
    };
    Ok(Import {
        origin,
        quote_html: quoted,
        content: content.into_stored(),
        message_id_header: headers.message_id.unwrap_or_default(),
        in_reply_to: headers.in_reply_to,
        references_json: json(&headers.references),
        files,
        revision: headers.draft_revision,
    })
}

/// Gives a picture another ID in the HTML. Returns whether it is there at all.
fn refer_to(html: &mut String, old: &str, new: &str) -> bool {
    let encoded = utf8_percent_encode(old, NON_ALPHANUMERIC).to_string();
    // Most programs only encode what they must.
    let common = old.replace('@', "%40");
    let mut is_found = false;
    for old in [old, &encoded, &common] {
        for quote in ["\"", "'", "&quot;", "&#39;"] {
            let address = format!("cid:{old}{quote}");
            if html.contains(&address) {
                *html = html.replace(&address, &format!("cid:{new}{quote}"));
                is_found = true;
            }
        }
    }
    is_found
}

/// Turns plain text into HTML with the same lines.
fn paragraphs(text: &str) -> String {
    let escape = |line: &str| {
        line.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let lines = text.trim_end().lines();
    lines
        .map(|line| format!("<p>{}</p>", escape(line)))
        .collect()
}

#[cfg(test)]
mod tests {
    use mail_store::{MemorySecretStore, Store};

    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

    fn recipient(address: &str, is_valid: bool) -> Recipient {
        Recipient {
            name: is_valid.then(|| "名字".to_owned()),
            address: address.to_owned(),
            is_valid,
        }
    }

    fn account() -> Account {
        Account {
            id: 1,
            email: "me@example.com".to_owned(),
            login_name: None,
            display_name: Some("我".to_owned()),
            provider: mail_store::accounts::Provider::Other,
            auth_kind: mail_store::accounts::AuthKind::Password,
            imap: server(),
            smtp: server(),
            state: mail_store::accounts::AccountState::Active,
            max_message_size: None,
        }
    }

    fn server() -> mail_store::accounts::Server {
        mail_store::accounts::Server {
            host: "h".to_owned(),
            port: 1,
            tls: mail_store::accounts::TlsMode::Implicit,
        }
    }

    fn draft(content: DraftContent) -> Draft {
        Draft {
            id: 1,
            message_id: None,
            message_id_header: "id@example.com".to_owned(),
            content: content.into_stored(),
            in_reply_to: Some("parent@example.com".to_owned()),
            references_json: Some(r#"["root@example.com","parent@example.com"]"#.to_owned()),
            version: 1,
            uploaded_version: 0,
            is_open: true,
            is_empty: false,
            is_raw: false,
            origin: None,
            is_detached: false,
            attempts: 0,
            last_error: None,
            updated_at: 0,
        }
    }

    #[test]
    fn a_draft_comes_back_from_the_server_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
        let blobs = store.blobs();
        let file = |id: &str, kind, data: &[u8], name: Option<&str>| File {
            id: id.to_owned(),
            kind,
            blob_key: blobs.write(data).unwrap(),
            filename: name.map(str::to_owned),
            mime_type: "image/png".to_owned(),
            size: 8,
        };
        let shown = "0123456789abcdef0123456789abcdef";
        let content = DraftContent {
            account_id: 0,
            to: Recipients {
                list: vec![recipient("a@example.com", true), recipient("张三", false)],
                text: "b@exam".to_owned(),
            },
            cc: Recipients::default(),
            bcc: vec![Address {
                name: None,
                email: "c@example.com".to_owned(),
            }]
            .into(),
            subject: "主题".to_owned(),
            html: format!(r#"<p>你好</p><p></p><p><img src="cid:{shown}" width="3"></p>"#),
            quote_intro: None,
            removed_files: Vec::new(),
        };
        let files = [
            file(shown, FileKind::Picture, PNG, None),
            file("unused", FileKind::Picture, PNG, None),
            file("attached", FileKind::Attachment, b"data", Some("文件.png")),
        ];
        let draft = draft(content.clone());
        let whole = Whole {
            draft: draft.clone(),
            files: files.to_vec(),
            quote_html: None,
        };
        let raw = build_draft(whole, &account(), blobs, "rev", 5).unwrap();
        assert!(!raw.contains("unused"));

        let import = read_draft(raw.as_bytes(), blobs).unwrap();
        assert_eq!(import.revision.as_deref(), Some("rev"));
        assert_eq!(import.message_id_header, "id@example.com");
        assert_eq!(import.in_reply_to, draft.in_reply_to);
        assert_eq!(import.references_json, draft.references_json);
        let [picture, attachment] = &import.files[..] else {
            panic!("{:?}", import.files);
        };
        assert_eq!(picture.kind, FileKind::Picture);
        assert_eq!(blobs.read(&picture.blob_key).unwrap(), PNG);
        assert_eq!(attachment.kind, FileKind::Attachment);
        assert_eq!(attachment.filename.as_deref(), Some("文件.png"));
        assert_eq!(blobs.read(&attachment.blob_key).unwrap(), b"data");

        let mut again = self::draft(DraftContent::default());
        again.content = import.content;
        let again = DraftContent::of(&again);
        assert!(
            again
                .html
                .contains(&content.html.replace(shown, &picture.id))
        );
        assert_eq!(
            DraftContent {
                html: content.html.clone(),
                ..again
            },
            content
        );
    }

    #[test]
    fn drafts_of_other_programs_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
        let plain = "To: A <a@example.com>\r\nBcc: b@example.com\r\nSubject: Hi\r\n\r\n\
                     1 < 2 & 3\r\n\r\nend\r\n";
        let import = read_draft(plain.as_bytes(), store.blobs()).unwrap();
        assert_eq!(
            import.content.body_html,
            "<p>1 &lt; 2 &amp; 3</p><p></p><p>end</p>"
        );
        assert_eq!(import.revision, None);
        assert!(import.content.bcc_json.unwrap().contains("b@example.com"));

        // One picture is shown, and one is not.
        let picture = |id: &str| {
            format!(
                "--x\r\nContent-Type: image/png\r\nContent-ID: <{id}>\r\n\
                 Content-Disposition: inline\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
                STANDARD.encode(PNG)
            )
        };
        let html = format!(
            "Content-Type: multipart/related; boundary=x\r\n\r\n--x\r\nContent-Type: text/html\r\n\
             \r\n<b>Hi</b><img src='cid:one%40host'>\r\n{}{}--x--\r\n",
            picture("one@host"),
            picture("two@host")
        );
        let import = read_draft(html.as_bytes(), store.blobs()).unwrap();
        let kinds: Vec<_> = import.files.iter().map(|file| file.kind).collect();
        assert_eq!(kinds, [FileKind::Picture, FileKind::Attachment]);
        let address = format!("'cid:{}'", import.files[0].id);
        assert!(import.content.body_html.contains(&address));
    }

    #[test]
    fn empty_drafts_are_recognized() {
        let with = |html: &str, subject: &str| DraftContent {
            html: html.to_owned(),
            subject: subject.to_owned(),
            ..DraftContent::default()
        };
        assert!(with("<p></p><p><br></p>", " ").is_empty());
        assert!(!with("<p></p>", "x").is_empty());
        assert!(!with("<p><img src=\"cid:1\"></p>", "").is_empty());
        assert!(!with("<p>x</p>", "").is_empty());
        let mut content = with("", "");
        content.cc.text = "a".to_owned();
        assert!(!content.is_empty());
    }
}
