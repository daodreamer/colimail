//! What a reply or a forwarded message starts with (DESIGN.md section 5).

use std::collections::{HashMap, HashSet};

use mail_render::{
    Address, Headers, attachment_data, mailable, parse_content, parse_headers, picture_type,
    quote_html, text_to_quote,
};
use mail_store::{
    Blobs,
    accounts::Account,
    drafts::{File, FileKind, Import, Origin, OriginKind},
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    Result,
    api::Person,
    compose::random_id,
    drafts::{DraftContent, new_message_id},
    sync::json,
};

/// How many messages a reply refers to: the first one of the conversation, and the last ones.
const MAX_REFERENCES: usize = 30;
/// Longer ones do not fit into a line, together with the name of the header.
const MAX_ID_LENGTH: usize = 900;

/// The beginnings of subjects that mail programs add to replies, in lower case. Only those that
/// hardly anybody would use for something else.
const REPLIES: &[&str] = &[
    "re",
    "aw",
    "antw",
    "antwort",
    "sv",
    "vs",
    "odp",
    "ynt",
    "res",
    "rif",
    "bls",
    "atb",
    "απ",
    "отв",
    "ответ",
    "回复",
    "答复",
    "回覆",
    "答覆",
    "返信",
    "답장",
    "회신",
];
const FORWARDS: &[&str] = &[
    "fw",
    "fwd",
    "wg",
    "tr",
    "rv",
    "enc",
    "vb",
    "vl",
    "doorst",
    "pd",
    "ilt",
    "i̇lt",
    "пересл",
    "转发",
    "轉寄",
    "轉發",
    "转寄",
    "転送",
    "전달",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AnswerKind {
    Reply,
    ReplyAll,
    Forward,
}

/// The message that is answered or forwarded, for the words that introduce it. They are in the
/// language of the interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OriginView {
    pub kind: AnswerKind,
    pub from: Vec<Person>,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub subject: String,
    /// Unix seconds.
    pub received_at: i64,
}

/// Which message is answered, and by whom.
pub(crate) struct Question {
    pub kind: AnswerKind,
    pub message_id: i64,
    pub received_at: i64,
    /// The one that has the message.
    pub account: Account,
    /// The addresses of the user, from [`key`].
    pub own: HashSet<String>,
}

/// What two ways to write the same address have in common.
pub(crate) fn key(address: &str) -> String {
    let address = address.trim();
    mailable(address)
        .unwrap_or_else(|| address.to_owned())
        .to_lowercase()
}

