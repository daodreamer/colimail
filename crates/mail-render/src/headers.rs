use mail_parser::MessageParser;
use serde::Serialize;

use crate::{build::draft_headers, sorting::is_bulk};

/// The decoded headers that a message list and threads need.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers {
    pub subject: Option<String>,
    pub from: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// Where the sender wants answers to go, if not to `from`.
    pub reply_to: Vec<Address>,
    /// Message IDs are without their angle brackets.
    pub message_id: Option<String>,
    /// What Outlook has replaced with a Message-ID of its own.
    pub original_message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// Sent to many people, according to [`crate::BULK_HEADERS`].
    pub is_bulk: bool,
    /// Only drafts have the others: the hidden recipients, the revision, and what could not be
    /// expressed otherwise, or got lost ([`crate::Purpose::Draft`]).
    pub bcc: Vec<Address>,
    pub draft_revision: Option<String>,
    pub draft_unfinished: Option<String>,
    pub draft_origin: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Address {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub email: String,
}

/// Parses the header lines of a message. Missing and unintelligible ones stay empty.
pub fn parse_headers(raw: &[u8]) -> Headers {
    let Some(message) = MessageParser::default().parse(raw) else {
        return Headers::default();
    };
    let headers = message.headers();
    let addresses = |lists: &mut dyn Iterator<Item = mail_parser::AddressList<'_>>| {
        let mailboxes = lists.flat_map(|list| list.mailboxes());
        mailboxes
            .filter_map(|mailbox| {
                Some(Address {
                    name: mailbox.name().and_then(text),
                    email: text(mailbox.address()?)?,
                })
            })
            .collect()
    };
    let original_message_id = headers
        .get("X-Microsoft-Original-Message-ID")
        .and_then(|header| {
            let value = String::from_utf8_lossy(header.raw_value());
            text(value.trim().trim_start_matches('<').trim_end_matches('>'))
        });
    let [draft_revision, draft_unfinished, draft_origin] = draft_headers(&message);
    Headers {
        is_bulk: is_bulk(message.headers()),
        bcc: addresses(&mut headers.all_bcc()),
        draft_revision,
        draft_unfinished,
        draft_origin,
        original_message_id,
        subject: headers.subject().and_then(text),
        from: addresses(&mut headers.all_from()),
        to: addresses(&mut headers.all_to()),
        cc: addresses(&mut headers.all_cc()),
        reply_to: addresses(&mut headers.reply_to().into_iter()),
        message_id: headers.message_id().and_then(text),
        in_reply_to: headers
            .in_reply_to()
            .and_then(|ids| ids.first())
            .and_then(text),
        references: headers
            .references()
            .iter()
            .flat_map(|ids| ids.iter())
            .filter_map(text)
            .collect(),
    }
}

fn text(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(name: Option<&str>, email: &str) -> Address {
        Address {
            name: name.map(str::to_owned),
            email: email.to_owned(),
        }
    }

    #[test]
    fn headers_are_decoded() {
        let headers = parse_headers(
            b"Subject: =?UTF-8?B?5Lit5paH?=\r\n =?UTF-8?B?6YKu5Lu2?= and more\r\n\
              From: =?gb2312?B?1tDOxA==?= <a@example.com>\r\n\
              To: \"Doe, Jane\" <b@example.com>, c@example.com\r\n\
              Cc: Friends: d@example.com, E <e@example.com>;\r\n\
              Message-ID: <1@example.com>\r\n\
              In-Reply-To: <0@example.com>\r\n\
              References: <x@example.com>\r\n <0@example.com>\r\n\
              X-Microsoft-Original-Message-ID:\r\n <old@example.com>\r\n\r\n",
        );
        let original = headers.original_message_id.as_deref();
        assert_eq!(original, Some("old@example.com"));
        assert_eq!(headers.subject.as_deref(), Some("中文邮件 and more"));
        assert_eq!(headers.from, [address(Some("中文"), "a@example.com")]);
        let to = [
            address(Some("Doe, Jane"), "b@example.com"),
            address(None, "c@example.com"),
        ];
        assert_eq!(headers.to, to);
        let cc = [
            address(None, "d@example.com"),
            address(Some("E"), "e@example.com"),
        ];
        assert_eq!(headers.cc, cc);
        assert_eq!(headers.message_id.as_deref(), Some("1@example.com"));
        assert_eq!(headers.in_reply_to.as_deref(), Some("0@example.com"));
        assert_eq!(headers.references, ["x@example.com", "0@example.com"]);
    }

    #[test]
    fn bulk_mail_is_recognized_as_when_it_is_sorted() {
        for (headers, expected) in [
            ("", false),
            ("Precedence: bulk\r\n", true),
            ("precedence:  LIST \r\n", true),
            ("Precedence: first-class\r\n", false),
            ("List-Unsubscribe: <mailto:a@list.example>\r\n", true),
            ("Feedback-ID: 1:2:3\r\n", true),
            ("X-SES-Outgoing: 1\r\n", false),
            // Not among the headers that decide.
            (
                "List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n",
                false,
            ),
        ] {
            let raw = format!("Subject: a\r\n{headers}\r\ntext");
            assert_eq!(parse_headers(raw.as_bytes()).is_bulk, expected, "{headers}");
            let sorted = crate::sort_message(raw.as_bytes());
            assert_eq!(sorted.is_bulk, expected, "{headers}");
        }
    }

    #[test]
    fn odd_headers_do_not_fail() {
        for raw in [
            &b""[..],
            b"\r\n",
            b"nonsense",
            b"Subject:\r\nFrom: \r\nTo: ;;,<>\r\nMessage-ID: <>\r\n\r\n",
            b"Subject: =?x-unknown?B?////?= \xff\xfe\r\nFrom: =?utf-8?Q?=\r\n\r\n",
            b"\0\0\0:\r\n\r\n",
        ] {
            let headers = parse_headers(raw);
            assert_eq!(headers.message_id, None, "{raw:?}");
        }
    }
}
