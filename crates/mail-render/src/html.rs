//! Turns the HTML of a message into a page that is safe to show (DESIGN.md section 7). This is the
//! first of several layers: the page also gets no permission to run scripts or to load anything
//! but what [`sanitize_html`] points it to.

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use ammonia::{Builder, UrlRelative};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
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

/// What Gmail refuses, also within archives. Others have similar lists. There is no standard for it.
/// <https://support.google.com/mail/answer/6590>
const OFTEN_REFUSED: &[&str] = &[
    "ade",
    "adp",
    "apk",
    "appx",
    "appxbundle",
    "bat",
    "cab",
    "chm",
    "cmd",
    "com",
    "cpl",
    "diagcab",
    "diagcfg",
    "diagpkg",
    "dll",
    "dmg",
    "ex",
    "ex_",
    "exe",
    "hta",
    "img",
    "ins",
    "iso",
    "isp",
    "jar",
    "jnlp",
    "js",
    "jse",
    "lib",
    "lnk",
    "mde",
    "mjs",
    "msc",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "nsh",
    "pif",
    "ps1",
    "reg",
    "scr",
    "sct",
    "shb",
    "sys",
    "vb",
    "vbe",
    "vbs",
    "vhd",
    "vxd",
    "wsc",
    "wsf",
    "wsh",
    "xll",
];

/// Stands for a picture on another server that is not shown, until [`Addresses::image`] has looked at
/// the whole element. Nothing is there, in case it is ever asked for.
const BLOCKED: &str = "/blocked";

/// What the pictures of a message become.
#[derive(Clone, Debug, Default)]
pub struct Pictures {
    /// Whether pictures on other servers are shown. They tell the sender that the message was read.
    /// Those that do nothing else are never shown. The number is that of the message, and is a part
    /// of their addresses.
    pub remote: Option<i64>,
    /// The addresses of the pictures in the message, by the ID that `cid:` refers to.
    pub attached: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// A whole HTML document.
    pub html: String,
    /// Whether the message has pictures on other servers, shown or not. Those that nobody would see
    /// do not count.
    pub has_remote: bool,
    /// Which of [`Pictures::attached`] it shows.
    pub shown: BTreeSet<String>,
}

/// The HTML of a message in a form that can be a part of another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    /// A `<style>` element, if there are styles, and one element with everything else.
    pub html: String,
    /// Which of the attached pictures it shows, by their old IDs.
    pub shown: BTreeSet<String>,
    /// Pictures that were in the HTML itself, by the IDs that it refers to now.
    pub embedded: Vec<(String, Vec<u8>)>,
}

/// Cleans the HTML of a message that is quoted in another one. Unlike in a [`Page`], links and
/// pictures on other servers keep their addresses, because the recipients need them. What only
/// tells the sender that somebody reads the message is left out.
///
/// The result has one element with the class `scope`, and its styles only apply there. `attached`
/// has the new IDs of the pictures in the message, by their old ones, and `new_id` returns others
/// that nothing else has.
pub fn quote_html(
    html: &str,
    scope: &str,
    attached: HashMap<String, String>,
    new_id: fn() -> String,
) -> Quote {
    let addresses = Arc::new(Addresses {
        pictures: Pictures {
            remote: Some(0),
            attached: attached
                .into_iter()
                .map(|(old, new)| (old, format!("cid:{new}")))
                .collect(),
        },
        new_id: Some(new_id),
        seen: Mutex::default(),
    });
    let html = scoped(html, scope, &addresses);
    let seen = std::mem::take(&mut *addresses.seen());
    Quote {
        html,
        shown: seen.shown,
        embedded: seen
            .embedded
            .into_iter()
            .map(|(_, id, data)| (id, data))
            .collect(),
    }
}

