use std::{borrow::Cow, collections::HashMap};

use mail_parser::{
    Message, MessageParser, MessagePart, PartKind, PartRole, html_to_text, text_to_html,
};

/// How much of the text is kept for the message list.
const PREVIEW_CHARS: usize = 200;
/// Common file systems allow 255 bytes. This leaves room for a number, or a longer directory name.
const FILENAME_BYTES: usize = 180;

/// The text and the attachments of a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    /// The text without formatting. Made from the HTML if the sender did not include any.
    pub text: String,
    /// `None` if the message only has plain text. This comes from the sender as it is, and must be
    /// sanitized before it is shown.
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// The position in the message, as in IMAP: `1.2` is the second part of the first one.
    pub path: String,
    /// Safe to use as the name of a file.
    pub filename: Option<String>,
    /// In lower case, for example `image/png`. The sender may be lying.
    pub mime_type: String,
    /// The size after decoding.
    pub size: usize,
    /// What `cid:` addresses in the HTML refer to.
    pub content_id: Option<String>,
    /// The message shows it as part of its text.
    pub is_inline: bool,
}

impl Content {
    /// Whether there is something that the sender meant as an attachment.
    pub fn has_attachments(&self) -> bool {
        self.attachments
            .iter()
            .any(|attachment| !attachment.is_inline)
    }

    /// What the reader sees. This is the text of the HTML if there is any, because the plain version
    /// often only says that the mail program is too old.
    pub fn searchable_text(&self) -> Cow<'_, str> {
        let html = self.html.as_deref().map(html_to_text);
        match html.filter(|text| !text.trim().is_empty()) {
            Some(text) => Cow::Owned(text),
            None => Cow::Borrowed(&self.text),
        }
    }

    /// The beginning of the text in one line.
    pub fn preview(&self) -> Option<String> {
        let mut preview = String::new();
        let mut left = PREVIEW_CHARS;
        for word in self.text.split_whitespace() {
            // Newsletters fill the preview of other programs with these.
            let is_visible = |c: &char| !is_invisible(*c);
            let mut word = word.chars().filter(is_visible).peekable();
            if word.peek().is_none() {
                continue;
            }
            if !preview.is_empty() {
                preview.push(' ');
            }
            for c in word {
                if left == 0 {
                    return Some(preview);
                }
                preview.push(c);
                left -= 1;
            }
        }
        (!preview.is_empty()).then_some(preview)
    }
}

/// Takes a whole message apart. This never fails: whatever cannot be understood is shown as text.
pub fn parse_content(raw: &[u8]) -> Content {
    let Some(message) = MessageParser::default().parse(raw) else {
        return Content {
            text: String::from_utf8_lossy(raw).into_owned(),
            ..Content::default()
        };
    };
    let text: Vec<_> = message.text_bodies().collect();
    let has_html = |part: MessagePart<'_>| matches!(part.kind(), PartKind::Html);
    let html = message.html_body().any(has_html).then(|| {
        let parts = message.html_body().filter_map(|part| match part.kind() {
            PartKind::Html => part.html_utf8(),
            PartKind::Text => Some(Cow::Owned(text_to_html(&part.text()?))),
            // Pictures are in the list of attachments.
            _ => None,
        });
        parts.collect::<Vec<_>>().join("\n")
    });
    let attachments = attached_parts(&message).map(|(path, part)| attachment(path, part));
    Content {
        text: text.join("\n"),
        html,
        attachments: attachments.collect(),
    }
}

/// Returns the decoded content of the attachment with this [`Attachment::path`].
pub fn attachment_data(raw: &[u8], path: &str) -> Option<Vec<u8>> {
    let message = MessageParser::default().parse(raw)?;
    let (_, part) = attached_parts(&message).find(|(other, _)| other == path)?;
    Some(part.decoded().into_owned())
}

