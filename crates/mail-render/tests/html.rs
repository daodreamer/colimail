//! Sanitizes all samples and looks at what is left.

use std::{collections::HashMap, fs, path::Path};

use mail_render::{
    Page, Pictures, Quote, is_often_refused, is_viewable, link_address, picture_type, quote_html,
    remote_address, safe_link, sanitize_html,
};

fn samples(kind: &str) -> Vec<(String, String)> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/samples")
        .join(kind);
    let mut samples: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            (name, fs::read_to_string(path).unwrap())
        })
        .collect();
    samples.sort();
    assert!(samples.len() > 30);
    samples
}

fn all_samples() -> Vec<(String, String)> {
    let mut all = samples("hostile");
    all.extend(samples("normal"));
    all
}

fn sample(name: &str) -> String {
    let found = all_samples().into_iter().find(|(other, _)| other == name);
    found.unwrap().1
}

fn blocked(html: &str) -> Page {
    sanitize_html(html, Pictures::default())
}

fn with_remote(html: &str) -> Page {
    let pictures = Pictures {
        remote: Some(5),
        ..Pictures::default()
    };
    sanitize_html(html, pictures)
}

/// All tags, as (name, attributes).
fn tags(html: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut tags = Vec::new();
    for part in html.split('<').skip(1) {
        let Some((tag, _)) = part.split_once('>') else {
            continue;
        };
        let (name, mut rest) = tag.split_once(' ').unwrap_or((tag, ""));
        let mut attributes = Vec::new();
        while let Some((name, after)) = rest.split_once("=\"") {
            let (value, after) = after.split_once('"').unwrap();
            attributes.push((name.trim().to_owned(), value.to_owned()));
            rest = after;
        }
        tags.push((name.to_owned(), attributes));
    }
    tags
}

fn check(name: &str, page: &str, is_remote: bool) {
    // This one is ours.
    let page = page.replacen("<meta charset=\"utf-8\">", "", 1);
    let forbidden = [
        "script", "link", "meta", "base", "iframe", "object", "embed", "form", "input", "button",
        "svg", "math", "video", "audio", "template", "noscript", "frame",
    ];
    for (tag, attributes) in tags(&page) {
        assert!(!forbidden.contains(&&*tag), "{name}: <{tag}>");
        let is_link = tag == "a" || tag == "area";
        for (attribute, value) in attributes {
            let is_fine = match &*attribute {
                "href" => {
                    let address = value.strip_prefix("/link?");
                    is_link && (value.starts_with('#') || address.and_then(link_address).is_some())
                }
                "title" if is_link => true,
                "src" | "background" | "srcset" => {
                    value.starts_with("data:image/") || is_remote && value.starts_with("/remote/5?")
                }
                "ping" | "download" | "srcdoc" | "action" | "http-equiv" => false,
                _ => !attribute.starts_with("on") && !value.contains("://"),
            };
            assert!(is_fine, "{name}: {attribute}={value}");
        }
    }
    for style in page.split("<style").skip(1) {
        let css = style.split("</style").next().unwrap().to_ascii_lowercase();
        for bad in ["@import", "@font-face", "position:fixed", "image-set("] {
            assert!(!css.contains(bad), "{name}: {css}");
        }
        for address in css.split("url(").skip(1) {
            let is_fine = address.starts_with("\"data:image/")
                || is_remote && address.starts_with("\"/remote/5?");
            assert!(is_fine, "{name}: {css}");
        }
    }
}

/// The rules hold for every sample, whether it means harm or not.
#[test]
fn nothing_dangerous_is_left() {
    for (name, html) in all_samples() {
        check(&name, &blocked(&html).html, false);
        check(&name, &with_remote(&html).html, true);
    }
}

fn quote(html: &str) -> Quote {
    let attached = HashMap::from([("image001.png@example.com".to_owned(), "new".to_owned())]);
    quote_html(html, "cq-1", attached, || "embedded".to_owned())
}

