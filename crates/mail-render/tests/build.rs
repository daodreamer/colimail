//! What is built here has to say the same when it is read again.

use std::collections::HashMap;

use mail_render::{
    Address, BaseFont, NewMessage, Part, Purpose, Quotation, attachment_data, build_message,
    encoded_size, find_quotation, mailable, parse_content, parse_headers, plain_text, quote_html,
    safe_filename, text_to_quote, with_bcc, with_date,
};

const PICTURE: &str = "0123456789abcdef0123456789abcdef";
const DRAFT: Purpose<'_> = Purpose::Draft {
    revision: "r1",
    unfinished: None,
    origin: None,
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
        utc_offset: 0,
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
        font: BaseFont::default(),
        pictures: vec![Part {
            content_id: Some(PICTURE.to_owned()),
            filename: None,
            mime_type: "image/png".to_owned(),
            data: (0..=255).cycle().take(5000).collect(),
        }],
        attachments: Vec::new(),
        quotation: None,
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
    let copy = with_bcc(
        &raw,
        &["a@example.com".to_owned(), "b@example.com".to_owned()],
    );
    let headers = parse_headers(copy.as_bytes());
    let bcc: Vec<_> = headers.bcc.iter().map(|a| a.email.as_str()).collect();
    assert_eq!(bcc, ["a@example.com", "b@example.com"]);
    assert_eq!(headers.message_id.as_deref(), Some("abc@example.com"));
    assert_eq!(with_bcc(&raw, &[]), raw);
}

#[test]
fn what_is_sent_suits_every_server_and_program() {
    let raw = build_message(message(), Purpose::Send);
    assert!(raw.is_ascii() && raw.ends_with("\r\n"));
    let is_line = |line: &str| line.len() <= 998 && !line.contains(['\r', '\n']);
    assert!(raw.split("\r\n").all(is_line));
    // The look of the text does not change the plain text version.
    let content = parse_content(raw.as_bytes());
    let html = content.html.unwrap();
    assert!(html.contains("<p style=\"margin:0\"><br></p>"), "{html}");
    assert!(content.text.starts_with("你好 & welcome"));

    let with_offset = |utc_offset| {
        let new = NewMessage {
            utc_offset,
            ..message()
        };
        let raw = build_message(new, Purpose::Send);
        let line = raw.lines().find(|line| line.starts_with("Date: "));
        line.unwrap().to_owned()
    };
    for (offset, expected) in [
        (0, "Date: Tue, 14 Nov 2023 22:13:20 +0000"),
        (8 * 3600, "Date: Wed, 15 Nov 2023 06:13:20 +0800"),
        (-(3 * 3600 + 1800), "Date: Tue, 14 Nov 2023 18:43:20 -0330"),
    ] {
        let date = with_offset(offset);
        assert_eq!(date, expected);
    }
}

/// Only the user's own part changes.
#[test]
fn a_quotation_is_sent_as_it_is() {
    let quotation = quotation("<p>a  b</p><table><tr><td>c</td></tr></table>", true);
    let quoted = quotation.html().1;
    let new = NewMessage {
        quotation: Some(quotation),
        ..message()
    };
    let raw = build_message(new, Purpose::Send);
    let dates = raw.lines().filter(|line| line.starts_with("Date: "));
    assert_eq!(dates.count(), 1);
    let html = parse_content(raw.as_bytes()).html.unwrap();
    assert!(html.contains(&quoted), "{html}");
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
        origin: Some(evil),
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
        origin: Some("b3JpZ2lu"),
    };
    let raw = build_message(NewMessage::default(), purpose);
    let headers = parse_headers(raw.as_bytes());
    assert_eq!(headers.draft_unfinished, Some(unfinished));
    assert_eq!(headers.draft_origin.as_deref(), Some("b3JpZ2lu"));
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

fn quotation(html: &str, is_answered: bool) -> Quotation {
    let id = || PICTURE.to_owned();
    Quotation {
        intro: "Yesterday, A <a@b.c> wrote:".to_owned(),
        html: quote_html(html, "cq-1", HashMap::new(), id).html,
        is_answered,
    }
}

fn with_quotation(html: &str, quotation: Quotation) -> mail_render::Content {
    let new = NewMessage {
        html: html.to_owned(),
        quotation: Some(quotation),
        ..NewMessage::default()
    };
    parse_content(build_message(new, Purpose::Send).as_bytes())
}

