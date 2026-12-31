//! Which way out of a mailing list is offered, for the messages in `samples/unsubscribe`, and for
//! headers that somebody has written to do harm.

use std::{fs, path::Path};

use mail_render::{Way, find_unsubscribe, sender};

const PAGE: &str = "https://shop.example/leave?id=81";
const MAIL: &str = "mailto:leave@shop.example?subject=leave-81";
const POST: &str = "List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n";

/// The kind of the way, and its address.
type Found = Option<(&'static str, String)>;

fn found(raw: &[u8]) -> Found {
    let found = find_unsubscribe(raw, &sender(raw))?;
    Some(match found.way {
        Way::OneClick(url) => ("one click", url.into()),
        Way::Mail(link) => ("mail", link),
        Way::Page(url) => ("page", url.into()),
    })
}

fn some(kind: &'static str, address: &str) -> Found {
    Some((kind, address.to_owned()))
}

/// One click is only offered if nothing is missing.
#[test]
fn samples_get_the_right_way() {
    let expected = [
        ("one-click", some("one click", PAGE)),
        ("outlook", some("one click", PAGE)),
        ("two-signatures", some("one click", PAGE)),
        ("two-signatures-wrong-one", some("mail", MAIL)),
        ("no-https", some("mail", "mailto:leave@shop.example")),
        ("no-post-header", some("mail", MAIL)),
        ("headers-not-signed", some("mail", MAIL)),
        ("signature-failed", some("page", PAGE)),
        ("no-results", some("page", PAGE)),
        ("forged-results", some("page", PAGE)),
        ("sender-unconfirmed", None),
        ("sender-disguised", None),
        ("nothing", None),
    ];
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/samples/unsubscribe");
    for (name, expected) in &expected {
        let raw = fs::read(samples.join(format!("{name}.eml"))).unwrap();
        assert_eq!(found(&raw), *expected, "{name}");
        // Files can have other line breaks after a checkout.
        let raw = String::from_utf8(raw).unwrap().replace("\r\n", "\n");
        assert_eq!(found(raw.as_bytes()), *expected, "{name}");
    }
    assert_eq!(fs::read_dir(samples).unwrap().count(), expected.len());
}

/// A signature of `d`, over these headers.
fn signature(d: &str, s: &str, b: &str, h: &str) -> String {
    format!("DKIM-Signature: v=1; a=rsa-sha256; d={d}; s={s}; h={h}; bh=x=; b={b}\r\n")
}

fn results(results: &str) -> String {
    format!("Authentication-Results: mx.example; {results}\r\n")
}

const BOTH: &str = "From:List-Unsubscribe:List-Unsubscribe-Post";

fn message(headers: &str) -> Vec<u8> {
    format!("{headers}From: A <a@shop.example>\r\n\r\nText").into_bytes()
}

/// With a good signature, and this value of `List-Unsubscribe`.
fn signed(value: &str) -> Vec<u8> {
    message(&format!(
        "{}{}List-Unsubscribe: {value}\r\n{POST}",
        results("dkim=pass header.d=shop.example"),
        signature("shop.example", "k1", "abc", BOTH)
    ))
}

#[test]
fn only_the_first_results_are_believed() {
    let list = format!("List-Unsubscribe: <{PAGE}>\r\n{POST}");
    let good = results("dkim=pass header.d=shop.example");
    let signature = signature("shop.example", "k1", "abc", BOTH);
    let of = |results: &str| found(&message(&format!("{results}{signature}{list}")));
    assert_eq!(of(&good), some("one click", PAGE));
    assert_eq!(
        of(&(good.clone() + &results("dkim=fail"))),
        some("one click", PAGE)
    );
    // Also if the second one names the same server.
    for first in [
        "dkim=fail header.d=shop.example",
        "dkim=none",
        "spf=pass",
        "none",
    ] {
        assert_eq!(of(&(results(first) + &good)), some("page", PAGE), "{first}");
    }
    assert_eq!(
        of(&format!("Authentication-Results:\r\n{good}")),
        some("page", PAGE)
    );
}

#[test]
fn results_must_name_a_signature_that_covers_both_headers() {
    let list = format!("List-Unsubscribe: <{PAGE}>\r\n{POST}");
    let covering = signature("shop.example", "k1", "ab c+/D", BOTH);
    let of = |value: &str, signatures: &str| {
        let is_offered = found(&message(&format!("{}{signatures}{list}", results(value))));
        assert!(is_offered.is_some());
        is_offered == some("one click", PAGE)
    };
    for good in [
        "dkim=pass header.d=shop.example",
        "DKIM/1 = Pass (good) Header.D=Shop.example Header.S=K1",
        "dkim=pass header.i=@shop.example",
        "dkim=pass header.i=news@mail.shop.example",
        "dkim=pass header.b=abc+/D header.d=shop.example",
        "dkim=pass header.b=\"abc+/D\" header.d=shop.example",
        "dkim=pass reason=\"dkim=fail; x\" header.d=shop.example",
        "dkim=fail header.d=other.example; dkim=pass header.d=shop.example",
    ] {
        assert!(of(good, &covering), "{good}");
    }
    for bad in [
        "dkim=pass",
        "dkim=pass header.d=other.example",
        "dkim=pass header.d=example",
        "dkim=pass header.d=shop.example.evil.example",
        "dkim=pass header.i=@notshop.example",
        "dkim=pass header.d=shop.example header.s=k2",
        "dkim=pass header.d=shop.example header.b=ABC",
        "dkim=policy header.d=shop.example",
        "dkim=passed header.d=shop.example",
        "x-dkim=pass header.d=shop.example",
        "arc=pass header.d=shop.example",
        "spf=pass (dkim=pass header.d=shop.example)",
        "spf=pass smtp.mailfrom=\"a; dkim=pass header.d=shop.example\"@x.example",
        "spf=pass (; dkim=pass header.d=shop.example",
    ] {
        assert!(!of(bad, &covering), "{bad}");
    }

    let name = "dkim=pass header.d=shop.example";
    for bad in [
        "From",
        "From:List-Unsubscribe",
        "From:List-Unsubscribe-Post",
        "List-Unsubscribe-Post:X-List-Unsubscribe",
        "",
    ] {
        assert!(
            !of(name, &signature("shop.example", "k1", "abc", bad)),
            "{bad}"
        );
    }
    let folded = "from : list-UNSUBSCRIBE:\r\n\tList-Unsubscribe-\r\n Post";
    assert!(of(name, &signature("shop.example", "k1", "abc", folded)));
    // A tag that is there twice makes a signature invalid.
    let twice = covering.replace("h=From", "h=From; h=From");
    assert!(!of(name, &twice));

    // Two of the same domain: it has to be clear that the right one has passed.
    let two = covering + &signature("shop.example", "k2", "xyz", "From");
    assert!(!of(name, &two));
    assert!(!of(
        &format!("{name}; dkim=fail header.d=shop.example"),
        &two
    ));
    assert!(!of(&format!("{name} header.s=k2"), &two));
    assert!(!of(&format!("{name} header.b=xyz"), &two));
    assert!(of(&format!("{name} header.s=k1"), &two));
    assert!(of(&format!("{name} header.b=abc"), &two));
}

#[test]
fn the_second_header_has_to_say_exactly_that() {
    let of = |post: &str| {
        let raw = signed(&format!("<{PAGE}>"));
        let raw = String::from_utf8(raw).unwrap().replace(POST, post);
        found(raw.as_bytes())
    };
    assert_eq!(
        of("List-Unsubscribe-Post:\r\n  List-Unsubscribe=One-Click \r\n"),
        some("one click", PAGE)
    );
    for bad in [
        "List-Unsubscribe=One-Click&x=1",
        "List-Unsubscribe=Two-Click",
        "list-unsubscribe=one-click",
        "List-Unsubscribe = One-Click",
        "List-Unsubscribe=One-Click (yes)",
        "\"List-Unsubscribe=One-Click\"",
        "",
    ] {
        let header = format!("List-Unsubscribe-Post: {bad}\r\n");
        assert_eq!(of(&header), some("page", PAGE), "{bad}");
    }
    // It would not be clear which one was signed.
    assert_eq!(of(&POST.repeat(2)), some("page", PAGE));
    let second = format!("{POST}List-Unsubscribe: <https://evil.example/>\r\n");
    assert_eq!(of(&second), some("page", PAGE));
}

#[test]
fn addresses_are_found_in_untidy_headers() {
    for (value, expected) in [
        // The first one that can be used.
        (
            "<https://a.example/1>, <https://b.example/2>",
            "https://a.example/1",
        ),
        (
            "<ftp://a.example>,<http://a.example>,<HTTPS://A.example/x>",
            "https://a.example/x",
        ),
        (
            "<mailto:a@x.example>, <https://a.example/1>",
            "https://a.example/1",
        ),
        // Broken lines and spaces inside do not count.
        (
            "\r\n <https://a.example/\r\n one/\r\n\ttwo?x=1 &y=2>",
            "https://a.example/one/two?x=1&y=2",
        ),
        // Comments, also with brackets of their own.
        (
            "(Web (or <https://b.example>) \\) ) <https://a.example/1> (end",
            "https://a.example/1",
        ),
        (
            "Leave here: <https://a.example/1>; thanks",
            "https://a.example/1",
        ),
        // Names that are not ASCII are shown and used in the form that cannot deceive.
        (
            "<https://b\u{fc}cher.example/\u{e4}>",
            "https://xn--bcher-kva.example/%C3%A4",
        ),
        (
            "<https://\u{430}pple.example/>",
            "https://xn--pple-43d.example/",
        ),
        // Not a login, but a part of the path.
        (
            "<https://a.example/me@b.example>",
            "https://a.example/me@b.example",
        ),
    ] {
        assert_eq!(
            found(&signed(value)),
            some("one click", expected),
            "{value}"
        );
    }
}

#[test]
fn dangerous_addresses_are_left_out() {
    let long = format!("<https://a.example/{}>", "a".repeat(8 * 1024));
    let endless = format!("<https://a.example/> ({})", "a".repeat(64 * 1024));
    for value in [
        "",
        "https://a.example/not-in-brackets",
        "<https://a.example/never-closed",
        "<https://me@a.example/>",
        "<https://me:secret@a.example/>",
        "<https://:secret@a.example/>",
        "<https://a.example/\u{0}x>",
        "<https://a.example/\u{1b}[31m>",
        "<https://a.example/\u{85}x>",
        "<https://a.example/<https://b.example/>>",
        "<https:a.example>",
        "<https://>",
        "<https://a b\u{7f}.example/>",
        "<http://a.example/>",
        "<javascript:alert(1)>",
        "<file:///etc/passwd>",
        "<//a.example/>",
        "<mailto:>",
        "<mailto:?subject=x>",
        "<mailto:nobody>",
        &long,
        &endless,
    ] {
        let start: String = value.chars().take(80).collect();
        assert_eq!(found(&signed(value)), None, "{start}");
    }
    // Bytes that are no text.
    let raw = signed("<https://a.example/\u{1}>");
    let raw: Vec<_> = raw
        .into_iter()
        .map(|b| if b == 1 { 0xff } else { b })
        .collect();
    assert_eq!(found(&raw), None);
}

#[test]
fn messages_come_before_pages_without_one_click() {
    let of = |value: &str| found(&message(&format!("List-Unsubscribe: {value}\r\n{POST}")));
    assert_eq!(of(&format!("<{PAGE}>, <{MAIL}>")), some("mail", MAIL));
    assert_eq!(of(&format!("<{PAGE}>, <mailto:?x>")), some("page", PAGE));
    assert_eq!(of("<http://a.example>"), None);
}

/// Without exactly one sender, a request could not be remembered.
#[test]
fn one_click_needs_a_sender() {
    let raw = String::from_utf8(signed(&format!("<{PAGE}>"))).unwrap();
    let two = raw.replace(
        "From: A <a@shop.example>",
        "From: a@shop.example, b@shop.example",
    );
    assert_eq!(found(two.as_bytes()), some("page", PAGE));
}

#[test]
fn lists_have_a_name_for_programs() {
    let of = |header: &str| {
        let raw = message(&format!("{header}List-Unsubscribe: <{PAGE}>\r\n"));
        find_unsubscribe(&raw, &sender(&raw)).unwrap().list
    };
    assert_eq!(
        of("List-Id: \"News, (all)\" <News.Shop.example>\r\n"),
        "news.shop.example"
    );
    assert_eq!(of(""), "");
    assert_eq!(of("List-Id: only words\r\n"), "");
    assert_eq!(of("List-Id: <a>\r\nList-Id: <b>\r\n"), "");
    assert_eq!(of(&format!("List-Id: <{}>\r\n", "a".repeat(256))), "");
}