/// Collects what the draft starts with, and keeps its files. This blocks.
pub(crate) fn prepare(
    raw: &[u8],
    question: &Question,
    blobs: &Blobs,
) -> Result<(Import, OriginView)> {
    let headers = parse_headers(raw);
    let parsed = parse_content(raw);
    let kind = question.kind;
    let is_forwarded = kind == AnswerKind::Forward;

    let mut pictures = HashMap::new();
    let mut attachments = Vec::new();
    for attachment in parsed.attachments {
        // Only pictures in the text matter to somebody who gets a reply.
        if !is_forwarded && attachment.content_id.is_none() {
            continue;
        }
        let Some(data) = attachment_data(raw, &attachment.path) else {
            continue;
        };
        let id = random_id();
        if let (Some(old), Some(_)) = (&attachment.content_id, picture_type(&data)) {
            pictures.entry(old.clone()).or_insert_with(|| id.clone());
        }
        attachments.push((id, attachment, data));
    }
    let html = parsed.html.unwrap_or_else(|| text_to_quote(&parsed.text));
    let scope = format!("cq-{}", random_id());
    let quote = quote_html(&html, &scope, pictures.clone(), random_id);

    let mut files = Vec::new();
    let mut keep = |id, kind, data: &[u8], filename, mime_type| {
        files.push(File {
            id,
            kind,
            blob_key: blobs.write(data)?,
            filename,
            mime_type,
            size: i64::try_from(data.len()).unwrap_or(i64::MAX),
        });
        Ok::<_, crate::Error>(())
    };
    for (id, attachment, data) in attachments {
        let old = attachment.content_id.as_ref();
        let is_shown =
            old.is_some_and(|old| quote.shown.contains(old) && pictures.get(old) == Some(&id));
        if let Some(mime_type) = picture_type(&data).filter(|_| is_shown) {
            let kind = FileKind::QuotedPicture;
            keep(id, kind, &data, None, mime_type.to_owned())?;
        }
        // The same ones that are listed when it is read.
        if is_forwarded && !(is_shown && attachment.is_inline) {
            let kind = FileKind::Attachment;
            keep(
                random_id(),
                kind,
                &data,
                attachment.filename,
                attachment.mime_type,
            )?;
        }
    }
    for (id, data) in &quote.embedded {
        let mime_type = picture_type(data).unwrap_or_default().to_owned();
        keep(id.clone(), FileKind::QuotedPicture, data, None, mime_type)?;
    }

    let (to, cc) = recipients(kind, &headers, &question.account.email, &question.own);
    let (in_reply_to, references) = if is_forwarded {
        (None, Vec::new())
    } else {
        thread(&headers)
    };
    let title = one_line(headers.subject.as_deref().unwrap_or_default());
    let content = DraftContent {
        account_id: question.account.id,
        to: to.into(),
        cc: cc.into(),
        subject: subject(kind, &title),
        quote_intro: Some(String::new()),
        ..DraftContent::default()
    };
    let start = Import {
        content: content.into_stored(),
        message_id_header: new_message_id(&question.account),
        origin: Some(Origin {
            kind: if is_forwarded {
                OriginKind::Forwarded
            } else {
                OriginKind::Answered
            },
            message_id: Some(question.message_id),
            message_id_header: headers.message_id,
        }),
        quote_html: Some(quote.html),
        in_reply_to,
        references_json: json(&references),
        files,
        revision: None,
    };
    let people = |list: Vec<Address>| {
        let person = |address: Address| {
            let address = tidy(address);
            Person {
                name: address.name,
                email: address.email,
            }
        };
        list.into_iter().map(person).collect()
    };
    let origin = OriginView {
        kind,
        from: people(headers.from),
        to: people(headers.to),
        cc: people(headers.cc),
        subject: title,
        received_at: question.received_at,
    };
    Ok((start, origin))
}

/// Encoded names and subjects can contain anything, such as lines that look like other headers.
fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_control() || c.is_whitespace() && c != ' ')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn tidy(address: Address) -> Address {
    let name = address.name.map(|name| one_line(&name));
    Address {
        name: name.filter(|name| !name.is_empty()),
        email: one_line(&address.email),
    }
}

/// Who gets the answer, in To and Cc. `me` is the address of the account that has the message, and
/// `own` are all addresses of the user.
fn recipients(
    kind: AnswerKind,
    headers: &Headers,
    me: &str,
    own: &HashSet<String>,
) -> (Vec<Address>, Vec<Address>) {
    if kind == AnswerKind::Forward {
        return Default::default();
    }
    let is_own = |address: &Address| own.contains(&key(&address.email));
    let mut seen = HashSet::new();
    // Everybody once, where they come first.
    let mut others = |list: &[Address]| -> Vec<Address> {
        let list = list.iter().filter(|address| !is_own(address));
        let list = list.filter(|address| seen.insert(key(&address.email)));
        list.cloned().map(tidy).collect()
    };
    let me = key(me);
    let is_from_me = headers.from.iter().any(|from| key(&from.email) == me);
    // Those who wait for an answer. If the user has written the message, that continues it.
    let asked = if is_from_me {
        &headers.to
    } else if headers.reply_to.iter().any(|address| !is_own(address)) {
        &headers.reply_to
    } else {
        &headers.from
    };
    let (mut to, mut cc) = match kind {
        AnswerKind::ReplyAll => {
            let mut to = others(asked);
            to.extend(others(&headers.to));
            (to, others(&headers.cc))
        }
        // It may go to another account of the user.
        _ => {
            let mut seen = HashSet::new();
            let list = asked.iter().filter(|address| {
                let key = key(&address.email);
                !(is_from_me && own.contains(&key)) && seen.insert(key)
            });
            (list.cloned().map(tidy).collect(), Vec::new())
        }
    };
    if to.is_empty() && cc.is_empty() && is_from_me {
        cc = others(&headers.cc);
    }
    if to.is_empty() {
        to = std::mem::take(&mut cc);
    }
    if to.is_empty() {
        // Nobody else has it, so these are messages of the user to themselves.
        let list = if asked.is_empty() {
            &headers.from
        } else {
            asked
        };
        to = list.iter().take(1).cloned().map(tidy).collect();
    }
    (to, cc)
}