#[test]
fn a_quotation_follows_the_text() {
    let original = "<html><head><style>p{color:red}</style></head><body bgcolor=ffffcc>\
        <p>One</p><blockquote><p>Two</p><blockquote>Three<br><br>Four</blockquote>\
        </blockquote><p>End</p></body></html>";
    let quoted = quotation(original, true);
    let read = with_quotation(
        "<p>My text</p><blockquote><p>Mine</p></blockquote>",
        quoted.clone(),
    );
    assert_eq!(
        read.text.replace("\r\n", "\n").trim_end(),
        "My text\n> Mine\n\nYesterday, A <a@b.c> wrote:\n\n\
         > One\n>> Two\n>>> Three\n>>>\n>>> Four\n> End"
    );
    let html = read.html.unwrap();
    let (head, body) = html.split_once("</head>").unwrap();
    assert!(head.contains("<style>.cq-1 p{color:red;}"), "{html}");
    assert!(!body.contains("<style"), "{html}");
    assert!(body.contains("background-color:#ffffcc;"), "{html}");
    let place = |text: &str| body.find(text).unwrap();
    assert!(place("My text") < place("A &lt;a@b.c&gt; wrote:"));
    assert!(place("wrote:") < place("<blockquote type=\"cite\""));

    // A draft that comes back from the server has the same parts.
    let found = find_quotation(&html).unwrap();
    assert!(found.text.contains("My text") && !found.text.contains("One"));
    assert!(found.is_answered);
    assert_eq!(found.intro, quoted.intro);
    assert_eq!(found.scope, "cq-1");
    let again = quote_html(&found.html, &found.scope, HashMap::new(), String::new).html;
    assert_eq!(again, quoted.html);
    assert_eq!(find_quotation("<p>My text</p>"), None);
    let moved = html.replace(
        "</div><br><blockquote type",
        "</div><br><p>Mine</p><blockquote type",
    );
    assert_ne!(moved, html);
    assert_eq!(find_quotation(&moved), None, "nothing may get lost");
}

#[test]
fn a_forwarded_message_is_not_marked() {
    let mut quoted = quotation("<table><tr><td>One</td></tr></table>", false);
    quoted.intro = "Header\nFrom: <b>\nSubject: 你好".to_owned();
    let read = with_quotation("<p></p>", quoted.clone());
    assert_eq!(
        read.text.replace("\r\n", "\n").trim_end(),
        "Header\nFrom: <b>\nSubject: 你好\n\nOne"
    );
    let html = read.html.unwrap();
    assert!(!html.contains("<blockquote"), "{html}");
    let found = find_quotation(&html).unwrap();
    assert_eq!((found.intro, found.is_answered), (quoted.intro, false));
}

#[test]
fn plain_text_keeps_its_lines_when_quoted() {
    let text = "Hi  you,\r\n\r\n  a <b> & \"c\"\r\n> old\r\n>> older\r\n\tx  y   z\r\n";
    let read = with_quotation("<p>Yes</p>", quotation(&text_to_quote(text), true));
    let expected = "> Hi  you,\n>\n>   a <b> & \"c\"\n>> old\n>>> older\n>         x  y   z";
    let read = read.text.replace("\r\n", "\n");
    assert!(read.trim_end().ends_with(expected), "{read}");
}

#[test]
fn files_arrive_byte_by_byte() {
    let contents: [&[u8]; 11] = [
        b"",
        b"\n",
        b"plain ASCII\nwith bare\nline feeds",
        b"with CRLF\r\nat the end\r\n",
        b"bare\rcarriage return\r",
        b"  spaces at the end  \n\t",
        b"From here\n.\n..\r\n.\r\n",
        "名字,数量\n苹果,3\n".as_bytes(),
        b"\xef\xbb\xbfwith a mark\r\n",
        b"\0\xff\xfe\x80",
        &[b'a'; 3000],
    ];
    let types = [
        "text/plain",
        "text/csv",
        "text/html",
        "application/pdf",
        "image/png",
    ];
    let names = [
        "季度报告 (最终版).csv",
        "Größe \"x\"; a=b.txt",
        "a%20b'c.txt",
        "отчёт 😀.pdf",
    ];
    let files: Vec<_> = contents
        .iter()
        .flat_map(|data| types.map(|mime_type| (data, mime_type)))
        .zip(names.iter().cycle())
        .map(|((data, mime_type), name)| Part {
            content_id: None,
            filename: Some((*name).to_owned()),
            mime_type: mime_type.to_owned(),
            data: data.to_vec(),
        })
        .collect();
    for purpose in [Purpose::Send, DRAFT] {
        let raw = build_message(
            NewMessage {
                attachments: files.clone(),
                ..message()
            },
            purpose,
        );
        assert!(raw.is_ascii());
        // Servers may change or refuse anything else.
        let is_line = |line: &str| line.len() <= 998 && !line.contains(['\r', '\n']);
        assert!(raw.split("\r\n").all(is_line));
        let read = parse_content(raw.as_bytes());
        let attached = read.attachments.iter().filter(|a| a.content_id.is_none());
        let attached: Vec<_> = attached.collect();
        assert_eq!(attached.len(), files.len());
        for (file, attachment) in files.iter().zip(attached) {
            let data = attachment_data(raw.as_bytes(), &attachment.path).unwrap();
            assert!(data == file.data, "{} {:?}", file.mime_type, file.data);
            assert_eq!(attachment.mime_type, file.mime_type);
            let name = safe_filename(file.filename.as_deref().unwrap());
            assert_eq!(attachment.filename, name);
        }
    }
}