/// Cleans the HTML of a message. The result is a `<style>` element, if there are styles, and one element
/// with the class `scope`, to which they are limited.
pub(crate) fn scoped(html: &str, scope: &str, addresses: &Arc<Addresses>) -> String {
    let builder = builder(addresses);
    let mut styles = String::new();
    let mut put_aside = |media: Option<&str>, css: &str| {
        let selector = format!(".{scope}");
        let clean = |css: &str| {
            css::stylesheet(css, Some(&selector), &|address| addresses.picture(address))
        };
        let css = clean(css);
        styles.push_str(&match media {
            Some(media) => clean(&format!("@media {media}{{{css}}}")),
            None => css,
        });
    };
    let cleaned = builder.clean(html).to_string();
    let body = finish(&cleaned, addresses, Some(&mut put_aside));
    let root = start_tag(html, "html", &builder);
    let start = start_tag(html, "body", &builder);
    let start = quote_start(scope, &root, &start);
    let styles = if styles.trim().is_empty() {
        String::new()
    } else {
        format!("<style>{styles}</style>")
    };
    format!("{styles}{start}{body}</div>")
}

/// The element that takes the place of `<html>` and `<body>`, whose cleaned tags are given.
fn quote_start(scope: &str, root: &str, body: &str) -> String {
    let mut classes = vec![scope];
    let mut css = String::new();
    let mut others = String::new();
    for tag in [root, body] {
        for (name, value) in attributes(tag) {
            match name {
                "class" => classes.extend(value.split_whitespace().filter(|c| *c != scope)),
                "bgcolor" | "text" => {
                    let is_hex = value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit());
                    let sign = if is_hex { "#" } else { "" };
                    let property = match name {
                        "text" => "color",
                        _ => "background-color",
                    };
                    if value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'#')
                    {
                        css.push_str(&format!("{property}:{sign}{value};"));
                    }
                }
                "background" if !value.contains(['\'', '(', ')', '\\', '\n']) => {
                    css.push_str(&format!("background-image:url('{value}');"));
                }
                "style" => css.push_str(value),
                "dir" if !others.contains("dir=") => others.push_str(&format!(" dir=\"{value}\"")),
                "id" if !others.contains("id=") => others.push_str(&format!(" id=\"{value}\"")),
                _ => {}
            }
        }
    }
    if !css.is_empty() {
        others.push_str(&format!(" style=\"{css}\""));
    }
    format!("<div class=\"{}\"{others}>", classes.join(" "))
}

/// The attributes in a tag that ammonia wrote, still escaped.
fn attributes(tag: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = tag.split_once(' ').map_or("", |(_, rest)| rest);
    std::iter::from_fn(move || {
        let (name, after) = rest.split_once("=\"")?;
        let (value, after) = after.split_once('"')?;
        rest = after;
        Some((name.trim(), value))
    })
}

/// Whether a picture is made to be overlooked, so that loading it only tells somebody about it.
fn is_tracker(tag: &str) -> bool {
    let is_tiny = |size: &str| {
        let number = size.trim().trim_end_matches("px").trim_end();
        number.parse::<f32>().is_ok_and(|size| size <= 2.0)
    };
    attributes(tag).any(|(name, value)| match name {
        "width" | "height" => is_tiny(value),
        "style" => value.split(';').any(|declaration| {
            let (property, value) = declaration.split_once(':').unwrap_or_default();
            let value = value.trim().trim_end_matches("!important").trim();
            match property.trim().to_ascii_lowercase().as_str() {
                "width" | "height" | "max-width" | "max-height" => is_tiny(value),
                "display" => value.eq_ignore_ascii_case("none"),
                "visibility" => value.eq_ignore_ascii_case("hidden"),
                "opacity" => value.parse::<f32>().is_ok_and(|value| value <= 0.0),
                _ => false,
            }
        }),
        _ => false,
    })
}

/// Whether one of the sizes of a picture is large. Then it can be a line, or appear in a narrow
/// window. In a quotation it is better to lose one of these, but not in a message that is read.
fn is_sized(tag: &str) -> bool {
    let is_large = |size: &str| {
        let size = size.trim();
        let number = size.trim_end_matches(|c: char| c == '%' || c.is_ascii_alphabetic());
        let is_large = |size: f32| size > 2.0;
        number.trim_end().parse::<f32>().is_ok_and(is_large)
    };
    attributes(tag).any(|(name, value)| match name {
        "width" | "height" => is_large(value),
        "style" => value.split(';').any(|declaration| {
            let (property, value) = declaration.split_once(':').unwrap_or_default();
            let value = value.trim().trim_end_matches("!important");
            matches!(
                &*property.trim().to_ascii_lowercase(),
                "width" | "height" | "max-width" | "max-height"
            ) && is_large(value)
        }),
        _ => false,
    })
}