/// Adds what the subject of an answer begins with. Of what others have added, one mark of the other
/// kind stays, so that it does not grow with every answer.
fn subject(kind: AnswerKind, original: &str) -> String {
    let is_forwarded = kind == AnswerKind::Forward;
    let mut rest = original.trim();
    let mut has_other = false;
    while let Some((was_forwarded, after)) = split_mark(rest) {
        has_other |= was_forwarded != is_forwarded;
        rest = after;
    }
    let (own, other) = if is_forwarded {
        ("Fwd: ", "Re: ")
    } else {
        ("Re: ", "Fwd: ")
    };
    let other = if has_other { other } else { "" };
    format!("{own}{other}{rest}").trim_end().to_owned()
}

/// Splits off what a mail program has added: whether that was for forwarding, and what follows.
fn split_mark(subject: &str) -> Option<(bool, &str)> {
    let end = subject.find([':', '：'])?;
    let mark = subject[..end].trim_end();
    let after = subject[end..].trim_start_matches([':', '：']).trim_start();
    // Some count, as in `Re[2]:` or `AW (3):`.
    let word = mark.trim_end_matches(|c: char| c.is_ascii_digit() || "[]()^".contains(c));
    let word = word.trim_end().to_lowercase();
    if REPLIES.contains(&word.as_str()) {
        Some((false, after))
    } else if FORWARDS.contains(&word.as_str()) {
        Some((true, after))
    } else {
        None
    }
}