/// The selectors of all rules that are not inside of another one or of an animation.
fn selectors(css: &str) -> Vec<String> {
    let mut found = Vec::new();
    // Whether the rules in every open block count.
    let mut open = vec![true];
    let (mut start, mut quote) = (0, None);
    let mut escaped = false;
    for (at, c) in css.char_indices() {
        match (quote, c) {
            _ if escaped => escaped = false,
            (_, '\\') => escaped = true,
            (Some(end), _) if end == c => quote = None,
            (Some(_), _) => {}
            (None, '"') => quote = Some('"'),
            (None, '{') => {
                let selector = css[start..at].trim();
                let is_rule = !selector.starts_with('@');
                if is_rule && open[open.len() - 1] {
                    found.push(selector.to_owned());
                }
                open.push(open[open.len() - 1] && !is_rule && !selector.contains("keyframes"));
                start = at + 1;
            }
            (None, '}') => {
                open.pop();
                start = at + 1;
            }
            (None, ';') => start = at + 1,
            _ => {}
        }
    }
    found
}

/// What the recipients get, and what the window for writing cleans once more.
fn check_quote(name: &str, html: &str) {
    let quoted = quote(html).html;
    for ours in [
        "/link?",
        "/remote/5?",
        ".localhost",
        "/picture/",
        "tauri:",
        "ipc:",
    ] {
        let in_tags = tags(&quoted).into_iter().flat_map(|(_, all)| all);
        for (attribute, value) in in_tags.filter(|(a, _)| a != "alt" && a != "title") {
            assert!(!value.contains(ours), "{name}: {attribute}={value}");
        }
    }
    let is_address = |value: &str| value.starts_with("cid:") || value.starts_with("http");
    let mut plain = quoted.clone();
    for (tag, attributes) in tags(&quoted) {
        for (attribute, value) in attributes {
            let value = value.replace("&amp;", "&");
            match &*attribute {
                "href" => assert!(
                    value.starts_with('#') || safe_link(&value).is_some(),
                    "{name}: {value}"
                ),
                "src" | "srcset" | "background" => {
                    assert!(is_address(&value), "{name}: {tag} {attribute}={value}");
                }
                _ => {}
            }
        }
    }
    if let Some(rest) = quoted.strip_prefix("<style>") {
        let (css, rest) = rest.split_once("</style>").unwrap();
        for selector in selectors(css) {
            assert!(selector.starts_with(".cq-1"), "{name}: {selector}");
        }
        for address in css.split("url(\"").skip(1) {
            assert!(is_address(address), "{name}: {css}");
        }
        plain = rest.to_owned();
    }
    assert!(plain.starts_with("<div class=\"cq-1"), "{name}: {plain}");
    assert!(!plain.contains("<style"), "{name}");
    check(name, &blocked(&quoted).html, false);
}

#[test]
fn quotes_are_harmless() {
    for (name, html) in all_samples() {
        check_quote(&name, &html);
        // Reading it again changes nothing.
        let once = quote(&html).html;
        let tags_of = |html: &str| {
            let mut all = tags(html);
            all.iter_mut().for_each(|(_, attributes)| attributes.sort());
            all
        };
        let page = once.replacen("<div class=\"cq-1", "<body class=\"cq-1", 1);
        let twice = quote(&page).html;
        // The pictures from the addresses have other ones by now.
        if !once.contains("cid:") {
            assert_eq!(tags_of(&twice), tags_of(&once), "{name}");
        }
    }
}

#[test]
fn quotes_show_what_the_original_did() {
    let cid = quote(&sample("inline-cid-image"));
    assert!(cid.html.contains("src=\"cid:new\""), "{}", cid.html);
    assert_eq!(cid.shown.len(), 1);

    let data = quote(&sample("inline-data-image"));
    assert!(data.html.contains("src=\"cid:embedded\""), "{}", data.html);
    assert!(!data.html.contains("data:"));
    assert_eq!(picture_type(&data.embedded[0].1), Some("image/png"));

    let link = quote("<a href='https://example.com/?a=1&amp;b=2'>x</a>").html;
    assert!(
        link.contains("href=\"https://example.com/?a=1&amp;b=2\""),
        "{link}"
    );
    let page = quote(
        "<html class=dark><head><style media=print>p{top:0}</style><style>.dark body.x b{top:0}\
         body{margin:0}</style></head><body class=x text=navy dir=rtl style='color:red'>1</body>",
    );
    assert_eq!(
        page.html,
        "<style>@media print{.cq-1 p{top:0;}\n}\n.cq-1 .dark body.x b{top:0;}\n\
         .cq-1{margin:0;}\n</style><div class=\"cq-1 dark x\" dir=\"rtl\" \
         style=\"color:navy;color:red;\">1</div>"
    );
}