#[test]
fn the_size_is_known_before_a_message_is_built() {
    for files in [
        vec![],
        vec![0, 1, 57, 58],
        vec![3_000_000],
        vec![40_000; 20],
    ] {
        for html in ["<p>你好</p>".repeat(3000), "<p>a</p><p></p>".to_owned()] {
            let attachments = files.iter().map(|&size| Part {
                content_id: None,
                filename: Some("很长的名字".repeat(9)),
                mime_type: "application/octet-stream".to_owned(),
                data: vec![7; size],
            });
            let new = NewMessage {
                html: html.clone(),
                attachments: attachments.collect(),
                ..NewMessage::default()
            };
            let expected = encoded_size(html.len() as u64, files.iter().map(|&f| f as u64));
            let size = build_message(new, Purpose::Send).len() as u64;
            assert!(expected + expected / 100 >= size, "{expected} {size}");
            assert!(expected <= size + size / 50 + 100_000, "{expected} {size}");
        }
    }
}

#[test]
fn attached_messages_stay_messages() {
    let send = |data: &[u8]| {
        let file = Part {
            content_id: None,
            filename: None,
            mime_type: "message/rfc822".to_owned(),
            data: data.to_vec(),
        };
        let new = NewMessage {
            attachments: vec![file],
            ..NewMessage::default()
        };
        let raw = build_message(new, Purpose::Send);
        assert!(raw.is_ascii());
        let read = parse_content(raw.as_bytes());
        let [attachment] = &read.attachments[..] else {
            panic!("{:?}", read.attachments);
        };
        let content = attachment_data(raw.as_bytes(), &attachment.path).unwrap();
        assert_eq!(content, data);
        attachment.clone()
    };
    let plain = send(b"Subject: Inner\r\nFrom: a@b.c\r\n\r\nText\r\n");
    assert_eq!(plain.mime_type, "message/rfc822");
    assert_eq!(plain.filename.as_deref(), Some("message.eml"));
    // These would have to be encoded, which is not allowed.
    for data in [
        "Subject: x\r\n\r\n你好\r\n".as_bytes(),
        b"Subject: x\n\nText\n",
        &[b"Subject: x\r\n\r\n", &[b'a'; 2000][..]].concat(),
    ] {
        let file = send(data);
        assert_eq!(file.mime_type, "application/octet-stream");
        assert_eq!(file.filename.as_deref(), Some("message.eml"));
    }
}

/// The editor marks the signature. Drafts keep that, and nobody else gets it.
#[test]
fn signatures_are_sent_without_their_marks() {
    let new = || NewMessage {
        html: "<p>Hi</p><div data-signature=\"0123abcd\"><p>Ann</p></div>".to_owned(),
        ..message()
    };
    let sent = parse_content(build_message(new(), Purpose::Send).as_bytes());
    let html = sent.html.unwrap();
    assert!(
        !html.contains("0123abcd") && !html.contains("signature"),
        "{html}"
    );
    assert!(html.contains("Ann</p>") && sent.text.contains("Ann"));
    let draft = Purpose::Draft {
        revision: "1",
        unfinished: None,
        origin: None,
    };
    let draft = parse_content(build_message(new(), draft).as_bytes());
    assert!(draft.html.unwrap().contains("data-signature=\"0123abcd\""));
}