/// The headers In-Reply-To and References of a reply (RFC 5322, section 3.6.4).
fn thread(original: &Headers) -> (Option<String>, Vec<String>) {
    let is_usable = |id: &&String| {
        let is_plain = |c: char| !c.is_control() && !c.is_whitespace() && !"<>".contains(c);
        id.len() <= MAX_ID_LENGTH && id.chars().all(is_plain)
    };
    let id = original.message_id.as_ref().filter(is_usable);
    let before = if original.references.is_empty() {
        original.in_reply_to.as_slice()
    } else {
        &original.references
    };
    let mut references: Vec<String> = Vec::new();
    for reference in before.iter().filter(is_usable) {
        if Some(reference) != id && !references.contains(reference) {
            references.push(reference.clone());
        }
    }
    references.extend(id.cloned());
    if references.len() > MAX_REFERENCES {
        references.drain(1..=references.len() - MAX_REFERENCES);
    }
    (id.cloned(), references)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(kind: AnswerKind, headers: &str) -> (Vec<String>, Vec<String>) {
        let own = ["me@x.org", "second@x.org"].map(key).into();
        let headers = parse_headers(format!("{headers}\r\n\r\n").as_bytes());
        let (to, cc) = recipients(kind, &headers, "Me@x.org", &own);
        let emails = |list: Vec<Address>| list.into_iter().map(|a| a.email).collect();
        (emails(to), emails(cc))
    }

    #[test]
    fn answers_go_to_the_right_people() {
        use AnswerKind::{Reply, ReplyAll};
        for (kind, headers, to, cc) in [
            (
                Reply,
                "From: a@x\r\nTo: me@x.org, b@x\r\nCc: c@x",
                "a@x",
                "",
            ),
            (
                ReplyAll,
                "From: a@x\r\nTo: ME@x.org, b@x, A@X\r\nCc: c@x, B@x, second@x.org, c@x",
                "a@x b@x",
                "c@x",
            ),
            (Reply, "From: a@x\r\nReply-To: r@x, s@x", "r@x s@x", ""),
            (
                ReplyAll,
                "From: a@x\r\nReply-To: r@x\r\nTo: me@x.org, r@x\r\nCc: c@x",
                "r@x",
                "c@x",
            ),
            // Who only asks for answers to the user means something else.
            (Reply, "From: a@x\r\nReply-To: me@x.org", "a@x", ""),
            // What the user has sent.
            (Reply, "From: me@x.org\r\nTo: b@x\r\nCc: c@x", "b@x", ""),
            (
                ReplyAll,
                "From: me@x.org\r\nTo: b@x, second@x.org\r\nCc: c@x\r\nBcc: secret@x",
                "b@x",
                "c@x",
            ),
            (Reply, "From: me@x.org\r\nCc: c@x", "c@x", ""),
            (ReplyAll, "From: me@x.org\r\nCc: c@x", "c@x", ""),
            // Nobody else is left.
            (Reply, "From: me@x.org\r\nTo: me@x.org", "me@x.org", ""),
            (ReplyAll, "From: me@x.org\r\nTo: me@x.org", "me@x.org", ""),
            (Reply, "From: me@x.org\r\nBcc: b@x", "me@x.org", ""),
            // Between the accounts of the user.
            (
                Reply,
                "From: second@x.org\r\nTo: me@x.org",
                "second@x.org",
                "",
            ),
            (
                ReplyAll,
                "From: second@x.org\r\nTo: me@x.org",
                "second@x.org",
                "",
            ),
            (
                ReplyAll,
                "From: second@x.org\r\nTo: me@x.org\r\nCc: c@x",
                "c@x",
                "",
            ),
            (Reply, "To: undisclosed-recipients:;", "", ""),
        ] {
            let split = |list: &str| -> Vec<String> {
                list.split_whitespace().map(str::to_owned).collect()
            };
            assert_eq!(
                answer(kind, headers),
                (split(to), split(cc)),
                "{kind:?} {headers}"
            );
        }
        assert_eq!(
            answer(AnswerKind::Forward, "From: a@x\r\nCc: c@x"),
            Default::default()
        );
    }

    #[test]
    fn names_cannot_look_like_headers() {
        let name = "=?utf-8?Q?A=0D=0ABcc:_b=40x?= <a@x>";
        let headers = parse_headers(format!("From: {name}\r\n\r\n").as_bytes());
        let (to, _) = recipients(AnswerKind::Reply, &headers, "me@x.org", &HashSet::new());
        assert_eq!(to[0].name.as_deref(), Some("A Bcc: b@x"));
    }

    #[test]
    fn subjects_do_not_grow() {
        use AnswerKind::{Forward, Reply};
        for (kind, original, expected) in [
            (Reply, "Hello", "Re: Hello"),
            (Forward, "Hello", "Fwd: Hello"),
            (Reply, "RE: Re: hello: you", "Re: hello: you"),
            (Reply, "回复：答复: AW: SV: 你好", "Re: 你好"),
            (Reply, "Re[2]: Antw (3) : x", "Re: x"),
            (Forward, "WG: 转发：TR : Fw: x", "Fwd: x"),
            (Reply, "Re: Fwd: AW: WG: x", "Re: Fwd: x"),
            (Forward, "Re: Fwd: AW: WG: x", "Fwd: Re: x"),
            (Reply, "Report: numbers", "Re: Report: numbers"),
            (Reply, "Red: a colour", "Re: Red: a colour"),
            (Reply, "Re:", "Re:"),
            (Reply, "", "Re:"),
        ] {
            assert_eq!(subject(kind, original), expected, "{original}");
            assert_eq!(subject(kind, expected), expected);
        }
    }

    #[test]
    fn replies_refer_to_the_conversation() {
        let with = |headers: &str| thread(&parse_headers(format!("{headers}\r\n\r\n").as_bytes()));
        let ids = |list: &str| {
            list.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            with("Message-ID: <c@x>\r\nIn-Reply-To: <b@x>\r\nReferences: <a@x> <b@x> <a@x>"),
            (Some("c@x".to_owned()), ids("a@x b@x c@x"))
        );
        assert_eq!(
            with("Message-ID: <c@x>\r\nIn-Reply-To: <b@x>"),
            (Some("c@x".to_owned()), ids("b@x c@x"))
        );
        assert_eq!(
            with("Message-ID: <c@x>"),
            (Some("c@x".to_owned()), ids("c@x"))
        );
        // Without an ID, it can still join those before.
        assert_eq!(with("References: <a@x>"), (None, ids("a@x")));
        assert_eq!(with("Subject: x"), (None, Vec::new()));

        let many: String = (0..500).map(|n| format!(" <{n}@x>\r\n")).collect();
        let (_, references) = with(&format!("References:{many}Message-ID: <last@x>"));
        assert_eq!(references.len(), MAX_REFERENCES);
        assert_eq!(references[0], "0@x");
        assert_eq!(references[1], "472@x");
        assert_eq!(references[29], "last@x");
        let long = format!("{}@x", "a".repeat(2000));
        assert_eq!(with(&format!("Message-ID: <{long}>")), (None, Vec::new()));
    }
}
