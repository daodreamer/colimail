//! Whole messages as they occur in practice, and damaged ones. The samples are written here because
//! Git may change the line breaks of files.

use std::fmt::Write;

use mail_render::{Attachment, Content, attachment_data, parse_content};

/// Joins lines with the line breaks that messages have.
fn message(lines: &[&str]) -> Vec<u8> {
    let mut message = lines.join("\r\n").into_bytes();
    message.extend(b"\r\n");
    message
}

fn part<'c>(content: &'c Content, path: &str) -> &'c Attachment {
    let part = content.attachments.iter().find(|part| part.path == path);
    part.unwrap_or_else(|| panic!("{path} is missing: {:#?}", content.attachments))
}

/// What most mail programs produce: text in two versions, a picture in it, and a file.
fn typical() -> Vec<u8> {
    message(&[
        "From: a@example.com",
        "Subject: Typical",
        "MIME-Version: 1.0",
        "Content-Type: multipart/mixed; boundary=outer",
        "",
        "This is a multi-part message.",
        "--outer",
        "Content-Type: multipart/related; boundary=middle",
        "",
        "--middle",
        "Content-Type: multipart/alternative; boundary=inner",
        "",
        "--inner",
        "Content-Type: text/plain; charset=utf-8",
        "Content-Transfer-Encoding: base64",
        "",
        "5L2g5aW977yM5LiW55WM",
        "--inner",
        "Content-Type: text/html; charset=utf-8",
        "Content-Transfer-Encoding: quoted-printable",
        "",
        "<p>=E4=BD=A0=E5=A5=BD <img src=3D\"cid:logo@x\"></p>",
        "--inner--",
        "--middle",
        "Content-Type: image/png; name=logo.png",
        "Content-ID: <logo@x>",
        "Content-Disposition: inline",
        "Content-Transfer-Encoding: base64",
        "",
        "iVBORw==",
        "--middle--",
        "--outer",
        "Content-Type: APPLICATION/PDF",
        "Content-Disposition: attachment; filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf",
        "Content-Transfer-Encoding: base64",
        "",
        "JVBERi0=",
        "--outer--",
    ])
}

/// A forwarded message with an attachment of its own.
fn nested() -> Vec<u8> {
    message(&[
        "From: a@example.com",
        "Subject: Fwd",
        "MIME-Version: 1.0",
        "Content-Type: multipart/mixed; boundary=outer",
        "",
        "--outer",
        "Content-Type: text/plain",
        "",
        "See below.",
        "--outer",
        "Content-Type: message/rfc822",
        "",
        "From: b@example.com",
        "Subject: =?utf-8?B?5Y6f5aeL6YKu5Lu2?=",
        "MIME-Version: 1.0",
        "Content-Type: multipart/mixed; boundary=inner",
        "",
        "--inner",
        "Content-Type: text/html",
        "",
        "<b>Original</b>",
        "--inner",
        "Content-Type: application/zip; name=inside.zip",
        "",
        "zip",
        "--inner--",
        "--outer--",
    ])
}