#[test]
fn quotes_have_no_tracking_pixels() {
    for tracker in [
        "<img src='https://t.example/o' width=1 height=1>",
        "<img src='https://t.example/o' style='width:1px !important'>",
        "<img src='https://t.example/o' style='display:none'>",
        "<img src='https://t.example/o' height=0>",
    ] {
        let html = quote(tracker).html;
        assert!(!html.contains("t.example"), "{html}");
    }
    assert!(
        !quote(&sample("tracking-pixel"))
            .html
            .contains("width=\"1\"")
    );
    let shown = quote("<img src='https://a.example/x.png' width=100%>").html;
    assert!(shown.contains("https://a.example/x.png"), "{shown}");
}

#[test]
fn messages_keep_their_looks() {
    let page = |name| blocked(&sample(name)).html;
    let legacy = page("legacy-font-tags");
    for part in [
        "bgcolor=\"#FFFFCC\"",
        "text=\"navy\"",
        "<center>",
        "face=\"Comic Sans MS\"",
        "Best wishes",
        "align=\"right\"",
    ] {
        assert!(legacy.contains(part), "{part}: {legacy}");
    }
    for (name, part) in [
        ("strong-css-layout", "linear-gradient(90deg,#fde,#def)"),
        ("responsive-media-queries", "(max-width:480px)"),
        ("outlook-mso", "p.MsoNormal"),
        ("outlook-bulletproof-button", "Confirm</a>"),
        ("right-to-left", "dir=\"rtl\""),
        ("survey-form", "Great"),
        ("inline-data-image", "src=\"data:image/png;base64,"),
    ] {
        assert!(page(name).contains(part), "{name}: {}", page(name));
    }
    let with_doctype = blocked("<!DOCTYPE html><p>x").html;
    assert!(with_doctype.starts_with("<!DOCTYPE html><html>"));
    assert!(blocked("<p>x").html.starts_with("<html>"));
}

#[test]
fn links_say_where_they_go() {
    let page = blocked(&sample("link-misleading-text")).html;
    let link = tags(&page).into_iter().find(|(tag, _)| tag == "a").unwrap();
    let get = |name: &str| link.1.iter().find(|(n, _)| n == name).unwrap().1.as_str();
    // The browser must not learn the address, or it would connect before the user is asked.
    let query = get("href").strip_prefix("/link?").unwrap();
    assert!(!query.contains("evil.example"));
    let address = link_address(query).unwrap();
    assert_eq!(address.as_str(), "https://evil.example/login");
    assert_eq!(get("title"), "https://evil.example/login");
    assert_eq!(get("target"), "_blank");

    // Browsers use the first title, which is not the one of the sender.
    let page = blocked("<a title='https://bank.example' href='https://evil.example/?a=\"&amp;b'>x");
    let link = tags(&page.html).into_iter().find(|(tag, _)| tag == "a");
    let link = link.unwrap().1;
    let title = link.iter().find(|(name, _)| name == "title").unwrap();
    assert_eq!(title.1, "https://evil.example/?a=%22&amp;b");
    let href = link.iter().find(|(name, _)| name == "href").unwrap();
    let address = link_address(href.1.strip_prefix("/link?").unwrap()).unwrap();
    assert_eq!(address.as_str(), "https://evil.example/?a=%22&b");
    assert_eq!(link_address("javascript%3Aalert(1)"), None);

    let contents = blocked(&sample("table-of-contents")).html;
    let link = tags(&contents).into_iter().find(|(tag, _)| tag == "a");
    assert!(link.unwrap().1.iter().all(|(name, _)| name != "target"));
    assert!(contents.contains("id=\"fixes\""));
    let map = blocked(&sample("image-map")).html;
    assert!(
        map.contains("usemap=\"#nav\"") && map.contains("<area href=\"/link?"),
        "{map}"
    );
}

