//! Turns the HTML of a message into a page that is safe to show (DESIGN.md section 7). This is the
//! first of several layers: the page also gets no permission to run scripts or to load anything
//! but what [`sanitize_html`] points it to.

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use ammonia::{Builder, UrlRelative};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use url::Url;

use crate::css;

/// Before the styles of the sender. Messages are designed for a white page, so they get one in the
/// dark theme as well. The frame is white, because a colour here would keep that of the `<body>`
/// from filling the page.
const BASE_STYLE: &str = ":root{color-scheme:light;color:#000}\
    body{margin:16px 24px;font:14px/1.5 system-ui,sans-serif;overflow-wrap:break-word}\
    blockquote{margin-inline:0;padding-inline-start:12px;border-inline-start:2px solid #ccc}";

/// Removed with everything inside. Of other unknown elements, the text stays.
const REMOVED: &[&str] = &[
    "script", "svg", "math", "title", "template", "iframe", "object", "noembed", "noframes",
    "video", "audio", "select", "textarea", "xml",
];
const TAGS: &[&str] = &["style", "font", "big", "picture", "source"];
const ATTRIBUTES: &[&str] = &[
    "align",
    "background",
    "bgcolor",
    "border",
    "class",
    "color",
    "dir",
    "height",
    "id",
    "role",
    "style",
    "valign",
    "width",
];

/// Files that only show something when they are opened. Everything else has to be saved first,
/// because opening it could run it.
const VIEWABLE: &[&str] = &[
    "pdf", "txt", "csv", "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "avif",
    "mp3", "m4a", "wav", "ogg", "flac", "mp4", "mov", "webm", "docx", "xlsx", "pptx", "odt", "ods",
    "odp",
];

/// What the pictures of a message become.
#[derive(Clone, Debug, Default)]
pub struct Pictures {
    /// Whether pictures on other servers are shown. They tell the sender that the message was read.
    pub remote: bool,
    /// The addresses of the pictures in the message, by the ID that `cid:` refers to.
    pub attached: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// A whole HTML document.
    pub html: String,
    /// Whether the message has pictures on other servers, shown or not.
    pub has_remote: bool,
    /// Which of [`Pictures::attached`] it shows.
    pub shown: BTreeSet<String>,
}

/// Makes a page out of the HTML of a message. Pictures on other servers become `/remote?` with the
/// encoded address, which [`remote_address`] reads, and links become `/link?` ([`link_address`]).
pub fn sanitize_html(html: &str, pictures: Pictures) -> Page {
    let addresses = Arc::new(Addresses {
        pictures,
        seen: Mutex::default(),
    });
    let builder = builder(&addresses);
    let body = finish(&builder.clean(html).to_string(), &addresses);
    // These elements get lost, but their attributes matter.
    let root = start_tag(html, "html", &builder);
    let start = start_tag(html, "body", &builder);
    let has_doctype = html
        .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .get(..9)
        .is_some_and(|start| start.eq_ignore_ascii_case("<!doctype"));
    let doctype = if has_doctype { "<!DOCTYPE html>" } else { "" };
    let seen = std::mem::take(&mut *addresses.seen());
    Page {
        html: format!(
            "{doctype}{root}<head><meta charset=\"utf-8\"><style>{BASE_STYLE}</style></head>\
             {start}{body}</body></html>"
        ),
        has_remote: seen.has_remote,
        shown: seen.shown,
    }
}

/// The address of a picture on another server, from the query of a `/remote?` address.
pub fn remote_address(query: &str) -> Option<Url> {
    let address = percent_decode_str(query).decode_utf8().ok()?;
    web_address(&address)
}

/// The address of a link, from the query of a `/link?` address.
pub fn link_address(query: &str) -> Option<Url> {
    safe_link(&percent_decode_str(query).decode_utf8().ok()?)
}

/// Returns the address of a link if it may be opened outside of the application. This is asked
/// again right before it is opened.
pub fn safe_link(address: &str) -> Option<Url> {
    let url = Url::parse(address.trim()).ok()?;
    match url.scheme() {
        "mailto" => Some(url),
        "http" | "https" if !is_own(&url) => Some(url),
        _ => None,
    }
}

/// On Windows, the application itself and its commands are on such hosts.
fn is_own(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    host.is_empty() || host.ends_with(".localhost")
}

