//! Made-up messages with the structures that real ones have.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::DateTime;

/// The only folder of a real account that anything is written to.
pub const FOLDER: &str = "Colimail-Test";

const TEXT: &str = "你好，这是一封测试邮件。";
/// "Hello, world" in Chinese, encoded as GBK.
const GBK: &[u8] = b"\xc4\xe3\xba\xc3\xa3\xac\xca\xc0\xbd\xe7";
/// A picture with a single pixel.
const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff!\xf9\x04\x01\0\0\0\0,\
    \0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";

#[derive(Clone, Debug)]
pub struct Sample {
    /// The whole message. Only ASCII, with CRLF at the end of lines.
    pub text: String,
    /// How many files belong to it, with pictures in the text.
    pub attachments: usize,
    /// What a reader has to see.
    pub visible: &'static str,
}

/// Returns message `number` of the batch `run`. The kind of message depends on the number.
pub fn sample(run: &str, number: u32, now: i64) -> Sample {
    let kind = number % 6;
    let (structure, attachments, visible) = match kind {
        0 => (
            part("text/plain; charset=utf-8", "", TEXT.as_bytes()),
            0,
            TEXT,
        ),
        1 => (part("text/plain; charset=gbk", "", GBK), 0, "你好，世界"),
        2 => (alternative(), 0, TEXT),
        3 => (with_files(), 3, TEXT),
        4 => (with_picture(), 1, TEXT),
        _ => (forwarded(), 1, TEXT),
    };
    let subject = STANDARD.encode(format!("测试 {number} / {kind}"));
    let date = DateTime::from_timestamp(now, 0).unwrap_or_default();
    let text = format!(
        "From: \"Colimail Test\" <test@example.com>\r\nTo: test@example.com\r\n\
         Subject: =?utf-8?B?{subject}?=\r\nDate: {}\r\n\
         Message-ID: <{run}-{number}@example.com>\r\nMIME-Version: 1.0\r\n{structure}",
        date.to_rfc2822()
    );
    Sample {
        text,
        attachments,
        visible,
    }
}

/// `headers` are additional lines, each with its end.
fn part(content_type: &str, headers: &str, data: &[u8]) -> String {
    let mut text = format!(
        "Content-Type: {content_type}\r\n{headers}Content-Transfer-Encoding: base64\r\n\r\n"
    );
    let encoded = STANDARD.encode(data);
    let mut rest = encoded.as_str();
    while !rest.is_empty() {
        let (line, next) = rest.split_at(rest.len().min(76));
        text += line;
        text += "\r\n";
        rest = next;
    }
    text
}

fn multipart(subtype: &str, parts: &[String]) -> String {
    // Parts can be nested, so every level needs a boundary of its own.
    let boundary = format!("=_{subtype}");
    let mut text = format!("Content-Type: multipart/{subtype}; boundary=\"{boundary}\"\r\n\r\n");
    for part in parts {
        text += &format!("--{boundary}\r\n{part}\r\n");
    }
    text + &format!("--{boundary}--\r\n")
}

fn alternative() -> String {
    let html = format!("<p>{TEXT}</p>");
    let parts = [
        part("text/plain; charset=utf-8", "", TEXT.as_bytes()),
        part("text/html; charset=utf-8", "", html.as_bytes()),
    ];
    multipart("alternative", &parts)
}

/// The names of the files are written in the three ways that are in use.
fn with_files() -> String {
    let name = STANDARD.encode("报告.txt");
    let encoded = format!("Content-Disposition: attachment; filename=\"=?utf-8?B?{name}?=\"\r\n");
    let extended =
        "Content-Disposition: attachment;\r\n filename*=utf-8''%E8%A1%A8%E6%A0%BC.csv\r\n";
    let simple = "Content-Disposition: attachment; filename=\"data.bin\"\r\n";
    let bytes: Vec<u8> = (0..=u8::MAX).cycle().take(20_000).collect();
    let parts = [
        alternative(),
        part("text/plain; charset=utf-8", &encoded, TEXT.as_bytes()),
        part("text/csv", extended, b"a,b\r\n1,2\r\n"),
        part("application/octet-stream", simple, &bytes),
    ];
    multipart("mixed", &parts)
}

fn with_picture() -> String {
    let html = format!("<p>{TEXT}</p><img src=\"cid:pixel@example.com\">");
    let headers = "Content-ID: <pixel@example.com>\r\n\
                   Content-Disposition: inline; filename=\"pixel.gif\"\r\n";
    let parts = [
        part("text/html; charset=utf-8", "", html.as_bytes()),
        part("image/gif", headers, GIF),
    ];
    multipart("related", &parts)
}

fn forwarded() -> String {
    let inner = format!(
        "From: other@example.com\r\nSubject: Inner\r\nMIME-Version: 1.0\r\n{}",
        with_picture()
    );
    let parts = [
        part("text/plain; charset=utf-8", "", TEXT.as_bytes()),
        format!("Content-Type: message/rfc822\r\nContent-Disposition: attachment\r\n\r\n{inner}"),
    ];
    multipart("mixed", &parts)
}