#[test]
fn typical_message_is_taken_apart() {
    let raw = typical();
    let content = parse_content(&raw);
    assert_eq!(content.text, "你好，世界");
    let html = content.html.as_deref().unwrap();
    assert!(
        html.contains(r#"<p>你好 <img src="cid:logo@x"></p>"#),
        "{html}"
    );
    assert_eq!(content.preview().as_deref(), Some("你好，世界"));

    assert_eq!(content.attachments.len(), 2);
    let logo = part(&content, "1.2");
    assert_eq!(logo.content_id.as_deref(), Some("logo@x"));
    assert!(logo.is_inline && logo.mime_type == "image/png");
    let report = part(&content, "2");
    assert_eq!(report.filename.as_deref(), Some("报告.pdf"));
    assert_eq!(report.mime_type, "application/pdf");
    assert_eq!((report.size, report.is_inline), (5, false));
    assert!(content.has_attachments());

    assert_eq!(attachment_data(&raw, "2").unwrap(), b"%PDF-");
    assert_eq!(attachment_data(&raw, "1.2").unwrap(), b"\x89PNG");
    // Text is not an attachment, and neither is a part that does not exist.
    for path in ["1", "1.1.1", "3", "", "x"] {
        assert_eq!(attachment_data(&raw, path), None, "{path}");
    }
}

#[test]
fn attached_message_is_one_attachment() {
    let raw = nested();
    let content = parse_content(&raw);
    assert_eq!(content.text.trim(), "See below.");
    assert_eq!(content.html, None);
    assert_eq!(content.attachments.len(), 1);
    let original = part(&content, "2");
    assert_eq!(original.filename.as_deref(), Some("原始邮件.eml"));
    assert_eq!(original.mime_type, "message/rfc822");

    // It can be opened like any other message.
    let original = attachment_data(&raw, "2").unwrap();
    let original = parse_content(&original);
    assert_eq!(original.text.trim(), "Original");
    let inside = part(&original, "2");
    assert_eq!(inside.filename.as_deref(), Some("inside.zip"));
}

#[test]
fn text_in_other_encodings_is_readable() {
    for (charset, encoding, body, expected) in [
        ("gb2312", "base64", &b"1tDOxNPKvP4="[..], "中文邮件"),
        ("GB18030", "8bit", b"\xd6\xd0\xce\xc4", "中文"),
        ("big5", "8bit", b"\xa4\xa4\xa4\xe5", "中文"),
        ("iso-2022-jp", "7bit", b"\x1b$BF|K\\8l\x1b(B", "日本語"),
        ("euc-kr", "8bit", b"\xc7\xd1\xb1\xdb", "한글"),
        ("koi8-r", "quoted-printable", b"=F0=D2=C9", "При"),
        ("windows-1252", "quoted-printable", b"=80 =93x=94", "€ “x”"),
        ("\"utf-8\"", "QUOTED-PRINTABLE", b"=E4=B8=\r\n=AD", "中"),
        // What is wrong must not hide the rest.
        ("x-unknown", "8bit", "中文".as_bytes(), "中文"),
        ("utf-8", "x-unknown", b"plain", "plain"),
        ("utf-8", "8bit", b"a\xffb", "a\u{fffd}b"),
        ("utf-8", "base64", b"cGxh*aW4", "plain"),
        ("utf-8", "quoted-printable", b"100=% sure=", "100=% sure"),
    ] {
        let mut raw = message(&[
            "MIME-Version: 1.0",
            &format!("Content-Type: text/plain; charset={charset}"),
            &format!("Content-Transfer-Encoding: {encoding}"),
            "",
        ]);
        raw.extend(body);
        let content = parse_content(&raw);
        assert_eq!(
            content.text.trim_end_matches('='),
            expected,
            "{charset} {encoding}"
        );
        assert!(content.attachments.is_empty());
    }
}

#[test]
fn filenames_are_decoded() {
    for (disposition, expected) in [
        ("filename=\"=?gb2312?B?1tDOxA==?=.txt\"", "中文.txt"),
        (
            "filename*0*=UTF-8''%E4%B8%AD; filename*1*=%E6%96%87; filename*2=.txt",
            "中文.txt",
        ),
        ("filename*=gb2312''%D6%D0%CE%C4.txt", "中文.txt"),
        (r#"filename="a \"b\".txt""#, "a _b_.txt"),
        ("filename=\"../../x.txt\"", "x.txt"),
    ] {
        let raw = message(&[
            "Content-Type: application/octet-stream",
            &format!("Content-Disposition: attachment; {disposition}"),
            "",
            "data",
        ]);
        let content = parse_content(&raw);
        let name = part(&content, "1").filename.as_deref();
        assert_eq!(name, Some(expected), "{disposition}");
        assert_eq!(attachment_data(&raw, "1").unwrap().trim_ascii(), b"data");
    }
}

#[test]
fn messages_without_proper_headers_are_shown() {
    assert_eq!(parse_content(b""), Content::default());
    for raw in [
        &b"\r\nJust text\r\n"[..],
        b"Subject: No MIME headers\r\n\r\nJust text\r\n",
        b"Subject: Unix line breaks\n\nJust text\n",
        b"Content-Type: nonsense\r\n\r\nJust text",
        b"Content-Type:\r\nContent-Transfer-Encoding:\r\n\r\nJust text",
        b"Just text",
    ] {
        let content = parse_content(raw);
        let shown = content.text.trim() == "Just text";
        let path = content.attachments.first().map(|part| part.path.as_str());
        let kept = path.and_then(|path| attachment_data(raw, path));
        let kept = kept.is_some_and(|data| data == b"Just text");
        assert!(
            shown || kept,
            "{:?}: {content:?}",
            String::from_utf8_lossy(raw)
        );
    }
}

#[test]
fn damaged_structure_keeps_what_there_is() {
    // The end is missing, as after an interrupted transfer.
    let raw = typical();
    let end = raw.len() - 30;
    let content = parse_content(&raw[..end]);
    assert_eq!(content.text, "你好，世界");
    assert_eq!(content.attachments.len(), 2);

    // The boundary is never used.
    let raw = message(&[
        "Content-Type: multipart/mixed; boundary=other",
        "",
        "--real",
        "Content-Type: text/plain",
        "",
        "Text",
        "--real--",
    ]);
    let content = parse_content(&raw);
    let data = attachment_data(&raw, "1").unwrap_or_default();
    let data = String::from_utf8(data).unwrap();
    assert!(
        content.text.contains("Text") || data.contains("Text"),
        "{content:?}"
    );
}

#[test]
fn nothing_gets_lost_in_unusual_structures() {
    // An invitation has a third version that is not text to read.
    let raw = message(&[
        "Content-Type: multipart/alternative; boundary=b",
        "",
        "--b",
        "Content-Type: text/plain",
        "",
        "Meeting",
        "--b",
        "Content-Type: text/html",
        "",
        "<p>Meeting</p>",
        "--b",
        "Content-Type: text/calendar; method=REQUEST",
        "",
        "BEGIN:VCALENDAR",
        "--b--",
    ]);
    let content = parse_content(&raw);
    assert_eq!(content.text.trim(), "Meeting");
    assert_eq!(part(&content, "3").mime_type, "text/calendar");

    // A picture between two texts, as Apple Mail sends it.
    let raw = message(&[
        "Content-Type: multipart/mixed; boundary=b",
        "",
        "--b",
        "Content-Type: text/plain",
        "",
        "Before",
        "--b",
        "Content-Type: image/jpeg; name=photo.jpg",
        "Content-Disposition: inline",
        "",
        "jpeg",
        "--b",
        "Content-Type: text/plain",
        "",
        "After",
        "--b--",
    ]);
    let content = parse_content(&raw);
    assert!(content.text.contains("Before") && content.text.contains("After"));
    assert_eq!(part(&content, "2").filename.as_deref(), Some("photo.jpg"));
    assert_eq!(attachment_data(&raw, "2").unwrap(), b"jpeg");

    // A scanner that sends nothing but the file.
    let raw = message(&["Content-Type: application/pdf; name=scan.pdf", "", "pdf"]);
    let content = parse_content(&raw);
    assert!(content.text.is_empty() && content.has_attachments());
    assert_eq!(part(&content, "1").filename.as_deref(), Some("scan.pdf"));
}

/// The sender can nest parts as deep as they like, and use as many as they like.
#[test]
fn extreme_structures_are_harmless() {
    let mut deep = String::new();
    for level in 0..5000 {
        write!(
            deep,
            "Content-Type: multipart/mixed; boundary=b{level}\r\n\r\n--b{level}\r\n"
        )
        .unwrap();
    }
    parse_content(deep.as_bytes());

    let mut messages = String::new();
    for _ in 0..5000 {
        messages.push_str("Content-Type: message/rfc822\r\n\r\n");
    }
    parse_content(messages.as_bytes());

    let mut wide = "Content-Type: multipart/mixed; boundary=b\r\n\r\n".to_owned();
    for _ in 0..50_000 {
        wide.push_str("--b\r\nContent-Type: image/png\r\n\r\nx\r\n");
    }
    let content = parse_content(wide.as_bytes());
    assert!(content.attachments.len() > 1000);
}

/// Damages the samples at random places. The numbers are always the same, so a failure can be
/// repeated.
#[test]
fn damaged_messages_never_panic() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = move |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % limit as u64) as usize
    };
    let pieces: [&[u8]; 12] = [
        b"\r\n",
        b"\r\n\r\n",
        b"--outer",
        b"--outer--",
        b"--inner\r\n",
        b"=?utf-8?B?",
        b"?=",
        b"=",
        b";",
        b"\"",
        b"\xff\xfe\0",
        b"Content-Type: message/rfc822\r\n\r\n",
    ];
    for sample in [typical(), nested()] {
        for _ in 0..4000 {
            let mut raw = sample.clone();
            for _ in 0..=random(6) {
                let position = random(raw.len());
                match random(4) {
                    0 => raw[position] = random(256) as u8,
                    1 => {
                        raw.splice(
                            position..position,
                            pieces[random(pieces.len())].iter().copied(),
                        );
                    }
                    2 => {
                        let end = (position + random(60)).min(raw.len());
                        raw.drain(position..end);
                    }
                    _ => raw.truncate(position.max(1)),
                }
                if raw.is_empty() {
                    raw.push(b'x');
                }
            }
            let content = parse_content(&raw);
            content.preview();
            for part in &content.attachments {
                let data = attachment_data(&raw, &part.path).expect("listed parts exist");
                assert_eq!(data.len(), part.size);
            }
        }
    }
}