/// The type of a picture that browsers show, judged by its content. SVG is not among them, because
/// it is a document of its own.
pub fn picture_type(data: &[u8]) -> Option<&'static str> {
    Some(match data {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        [
            _,
            _,
            _,
            _,
            b'f',
            b't',
            b'y',
            b'p',
            b'a',
            b'v',
            b'i',
            b'f' | b's',
            ..,
        ] => "image/avif",
        [b'B', b'M', ..] => "image/bmp",
        [0, 0, 1, 0, ..] => "image/x-icon",
        _ => return None,
    })
}

/// Whether an attachment with this name can be opened without saving it.
pub fn is_viewable(filename: &str) -> bool {
    filename.rsplit_once('.').is_some_and(|(_, extension)| {
        VIEWABLE
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

#[derive(Default)]
struct Seen {
    has_remote: bool,
    shown: BTreeSet<String>,
}

struct Addresses {
    pictures: Pictures,
    seen: Mutex<Seen>,
}

fn web_address(address: &str) -> Option<Url> {
    let address = address.trim();
    let url = match address.strip_prefix("//") {
        Some(rest) => Url::parse(&format!("https://{rest}")),
        None => Url::parse(address),
    };
    url.ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && !is_own(url))
}

impl Addresses {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The new address of a picture, or `None` if it is not shown.
    fn picture(&self, address: &str) -> Option<String> {
        let address = address.trim();
        let (scheme, rest) = address.split_once(':').unwrap_or_default();
        if scheme.eq_ignore_ascii_case("data") {
            let is_picture = rest
                .get(..6)
                .is_some_and(|start| start.eq_ignore_ascii_case("image/"));
            return is_picture.then(|| address.to_owned());
        }
        if scheme.eq_ignore_ascii_case("cid") {
            let id = percent_decode_str(rest).decode_utf8_lossy();
            let new = self.pictures.attached.get(&*id)?;
            self.seen().shown.insert(id.into_owned());
            return Some(new.clone());
        }
        let url = web_address(address)?;
        self.seen().has_remote = true;
        self.pictures.remote.then(|| {
            let address = utf8_percent_encode(url.as_str(), NON_ALPHANUMERIC);
            format!("/remote?{address}")
        })
    }

    fn picture_set(&self, set: &str) -> Option<String> {
        let is_separator = |c: char| c.is_ascii_whitespace() || c == ',';
        let mut candidates = Vec::new();
        let mut rest = set.trim_matches(is_separator);
        while !rest.is_empty() {
            let end = rest
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(rest.len());
            let (address, after) = rest.split_at(end);
            let (descriptor, after) = if address.ends_with(',') {
                ("", after)
            } else {
                after.split_once(',').unwrap_or((after, ""))
            };
            // Pictures inside of the address contain commas, which would end it here.
            let new = self.picture(address.trim_end_matches(','));
            if let Some(new) = new.filter(|new| !new.contains(',')) {
                candidates.push(format!("{new} {}", descriptor.trim()));
            }
            rest = after.trim_start_matches(is_separator);
        }
        (!candidates.is_empty()).then(|| candidates.join(", "))
    }

    fn attribute<'v>(&self, name: &str, value: &'v str) -> Option<Cow<'v, str>> {
        match name {
            "style" => {
                let css = css::declarations(value, &|address| self.picture(address));
                (!css.is_empty()).then_some(Cow::Owned(css))
            }
            "src" | "background" => self.picture(value).map(Cow::Owned),
            "srcset" => self.picture_set(value).map(Cow::Owned),
            "href" if !value.starts_with('#') => safe_link(value).map(|url| Cow::Owned(url.into())),
            "usemap" if !value.starts_with('#') => None,
            _ => Some(Cow::Borrowed(value)),
        }
    }
}

