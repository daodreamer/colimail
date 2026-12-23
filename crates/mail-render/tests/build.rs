//! What is built here has to say the same when it is read again.

use mail_render::{
    Address, NewMessage, Part, Purpose, attachment_data, build_message, mailable, parse_content,
    parse_headers, plain_text,
};

const PICTURE: &str = "0123456789abcdef0123456789abcdef";
const DRAFT: Purpose<'_> = Purpose::Draft {
    revision: "r1",
    unfinished: None,
};

fn address(name: Option<&str>, email: &str) -> Address {
    Address {
        name: name.map(str::to_owned),
        email: email.to_owned(),
    }
}

fn message() -> NewMessage {
    NewMessage {
        message_id: "abc@example.com".to_owned(),
        date: 1_700_000_000,
        from: Some(address(Some("张三, 销售部"), "me@example.com")),
        to: vec![
            address(Some("Doe, \"JD\" Jane"), "b@example.com"),
            address(None, "c@例子.cn"),
            address(Some(&"很长的名字".repeat(12)), "d@example.com"),
        ],
        cc: vec![address(Some("Émile"), "e@example.com")],
        bcc: vec![address(Some("密"), "secret@example.com")],
        subject: "季度报告：".to_owned() + &"第二部分的说明 and more ".repeat(12),
        in_reply_to: Some("parent@example.com".to_owned()),
        references: (0..30).map(|n| format!("ref{n}@example.com")).collect(),
        html: format!(
            "<p>你好 &amp; <strong>welcome</strong></p><p></p><p><img src=\"cid:{PICTURE}\" \
             width=\"20\"></p><p>{}</p>",
            "没有空格的长段落".repeat(400)
        ),
        pictures: vec![Part {
            content_id: Some(PICTURE.to_owned()),
            filename: None,
            mime_type: "image/png".to_owned(),
            data: (0..=255).cycle().take(5000).collect(),
        }],
        attachments: Vec::new(),
    }
}

#[test]
fn everything_can_be_read_back() {
    let new = message();
    let raw = build_message(new.clone(), DRAFT);
    assert!(raw.is_ascii());
    let is_line = |line: &str| line.len() <= 998 && !line.contains(['\r', '\n']);
    assert!(raw.split("\r\n").all(is_line));

    let headers = parse_headers(raw.as_bytes());
    assert_eq!(headers.message_id.as_deref(), Some("abc@example.com"));
    assert_eq!(headers.from, new.from.into_iter().collect::<Vec<_>>());
    let mut to = new.to.clone();
    to[1].email = "c@xn--fsqu00a.cn".to_owned();
    assert_eq!(headers.to, to);
    assert_eq!((headers.cc, headers.bcc), (new.cc, new.bcc));
    assert_eq!(headers.subject.as_deref(), Some(new.subject.trim()));
    assert_eq!(headers.in_reply_to, new.in_reply_to);
    assert_eq!(headers.references, new.references);
    assert_eq!(headers.draft_revision.as_deref(), Some("r1"));
    assert_eq!(headers.draft_unfinished, None);

    let content = parse_content(raw.as_bytes());
    let html = content.html.unwrap();
    assert!(html.contains(&format!("<body>{}</body>", new.html)));
    let text = content.text;
    assert!(text.starts_with("你好 & welcome"), "{text}");
    assert!(!text.contains('<'));
    let [picture] = &content.attachments[..] else {
        panic!("{:?}", content.attachments);
    };
    assert_eq!(picture.content_id.as_deref(), Some(PICTURE));
    assert!(picture.is_inline && picture.mime_type == "image/png");
    let data = attachment_data(raw.as_bytes(), &picture.path);
    assert_eq!(data.unwrap(), new.pictures[0].data);
    let order = [
        "multipart/alternative",
        "text/plain",
        "multipart/related",
        "text/html",
        "image/png",
    ];
    let positions: Vec<_> = order.iter().map(|kind| raw.find(kind).unwrap()).collect();
    assert!(positions.is_sorted(), "{positions:?}");
}