/// Everything that is not shown as text, so that nothing gets lost. Attached messages count as one
/// part.
fn attached_parts<'m>(
    message: &'m Message<'_>,
) -> impl Iterator<Item = (String, MessagePart<'m>)> + 'm {
    let mut paths: HashMap<u32, String> = HashMap::new();
    // Containers come before what they contain.
    message.root().parts().filter_map(move |part| {
        let path = paths.remove(&part.id());
        for (index, child) in part.children().enumerate() {
            let number = index + 1;
            let path = match &path {
                Some(path) => format!("{path}.{number}"),
                None => number.to_string(),
            };
            paths.insert(child.id(), path);
        }
        match part.role() {
            PartRole::Container
            | PartRole::TextBody
            | PartRole::HtmlBody
            | PartRole::CopiedBody => None,
            PartRole::MediaBody | PartRole::Attachment | PartRole::Dropped => {
                // A message that consists of a single part.
                Some((path.unwrap_or_else(|| "1".to_owned()), part))
            }
        }
    })
}

fn attachment(path: String, part: MessagePart<'_>) -> Attachment {
    let is_message = part.nested().is_some();
    let mime_type = match part.content_type() {
        Some(kind) => {
            let subtype = kind.subtype().unwrap_or("octet-stream");
            format!("{}/{subtype}", kind.ctype()).to_ascii_lowercase()
        }
        None if is_message => "message/rfc822".to_owned(),
        None => "text/plain".to_owned(),
    };
    let filename = part.attachment_name().and_then(safe_filename).or_else(|| {
        // Mail programs attach messages without a name.
        let subject = part.nested()?.headers().subject()?;
        safe_filename(&format!("{subject}.eml"))
    });
    let content_id = part.content_id().map(str::trim);
    Attachment {
        path,
        filename,
        mime_type,
        size: part.decoded_len(),
        content_id: content_id.filter(|id| !id.is_empty()).map(str::to_owned),
        is_inline: part.is_inline() && !is_message,
    }
}

/// Turns the name that somebody else, or another system, chose into one that is safe to save a file
/// as, and to put into a header. `None` if nothing is left of it.
pub fn safe_filename(name: &str) -> Option<String> {
    // Only the last part counts, so that a file cannot end up in another directory.
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = name
        .chars()
        .filter(|&c| !c.is_control() && !is_invisible(c))
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c => c,
        })
        .collect();
    // Windows removes dots and spaces at the end, which could hide the real extension.
    let name = name.trim().trim_end_matches(['.', ' ']);
    if name.is_empty() {
        return None;
    }
    // The extension says what opens the file, so it must survive.
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && extension.len() <= 20 => {
            (stem, format!(".{extension}"))
        }
        _ => (name, String::new()),
    };
    let stem = &stem[..stem.floor_char_boundary(FILENAME_BYTES - extension.len())];
    // Windows treats these as devices, whatever the extension.
    let device = stem.split('.').next().unwrap_or_default().trim_end();
    let is_device = ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|name| device.eq_ignore_ascii_case(name))
        || device.get(..3).is_some_and(|start| {
            ["COM", "LPT"]
                .iter()
                .any(|name| start.eq_ignore_ascii_case(name))
                && device[3..].chars().count() == 1
                && device.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c))
        });
    let prefix = if is_device { "_" } else { "" };
    Some(format!("{prefix}{stem}{extension}"))
}

/// Characters that show nothing or change the direction of the text. They can make `exe.txt` out of
/// `txt.exe`.
fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_are_safe() {
        for (name, expected) in [
            ("report.pdf", Some("report.pdf")),
            ("  季度 报告.xlsx ", Some("季度 报告.xlsx")),
            ("../../etc/passwd", Some("passwd")),
            (r"C:\Windows\evil.exe", Some("evil.exe")),
            ("invoice\u{202e}fdp.exe", Some("invoicefdp.exe")),
            ("a\r\nb\0.txt", Some("ab.txt")),
            ("a<b>:c?.txt", Some("a_b__c_.txt")),
            ("file.exe. . ", Some("file.exe")),
            ("con.txt", Some("_con.txt")),
            ("LPT1", Some("_LPT1")),
            ("COM¹.log", Some("_COM¹.log")),
            ("complete.txt", Some("complete.txt")),
            (".gitignore", Some(".gitignore")),
            ("..", None),
            ("/", None),
            ("", None),
        ] {
            assert_eq!(safe_filename(name).as_deref(), expected, "{name:?}");
        }
        let long = safe_filename(&format!("{}.docx", "长".repeat(500))).unwrap();
        assert!(long.len() <= FILENAME_BYTES && long.ends_with("长.docx"));
        let long = safe_filename(&format!("a.{}", "b".repeat(500))).unwrap();
        assert_eq!(long.len(), FILENAME_BYTES);
    }

    #[test]
    fn search_finds_what_is_shown() {
        let content = |html: Option<&str>| Content {
            text: "Plain".to_owned(),
            html: html.map(str::to_owned),
            ..Content::default()
        };
        assert_eq!(content(None).searchable_text(), "Plain");
        assert_eq!(content(Some("<img src=x>")).searchable_text(), "Plain");
        let html = "<head><title>T</title><style>p{color:red}</style></head><!-- c --><p>会&#35758;\
                    <a href='http://example.com'>link</a></p><script>s()</script>";
        let content = content(Some(html));
        let text = content.searchable_text();
        assert!(text.contains("会议") && text.contains("link"), "{text}");
        for hidden in ["Plain", "color", "example", "s()", "c -"] {
            assert!(!text.contains(hidden), "{text}");
        }
    }

    #[test]
    fn preview_is_one_short_line() {
        let preview = |text: &str| {
            let text = text.to_owned();
            Content {
                text,
                ..Content::default()
            }
            .preview()
        };
        assert_eq!(preview(" a\r\n\r\n b\tc "), Some("a b c".to_owned()));
        assert_eq!(
            preview("a \u{200b}\u{34f} \u{feff}b"),
            Some("a b".to_owned())
        );
        assert_eq!(preview(" \n\u{200c} "), None);
        let long = preview(&"中文 ".repeat(1000)).unwrap();
        assert_eq!(long.chars().filter(|c| *c != ' ').count(), PREVIEW_CHARS);
    }
}