#[test]
fn only_harmless_links_can_be_opened() {
    for good in [
        "https://example.com/a?b#c",
        "http://localhost:8080/",
        "mailto:a@example.com",
        " HTTPS://EXAMPLE.com",
    ] {
        assert!(safe_link(good).is_some(), "{good}");
    }
    for bad in [
        "javascript:alert(1)",
        "java\nscript:alert(1)",
        "data:text/html,x",
        "file:///C:/Windows/System32/calc.exe",
        "ms-calculator:",
        "http://tauri.localhost/",
        "http://IPC.localhost./canary",
        "https://mail.localhost/message/1",
        "tauri://localhost/",
        "mail://localhost/message/1",
        "/relative",
        "",
    ] {
        assert!(safe_link(bad).is_none(), "{bad}");
    }
    let url = safe_link("https://bank.example@evil.example/").unwrap();
    assert_eq!(url.host_str(), Some("evil.example"));
}

/// The browser would write it to its history.
#[test]
fn messages_have_no_title() {
    for html in [
        "<html><head><title>secret</title></head><body>a</body></html>",
        "a<title>secret</title><svg><title>secret</title></svg>",
    ] {
        let page = blocked(html).html;
        assert!(
            !page.contains("<title") && !page.contains("secret"),
            "{page}"
        );
    }
}

#[test]
fn remote_pictures_are_blocked_until_allowed() {
    for name in ["remote-images", "remote-backgrounds"] {
        let html = sample(name);
        let page = blocked(&html);
        assert!(page.has_remote, "{name}");
        assert!(!page.html.contains("remote"), "{name}: {}", page.html);
        let page = with_remote(&html);
        assert!(
            page.has_remote && page.html.contains("/remote/5?"),
            "{name}"
        );
        assert!(!page.html.contains("://"), "{name}: {}", page.html);
    }
    assert!(!blocked(&sample("inline-data-image")).has_remote);

    let page = with_remote("<img src='//a.example/x.png?a=1&amp;b=ü'>").html;
    let query = page.split("/remote/5?").nth(1).unwrap();
    let address = remote_address(query.split('"').next().unwrap()).unwrap();
    assert_eq!(address.as_str(), "https://a.example/x.png?a=1&b=%C3%BC");
    assert_eq!(remote_address("file%3A%2F%2F%2Fetc%2Fpasswd"), None);

    let set = "<img srcset='https://a.example/1,2.png 1x,https://b.example/3 2x, x 3x'>";
    let set = with_remote(set).html;
    assert_eq!(set.matches("/remote/5?").count(), 2, "{set}");
    assert!(set.contains(" 1x, /remote/5?") && set.contains(" 2x\""));

    let mixed =
        "<img srcset='https://a.example/1 1x, cid:a 2x' alt='A &amp; B' width=9 src=//b.example/2>";
    let pictures = Pictures {
        attached: HashMap::from([("a".to_owned(), "/picture/7".to_owned())]),
        ..Pictures::default()
    };
    let page = sanitize_html(mixed, pictures);
    assert!(page.has_remote);
    assert!(
        page.html.contains("srcset=\"/picture/7 2x\""),
        "{}",
        page.html
    );
    assert!(page.html.contains("alt=\"A &amp; B\""), "{}", page.html);
    assert!(!page.html.contains(" src=") && !page.html.contains("/blocked"));
}

#[test]
fn tracking_pixels_are_never_loaded() {
    let trackers = [
        &*sample("tracking-pixel"),
        "<img src='https://t.example/o' width=1 height=1>",
        "<img srcset='https://t.example/o 1x' width=1>",
        "<img src='https://t.example/o' style='width:1px !important'>",
        "<img src='https://t.example/o' style='display:none'>",
        "<img src='https://t.example/o' height=0>",
    ];
    for tracker in trackers {
        // Nobody has to be asked about them either.
        for page in [blocked(tracker), with_remote(tracker)] {
            assert!(!page.has_remote, "{tracker}");
            assert!(!page.html.contains("<img"), "{}", page.html);
        }
    }
    let others = [
        "<img src='https://a.example/x.png'>",
        "<img src='https://a.example/x.png' width=100%>",
        // A line, and a picture that only narrow windows show.
        "<img src='https://a.example/x.png' width=600 height=1>",
        "<img src='https://a.example/x.png' height=1 style='width:100%'>",
        "<img src='https://a.example/x.png' width=320 style='display:none'>",
    ];
    for other in others {
        assert!(blocked(other).has_remote, "{other}");
        let page = with_remote(other);
        assert!(
            page.has_remote && page.html.contains("/remote/5?"),
            "{other}"
        );
    }
    // Attached pictures tell nobody anything.
    let own = "<img src='data:image/png;base64,AAAA' width=1 height=1>";
    assert!(blocked(own).html.contains("data:image/png"));
}