#[test]
fn what_is_sent_has_no_trace_of_bcc_or_the_draft() {
    let raw = build_message(message(), Purpose::Send).to_ascii_lowercase();
    for hidden in ["bcc:", "secret@", "x-colimail"] {
        assert!(!raw.contains(hidden), "{hidden}");
    }
    assert!(raw.contains("message-id: <abc@example.com>"));
}

#[test]
fn attachments_stay_as_they_are() {
    let file = |name: &str, kind: &str, data: &[u8]| Part {
        content_id: None,
        filename: Some(name.to_owned()),
        mime_type: kind.to_owned(),
        data: data.to_vec(),
    };
    let files = [
        file("报告 2024.pdf", "application/pdf", b"%PDF\0\xff"),
        file("数据.csv", "text/csv", b"a,b\n1,\xb2\xe2\r\n\n"),
        file("plain.txt", "text/plain", b"a\nb\r\n"),
        file("mail.eml", "message/rfc822", b"Subject: x\r\n\r\nText"),
        file("odd", "a/b; c=\"d\"\r\nX: y", b""),
    ];
    let new = NewMessage {
        attachments: files.to_vec(),
        ..message()
    };
    let raw = build_message(new, DRAFT);
    let content = parse_content(raw.as_bytes());
    assert!(content.html.is_some());
    let attached = content.attachments.iter().filter(|a| !a.is_inline);
    let attached: Vec<_> = attached.collect();
    assert_eq!(attached.len(), files.len());
    for (file, attached) in files.iter().zip(attached) {
        assert_eq!(attached.filename, file.filename);
        let data = attachment_data(raw.as_bytes(), &attached.path).unwrap();
        assert_eq!(data, file.data, "{:?}", file.filename);
    }
}

#[test]
fn nothing_can_add_headers() {
    let evil = "x\r\nX-Evil: 1\r\n\r\nbody";
    let new = NewMessage {
        message_id: evil.to_owned(),
        subject: evil.to_owned(),
        from: Some(address(Some(evil), "me@example.com")),
        to: vec![address(None, evil), address(None, "a@b.com\r\nX-Evil: 1")],
        in_reply_to: Some(evil.to_owned()),
        references: vec![evil.to_owned()],
        ..NewMessage::default()
    };
    let purpose = Purpose::Draft {
        revision: evil,
        unfinished: Some(evil),
    };
    let raw = build_message(new, purpose);
    assert!(!raw.contains("\r\nX-Evil"), "{raw}");
}

#[test]
fn drafts_can_be_almost_empty_and_keep_what_is_unfinished() {
    let unfinished = "eyJ0byI6".repeat(100);
    let purpose = Purpose::Draft {
        revision: "r2",
        unfinished: Some(&unfinished),
    };
    let raw = build_message(NewMessage::default(), purpose);
    let headers = parse_headers(raw.as_bytes());
    assert_eq!(headers.draft_unfinished, Some(unfinished));
    assert!(headers.to.is_empty() && headers.subject.is_none());
    assert!(raw.lines().all(|line| line.len() < 200));
}

#[test]
fn addresses_are_checked() {
    for (address, expected) in [
        ("a.b+c@example.com", Some("a.b+c@example.com")),
        ("a@例子.中国", Some("a@xn--fsqu00a.xn--fiqs8s")),
        ("张@example.com", None),
        ("a b@example.com", None),
        ("a@", None),
        ("@example.com", None),
        ("a@b@example.com", None),
        ("a", None),
        ("a@ex ample.com", None),
    ] {
        assert_eq!(mailable(address).as_deref(), expected, "{address}");
    }
}

#[test]
fn plain_text_is_readable() {
    let html = "<h1>标题</h1><p>第一段<br>换行</p><p></p>\
                <ul><li><p>一</p></li><li><p>二</p></li></ul>\
                <p><a href=\"https://example.com/\">链接</a></p>";
    let text = plain_text(html);
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let expected = ["标题", "第一段", "换行", "一", "二", "链接"];
    assert_eq!(lines.collect::<Vec<_>>(), expected, "{text:?}");
}