/// Makes a page out of the HTML of a message. Pictures on other servers become `/remote/<id>?` with the
/// encoded address, which [`remote_address`] reads, and links become `/link?` ([`link_address`]).
pub fn sanitize_html(html: &str, pictures: Pictures) -> Page {
    let addresses = Addresses::shown(pictures);
    let builder = builder(&addresses);
    let body = finish(&builder.clean(html).to_string(), &addresses, None);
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

/// The address of a picture on another server, from the query of a `/remote/<id>?` address.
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
    has_extension(filename, VIEWABLE)
}

/// Whether many servers do not take a message with a file of this name, because it could be a
/// program.
pub fn is_often_refused(filename: &str) -> bool {
    has_extension(filename, OFTEN_REFUSED)
}

fn has_extension(filename: &str, list: &[&str]) -> bool {
    filename.rsplit_once('.').is_some_and(|(_, extension)| {
        let mut list = list.iter();
        list.any(|known| extension.eq_ignore_ascii_case(known))
    })
}

#[derive(Default)]
struct Seen {
    has_remote: bool,
    shown: BTreeSet<String>,
    /// With their former addresses.
    embedded: Vec<(String, String, Vec<u8>)>,
}

pub(crate) struct Addresses {
    pictures: Pictures,
    /// Only for a [`Quote`].
    new_id: Option<fn() -> String>,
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
    /// For a page that is shown here.
    pub(crate) fn shown(pictures: Pictures) -> Arc<Self> {
        Arc::new(Self {
            pictures,
            new_id: None,
            seen: Mutex::default(),
        })
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The new address of a picture, or `None` if it is not shown.
    fn picture(&self, address: &str) -> Option<String> {
        let new = self.source(address)?;
        if self.new_id.is_none() && (new == BLOCKED || new.starts_with("/remote/")) {
            self.seen().has_remote = true;
        }
        (new != BLOCKED).then_some(new)
    }

    /// The same, but a picture that is only left out because it is on another server becomes
    /// [`BLOCKED`].
    fn source(&self, address: &str) -> Option<String> {
        let address = address.trim();
        let (scheme, rest) = address.split_once(':').unwrap_or_default();
        if scheme.eq_ignore_ascii_case("data") {
            let is_picture = rest
                .get(..6)
                .is_some_and(|start| start.eq_ignore_ascii_case("image/"));
            if let Some(new_id) = self.new_id {
                return self.detach(address, new_id);
            }
            return is_picture.then(|| address.to_owned());
        }
        if scheme.eq_ignore_ascii_case("cid") {
            let id = percent_decode_str(rest).decode_utf8_lossy();
            let new = self.pictures.attached.get(&*id)?;
            self.seen().shown.insert(id.into_owned());
            return Some(new.clone());
        }
        let url = web_address(address)?;
        if self.new_id.is_some() {
            return Some(url.into());
        }
        let Some(id) = self.pictures.remote else {
            return Some(BLOCKED.to_owned());
        };
        let address = utf8_percent_encode(url.as_str(), NON_ALPHANUMERIC);
        Some(format!("/remote/{id}?{address}"))
    }

    /// Finishes an `<img>` of a [`Page`]. Whether it is a tracker shows only when all of its
    /// attributes are known.
    fn image<'t>(&self, tag: &'t str) -> Cow<'t, str> {
        let has = |start: &str| {
            attributes(tag).any(|(name, value)| match name {
                "src" => value.starts_with(start),
                "srcset" => value.split(", ").any(|it| it.starts_with(start)),
                _ => false,
            })
        };
        let is_blocked = has(BLOCKED);
        if !is_blocked && !has("/remote/") {
            return Cow::Borrowed(tag);
        }
        if is_tracker(tag) && !is_sized(tag) {
            return Cow::Borrowed("");
        }
        self.seen().has_remote = true;
        if !is_blocked {
            return Cow::Borrowed(tag);
        }
        let kept = attributes(tag).filter_map(|(name, value)| match name {
            "src" if value == BLOCKED => None,
            "srcset" => {
                let shown = value.split(", ").filter(|it| !it.starts_with(BLOCKED));
                let shown = shown.collect::<Vec<_>>().join(", ");
                (!shown.is_empty()).then(|| format!(" {name}=\"{shown}\""))
            }
            _ => Some(format!(" {name}=\"{value}\"")),
        });
        Cow::Owned(format!("<img{}>", kept.collect::<String>()))
    }

    /// Makes a file of a picture that is in its own address. Many programs do not show it there.
    fn detach(&self, address: &str, new_id: fn() -> String) -> Option<String> {
        let mut seen = self.seen();
        let known = seen.embedded.iter().find(|(known, ..)| known == address);
        if let Some((_, id, _)) = known {
            return Some(format!("cid:{id}"));
        }
        let (kind, data) = address.split_once(',')?;
        let data: Vec<u8> = percent_decode_str(data).collect();
        let data = if kind.to_ascii_lowercase().ends_with(";base64") {
            let data: Vec<u8> = data
                .into_iter()
                .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
                .collect();
            STANDARD_NO_PAD.decode(data).ok()?
        } else {
            data
        };
        picture_type(&data)?;
        let id = new_id();
        seen.embedded.push((address.to_owned(), id.clone(), data));
        Some(format!("cid:{id}"))
    }

    fn attribute<'v>(&self, tag: &str, name: &str, value: &'v str) -> Option<Cow<'v, str>> {
        // `finish` goes on with these.
        let is_image = tag == "img" && self.new_id.is_none();
        match name {
            "src" if is_image => self.source(value).map(Cow::Owned),
            "srcset" if is_image => {
                let set = picture_set(value, |address| self.source(address));
                set.map(Cow::Owned)
            }
            "style" => {
                let css = css::declarations(value, &|address| self.picture(address));
                (!css.is_empty()).then_some(Cow::Owned(css))
            }
            "src" | "background" => self.picture(value).map(Cow::Owned),
            "srcset" => picture_set(value, |address| self.picture(address)).map(Cow::Owned),
            "href" if !value.starts_with('#') => safe_link(value).map(|url| Cow::Owned(url.into())),
            "usemap" if !value.starts_with('#') => None,
            _ => Some(Cow::Borrowed(value)),
        }
    }
}