#[test]
fn attached_pictures_are_shown() {
    let html = sample("inline-cid-image");
    let id = "image001.png@example.com";
    let attached = HashMap::from([
        (id.to_owned(), "/picture/7".to_owned()),
        ("other".to_owned(), "/picture/8".to_owned()),
    ]);
    for html in [html.clone(), html.replace("@example", "%40example")] {
        let pictures = Pictures {
            attached: attached.clone(),
            ..Pictures::default()
        };
        let page = sanitize_html(&html, pictures);
        assert!(page.html.contains("src=\"/picture/7\""), "{}", page.html);
        assert_eq!(page.shown.iter().collect::<Vec<_>>(), [id]);
        assert!(!page.has_remote);
    }
    assert!(!blocked(&html).html.contains("src="));
}

/// Cleaning twice must not find anything new, or browsers could read the first result differently.
#[test]
fn the_result_is_stable() {
    let body = |html: &str| html.split_once("</head>").unwrap().1.to_owned();
    let sorted = |html: &str| {
        let mut tags = tags(html);
        tags.iter_mut().for_each(|(_, attributes)| {
            // Our own links are not web addresses, so the second time removes them.
            attributes.retain(|(name, _)| !matches!(&**name, "href" | "title" | "target" | "rel"));
            attributes.sort();
            attributes.dedup();
        });
        tags
    };
    for (name, html) in all_samples() {
        let once = body(&blocked(&html).html);
        let twice = body(&blocked(&once).html);
        assert_eq!(sorted(&twice), sorted(&once), "{name}");
    }
}

#[test]
fn broken_and_huge_input_is_no_problem() {
    let mut rng = fastrand::Rng::with_seed(1);
    let samples = all_samples();
    for _ in 0..500 {
        let (name, html) = &samples[rng.usize(..samples.len())];
        let mut chars: Vec<char> = html.chars().take(3000).collect();
        for _ in 0..rng.usize(1..8) {
            if chars.is_empty() {
                break;
            }
            let index = rng.usize(..chars.len());
            match rng.u8(..8) {
                0 => chars.truncate(index),
                1 => {
                    chars.remove(index);
                }
                _ => chars[index] = rng.choice(['<', '>', '"', '\'', '\\', '\0', '好']).unwrap(),
            }
        }
        let html: String = chars.into_iter().collect();
        check(name, &with_remote(&html).html, true);
        check_quote(name, &html);
    }
    quote(&"<div>".repeat(5_000));
    blocked(&"<div>".repeat(5_000));
    blocked(&"<body ".repeat(20_000));
    blocked(&"<b><p>".repeat(1_000));
}

#[test]
fn files_and_pictures_are_recognized() {
    assert!(is_viewable("报告.PDF") && is_viewable("a.b.docx"));
    for name in [
        "a.exe",
        "a.pdf.exe",
        "a.html",
        "a.docm",
        "a.svg",
        "a.lnk",
        "pdf",
        "",
    ] {
        assert!(!is_viewable(name), "{name}");
    }
    assert_eq!(picture_type(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
    assert_eq!(picture_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
    assert_eq!(
        picture_type(b"<svg xmlns='http://www.w3.org/2000/svg'>"),
        None
    );
    assert_eq!(picture_type(b"<html>"), None);
}

#[test]
fn programs_are_recognized_by_name() {
    for name in ["setup.exe", "发票.PDF.JS", "a.lnk", ".bat"] {
        assert!(is_often_refused(name), "{name}");
    }
    for name in ["exe", "a.pdf", "a.zip", "a.docm", "js.txt", ""] {
        assert!(!is_often_refused(name), "{name}");
    }
}