/// The browser copies links from messages with internal addresses, which drafts and signatures can
/// contain.
#[test]
fn addresses_of_the_application_are_not_sent() {
    let link = |start: &str| format!("{start}/link?https%3A%2F%2Fexample%2Ecom%2Fa%3Fb%3D1%26c");
    let (windows, others) = (link("http://mail.localhost"), link("mail://localhost"));
    let quote = quote_html(
        &format!(
            "<p>q <a href=\"{windows}\">x</a><img src=\"http://mail.localhost/picture/1\"></p>"
        ),
        "cq-1",
        HashMap::new(),
        String::new,
    );
    let new = NewMessage {
        html: format!(
            "<p><a href=\"{windows}\">one</a> <a href=\"{others}\">{others}</a>\
             <a href=\"http://mail.localhost/message/1\">three</a></p>\
             <div data-signature=\"x\"><p><a href=\"{windows}\">Ann</a></p></div>"
        ),
        quotation: Some(Quotation {
            intro: "Ann wrote:".to_owned(),
            html: quote.html,
            is_answered: true,
        }),
        ..message()
    };
    let real = "https://example.com/a?b=1&amp;c";
    for purpose in [Purpose::Send, DRAFT] {
        let content = parse_content(build_message(new.clone(), purpose).as_bytes());
        let html = content.html.unwrap();
        for text in [&html, &content.text] {
            assert!(!text.contains("localhost"), "{text}");
        }
        assert!(
            html.contains(&format!("<a href=\"{real}\">one</a>")),
            "{html}"
        );
        assert!(html.contains(&format!("<a href=\"{real}\">{real}</a>three</p>")));
        assert!(html.contains(&format!("<a href=\"{real}\">Ann</a>")));
        assert!(content.text.contains("https://example.com/a?b=1&c"));
    }
    // What somebody writes about them stays.
    let text = "<p>http://mail.localhost/message/1 and mail://localhost</p>";
    let new = NewMessage {
        html: text.to_owned(),
        ..message()
    };
    let content = parse_content(build_message(new, Purpose::Send).as_bytes());
    assert!(
        content
            .text
            .contains("http://mail.localhost/message/1 and mail://localhost")
    );
}

/// The boundaries are random.
fn without_boundaries(raw: &str) -> String {
    let found = raw.split("boundary=\"").skip(1);
    let boundaries = found.map(|rest| rest.split('"').next().unwrap());
    boundaries.fold(raw.to_owned(), |raw, one| raw.replace(one, "-"))
}

#[test]
fn another_date_changes_nothing_else() {
    let message = NewMessage {
        subject: "Date: is not a header\r\nDate: x".to_owned(),
        html: "<p>Date: Mon, 1 Jan 2001 00:00:00 +0000</p>".to_owned(),
        ..message()
    };
    // Summer time begins on 28 March 2027 at 1:00 UTC in Berlin, and ends on 31 October. The clock
    // on the wall shows 2:30 twice on that day.
    for (date, utc_offset, expected) in [
        (1_806_195_599, 3600, "Sun, 28 Mar 2027 01:59:59 +0100"),
        (1_806_195_600, 7200, "Sun, 28 Mar 2027 03:00:00 +0200"),
        (1_824_942_600, 7200, "Sun, 31 Oct 2027 02:30:00 +0200"),
        (1_824_946_200, 3600, "Sun, 31 Oct 2027 02:30:00 +0100"),
        (0, 0, "Thu, 1 Jan 1970 00:00:00 +0000"),
    ] {
        let old = build_message(message.clone(), Purpose::Send);
        let new = with_date(old.as_bytes(), date, utc_offset);
        let same = NewMessage {
            date,
            utc_offset,
            ..message.clone()
        };
        let new = without_boundaries(&String::from_utf8(new).unwrap());
        assert_eq!(new, without_boundaries(&build_message(same, Purpose::Send)));
        assert!(new.contains(&format!("Date: {expected}\r\n")), "{new}");
    }

    let change = |raw: &str| String::from_utf8(with_date(raw.as_bytes(), 0, 0)).unwrap();
    let date = "Date: Thu, 1 Jan 1970 00:00:00 +0000\r\n";
    for (raw, expected) in [
        (
            "A: b\r\ndate: x\r\n y\r\nC: d\r\n\r\nDate: z",
            "A: b\r\n@C: d\r\n\r\nDate: z",
        ),
        ("A: b\r\n\r\nDate: z\r\n", "@A: b\r\n\r\nDate: z\r\n"),
        ("Date: x\r\n\r\n", "@\r\n"),
    ] {
        assert_eq!(change(raw), expected.replace('@', date));
    }
}