fn builder(addresses: &Arc<Addresses>) -> Builder<'static> {
    let addresses = Arc::clone(addresses);
    let mut builder = Builder::default();
    builder
        .rm_clean_content_tags(["style"])
        .add_clean_content_tags(REMOVED)
        .add_tags(TAGS)
        .add_generic_attributes(ATTRIBUTES)
        // Quotations point to where they come from, but nothing shows it.
        .rm_tag_attributes("blockquote", ["cite"])
        .rm_tag_attributes("q", ["cite"])
        .rm_tag_attributes("del", ["cite"])
        .rm_tag_attributes("ins", ["cite"])
        .add_tag_attributes("a", ["name"])
        .add_tag_attributes("area", ["alt", "coords", "href", "shape"])
        .add_tag_attributes("div", ["text"])
        .add_tag_attributes("font", ["face", "size"])
        .add_tag_attributes("img", ["hspace", "srcset", "sizes", "usemap", "vspace"])
        .add_tag_attributes("map", ["name"])
        .add_tag_attributes("source", ["media", "sizes", "srcset", "type"])
        .add_tag_attributes("style", ["media"])
        .add_tag_attributes("table", ["cellpadding", "cellspacing"])
        .add_tag_attributes("td", ["nowrap"])
        .url_schemes(HashSet::from(["http", "https", "mailto", "cid", "data"]))
        // `attribute` decides about these.
        .url_relative(UrlRelative::PassThrough)
        .attribute_filter(move |_, name, value| addresses.attribute(name, value));
    builder
}

/// Cleans the styles, and prepares the links. The input was just written by ammonia, so `<` only
/// ever starts a tag, and `>` ends it.
fn finish(html: &str, addresses: &Addresses) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find('>').map_or(rest.len(), |end| end + 1);
        let (tag, after) = rest.split_at(end);
        rest = after;
        if tag == "<style>" || tag.starts_with("<style ") {
            let end = rest.find("</style").unwrap_or(rest.len());
            let (content, after) = rest.split_at(end);
            rest = after;
            out.push_str(tag);
            out.push_str(&css::stylesheet(content, &|address| {
                addresses.picture(address)
            }));
        } else if tag.starts_with("<a ") || tag.starts_with("<area ") {
            out.push_str(&link(tag));
        } else {
            out.push_str(tag);
        }
    }
    out.push_str(rest);
    out
}

/// Links open outside of the page, except for those to another place in it. Browsers connect to
/// the server of a link as soon as the mouse button goes down, before anybody could ask, so they
/// must not know the address: it is encoded in one of our own, which [`link_address`] reads.
/// Pointing at a link shows where it really goes.
fn link(tag: &str) -> Cow<'_, str> {
    let Some((before, rest)) = tag.split_once(" href=\"") else {
        return Cow::Borrowed(tag);
    };
    let Some((address, after)) = rest.split_once('"') else {
        return Cow::Borrowed(tag);
    };
    if address.starts_with('#') {
        return Cow::Borrowed(tag);
    }
    // Written by ammonia, which escapes only these.
    let plain = address
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&");
    let encoded = utf8_percent_encode(&plain, NON_ALPHANUMERIC);
    // Of two attributes with the same name, the first counts.
    let (name, attributes) = before.split_once(' ').unwrap_or((before, ""));
    Cow::Owned(format!(
        "{name} href=\"/link?{encoded}\" target=\"_blank\" title=\"{address}\" {attributes}{after}"
    ))
}

/// Finds the start tag of an element that ammonia leaves out, and cleans it. If this finds the
/// wrong place, only the looks suffer.
fn start_tag(html: &str, name: &str, builder: &Builder<'_>) -> String {
    let plain = format!("<{name}>");
    let found = html.match_indices('<').find_map(|(start, _)| {
        let tag = &html[start + 1..];
        let found = tag.get(..name.len())?;
        let after = &tag[name.len()..];
        (found.eq_ignore_ascii_case(name)
            && after.starts_with(|c: char| c.is_ascii_whitespace() || c == '>'))
        .then_some(after)
    });
    let Some(attributes) = found else {
        return plain;
    };
    let mut quote = None;
    let end = attributes.find(|c| {
        match quote {
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None => return c == '>',
            Some(open) if open == c => quote = None,
            Some(_) => {}
        }
        false
    });
    let Some(end) = end else {
        return plain;
    };
    let cleaned = builder
        .clean(&format!("<div {}></div>", &attributes[..end]))
        .to_string();
    match cleaned
        .strip_prefix("<div")
        .and_then(|rest| rest.split_once('>'))
    {
        Some((attributes, _)) => format!("<{name}{attributes}>"),
        None => plain,
    }
}