/// Rewrites the addresses in a `srcset` with `new`, which returns `None` for what is left out.
fn picture_set(set: &str, new: impl Fn(&str) -> Option<String>) -> Option<String> {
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
        let new = new(address.trim_end_matches(','));
        if let Some(new) = new.filter(|new| !new.contains(',')) {
            candidates.push(format!("{new} {}", descriptor.trim()));
        }
        rest = after.trim_start_matches(is_separator);
    }
    (!candidates.is_empty()).then(|| candidates.join(", "))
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
        .attribute_filter(move |tag, name, value| addresses.attribute(tag, name, value));
    builder
}

/// Takes the condition and the content of a `<style>` element.
type PutAside<'a> = &'a mut dyn FnMut(Option<&str>, &str);

/// Cleans the styles, and prepares the links. The input was just written by ammonia, so `<` only
/// ever starts a tag, and `>` ends it. With `put_aside`, which gets the styles with their condition,
/// this is for a [`Quote`].
fn finish(html: &str, addresses: &Addresses, mut put_aside: Option<PutAside<'_>>) -> String {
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
            if let Some(put_aside) = &mut put_aside {
                rest = rest.split_once('>').map_or("", |(_, rest)| rest);
                let media = attributes(tag).find(|(name, _)| *name == "media");
                put_aside(media.map(|(_, value)| value), content);
                continue;
            }
            out.push_str(tag);
            out.push_str(&css::stylesheet(content, None, &|address| {
                addresses.picture(address)
            }));
        } else if addresses.new_id.is_some() {
            let is_remote = |(name, value): (&str, &str)| {
                matches!(name, "src" | "srcset") && value.contains("//")
            };
            let is_left_out =
                tag.starts_with("<img ") && attributes(tag).any(is_remote) && is_tracker(tag);
            if !is_left_out {
                out.push_str(tag);
            }
        } else if tag.starts_with("<img ") {
            out.push_str(&addresses.image(tag));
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
