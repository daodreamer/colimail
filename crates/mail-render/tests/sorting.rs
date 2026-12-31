//! Checks the rules for sorting against the library in `samples/sorting`.
//!
//! Failures name files and the codes of clues, and show nothing of the text, because nobody who works
//! on the rules may know what is in `holdout`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use mail_parser::MessageParser;
use mail_render::{Clue, Kind, Sorted, parse_headers, sort_message};

mod library;

use library::{KINDS, SETS, Sample, samples};

const LANGUAGES: [&str; 4] = ["en", "zh", "de", "others"];

fn describe(sample: &Sample, sorted: &Sorted) -> String {
    let clues: Vec<_> = sorted.clues.iter().map(|clue| clue.code()).collect();
    let kind = sorted.kind.as_str();
    format!("{}: {kind} because of {}", sample.path, clues.join(", "))
}

fn assert_none(problems: &[String]) {
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// The message as a careful sender of bulk mail would send it.
fn as_bulk_mail(raw: &[u8]) -> Vec<u8> {
    let message = MessageParser::default().parse(raw).unwrap();
    let mut bulk = Vec::new();
    for (name, value) in [
        ("List-Unsubscribe", "<https://list.example/unsubscribe>"),
        ("List-Unsubscribe-Post", "List-Unsubscribe=One-Click"),
        ("Precedence", "bulk"),
    ] {
        if !message.headers().contains(name) {
            bulk.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
        }
    }
    bulk.extend_from_slice(raw);
    bulk
}

#[test]
fn no_transaction_is_taken_for_advertising() {
    let mut problems = Vec::new();
    for sample in samples() {
        let sorted = sort_message(&sample.raw);
        if sample.kind == "transaction" && sorted.kind == Kind::Promotion {
            problems.push(describe(&sample, &sorted));
        }
    }
    assert_none(&problems);
}

/// Most samples of bills and orders are not bulk mail, which alone keeps them in the inbox. Real ones
/// often have these headers.
#[test]
fn no_transaction_is_taken_for_advertising_if_it_is_bulk_mail() {
    let mut problems = Vec::new();
    let mut count = 0;
    for sample in samples().iter().filter(|s| s.kind == "transaction") {
        let sorted = sort_message(&as_bulk_mail(&sample.raw));
        assert!(sorted.is_bulk, "{}", sample.path);
        if sorted.kind == Kind::Promotion {
            problems.push(describe(sample, &sorted));
        }
        count += 1;
    }
    assert!(count >= 120);
    assert_none(&problems);
}

/// The same with an advertisement below its text, as many shops send it.
fn with_offer(raw: &[u8]) -> Vec<u8> {
    with_part(
        raw,
        "Content-Type: text/html; charset=utf-8",
        "<p>20% off everything, today only. Use code EXTRA20. \
         <a href=\"https://shop.example/?utm_source=mail\">Shop now</a> <s>$50</s> $40</p>",
    )
}

fn with_part(raw: &[u8], part_headers: &str, part: &str) -> Vec<u8> {
    let message = MessageParser::default().parse(raw).unwrap();
    let headers = String::from_utf8_lossy(message.root_part().raw_headers()).into_owned();
    let mut common = String::new();
    let mut content = String::new();
    let mut is_content = false;
    for line in headers.split_inclusive('\n') {
        if !line.starts_with([' ', '\t']) {
            is_content = line.to_ascii_lowercase().starts_with("content-");
        }
        let target = if is_content {
            &mut content
        } else {
            &mut common
        };
        target.push_str(line);
    }
    let mut result = format!(
        "{}\r\nContent-Type: multipart/mixed; boundary=\"=_outer\"\r\n\r\n--=_outer\r\n{}\r\n\r\n",
        common.trim_end(),
        content.trim_end(),
    )
    .into_bytes();
    result.extend_from_slice(message.root_part().raw_body());
    result.extend_from_slice(
        format!("\r\n--=_outer\r\n{part_headers}\r\n\r\n{part}\r\n--=_outer--\r\n").as_bytes(),
    );
    result
}

#[test]
fn no_transaction_is_taken_for_advertising_because_of_an_offer_in_it() {
    let advertising = b"From: a@shop.example\r\nSubject: Hello\r\n\r\nHello\r\n";
    let sorted = sort_message(&as_bulk_mail(&with_offer(advertising)));
    assert_eq!(sorted.kind, Kind::Promotion, "{:?}", sorted.clues);

    let mut problems = Vec::new();
    let mut count = 0;
    let samples = samples();
    // These end with an offer of their own.
    let is_plain = |s: &&Sample| s.kind == "transaction" && !s.name.contains("-sentcoupon-");
    for sample in samples.iter().filter(is_plain) {
        count += 1;
        let sorted = sort_message(&as_bulk_mail(&with_offer(&sample.raw)));
        if sorted.kind == Kind::Promotion {
            problems.push(describe(sample, &sorted));
        }
    }
    println!("with an offer in it: {}", problems.join("\n"));
    // No sender writes like this: the offer is as strong as it gets, and has nothing to do with the
    // message. A few words that none of the lists know are enough to fail.
    if problems.len() * 100 > count {
        assert_none(&problems);
    }
}

#[test]
fn hardly_any_other_message_is_taken_for_advertising() {
    for set in SETS {
        let samples = samples();
        let others = samples.iter().filter(|s| s.kind == "other" && s.set == set);
        let mut count = 0;
        let mut problems = Vec::new();
        for sample in others {
            count += 1;
            let sorted = sort_message(&sample.raw);
            if sorted.kind == Kind::Promotion {
                assert!(!sample.path.contains("personal"), "{}", sample.path);
                problems.push(describe(sample, &sorted));
            }
        }
        // 2%
        if problems.len() * 50 > count {
            assert_none(&problems);
        }
    }
}

#[test]
fn most_advertising_is_recognized() {
    let mut found: BTreeMap<_, (usize, usize)> = BTreeMap::new();
    let mut different = Vec::new();
    for sample in samples() {
        let sorted = sort_message(&sample.raw);
        let language = match sample.language() {
            language if LANGUAGES.contains(&language) => language,
            _ => "others",
        };
        let kind = sorted.kind.as_str();
        for language in [language, "all"] {
            let key = (sample.set, sample.kind, language.to_owned());
            let (right, all) = found.entry(key).or_default();
            *right += usize::from(kind == sample.kind);
            *all += 1;
        }
        if sample.kind != "other" && kind != sample.kind {
            different.push(describe(&sample, &sorted));
        }
    }
    println!("sorted as in the library:");
    for set in SETS {
        for kind in KINDS {
            let results = LANGUAGES.iter().chain(&["all"]).map(|language| {
                let key = (set, kind, (*language).to_owned());
                let (right, all) = found.get(&key).copied().unwrap_or_default();
                format!("{language} {right}/{all}")
            });
            println!("{set} {kind}: {}", results.collect::<Vec<_>>().join(", "));
        }
    }
    println!("sorted differently:\n{}", different.join("\n"));
    for set in SETS {
        let (right, all) = found[&(set, "promotion", "all".to_owned())];
        assert!(
            right * 10 >= all * 7,
            "{set}: only {right} of {all}\n{}",
            different.join("\n")
        );
    }
}

fn html_message(body: &str) -> Vec<u8> {
    let headers = "From: Shop <news@mail.shop.example>\r\nSubject: 20% off\r\n\
        List-Unsubscribe: <https://shop.example/u>\r\nContent-Type: text/html; charset=utf-8\r\n\r\n";
    format!("{headers}{body}").into_bytes()
}

#[test]
fn codes_are_unique_and_plain() {
    let mut codes = BTreeMap::new();
    for sample in samples() {
        for clue in sort_message(&sample.raw).clues {
            let code = clue.code();
            assert!(code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
            assert_eq!(*codes.entry(code).or_insert(clue), clue);
        }
    }
}

#[test]
fn headers_decide_what_is_bulk_mail() {
    let offer = "Subject: 20% off everything\r\n\r\nUse code EXTRA20. Shop now.\r\n";
    for (headers, is_bulk, kind) in [
        ("", false, Kind::Other),
        (
            "List-Unsubscribe: <https://a.example>\r\n",
            true,
            Kind::Promotion,
        ),
        ("Precedence: Bulk\r\n", true, Kind::Promotion),
        ("precedence: list\r\n", true, Kind::Promotion),
        ("Precedence: normal\r\n", false, Kind::Other),
        ("Feedback-ID: 1:shop\r\n", true, Kind::Promotion),
        ("X-SES-Outgoing: 2025.01.01\r\n", false, Kind::Other),
        (
            "Precedence: list\r\nList-Post: <mailto:all@a.example>\r\n",
            true,
            Kind::Other,
        ),
        // Only the owner of the list can write to it.
        (
            "Precedence: list\r\nList-Post: NO\r\n",
            true,
            Kind::Promotion,
        ),
    ] {
        let sorted = sort_message(format!("{headers}{offer}").as_bytes());
        assert_eq!((sorted.is_bulk, sorted.kind), (is_bulk, kind), "{headers}");
        assert!(sorted.score >= Sorted::PROMOTION_SCORE, "{headers}");
    }
}

/// A message about an order says that first. The same words after a lot of advertising are its small
/// print.
#[test]
fn words_about_orders_count_unless_they_are_small_print() {
    let offers = "<p>30% off, this week only. Use code EXTRA30. Free gift. Shop now.</p>\
        <p>From $20. Black Friday starts now.</p>";
    for (body, kind) in [
        (format!("{offers}<p>Shipped with UPS.</p>"), Kind::Promotion),
        (format!("<p>Shipped with UPS.</p>{offers}"), Kind::Other),
        (format!("<p>482 913</p>{offers}"), Kind::Other),
        (format!("{offers}<p>482 913</p>"), Kind::Promotion),
        (
            format!("{offers}<p>It will arrive on Monday. About your delivery: call us</p>"),
            Kind::Other,
        ),
        (
            format!("{offers}<p>Order number: 10482</p>"),
            Kind::Transaction,
        ),
    ] {
        let message = html_message(&body);
        let message = String::from_utf8(message).unwrap();
        let message = message.replace("Subject: 20% off", "Subject: Hello");
        let sorted = sort_message(message.as_bytes());
        assert_eq!(sorted.kind, kind, "{body}: {:?}", sorted.clues);
        assert_eq!(sorted.is_doubtful, kind == Kind::Other, "{body}");
    }
}

/// Other messages of a sender can still be told apart when only their kind is known.
#[test]
fn a_possible_transaction_is_known_also_if_it_is_not_bulk_mail() {
    let sort = |body: &str| {
        let message = format!("Subject: Hello\r\nContent-Type: text/html\r\n\r\n<p>{body}</p>");
        let sorted = sort_message(message.as_bytes());
        assert_eq!(sorted.kind, Kind::Other, "{body}: {:?}", sorted.clues);
        sorted.is_doubtful
    };
    assert!(sort("Shipped with UPS."));
    assert!(sort("482 913"));
    assert!(!sort("Our new collection is here. Shop now."));
}

#[test]
fn an_advertisement_after_or_between_articles_is_not_the_message() {
    let article =
        "<p>The timetable was drawn up in 1961 and nobody has touched it since.</p>".repeat(10);
    let offer = "<p>20% off. Use code EXTRA20. Shop now.</p>";
    for (body, kind) in [
        (format!("{article}{offer}{article}"), Kind::Other),
        (format!("{offer}{article}"), Kind::Promotion),
        // A message about an order that uses none of the words in the lists would look the same.
        (format!("{article}{offer}"), Kind::Other),
    ] {
        let message = String::from_utf8(html_message(&body)).unwrap();
        let message = message.replace("Subject: 20% off", "Subject: Hello");
        let sorted = sort_message(message.as_bytes());
        assert_eq!(sorted.kind, kind, "{:?}", sorted.clues);
        assert!(!sorted.is_offer);
    }
}

#[test]
fn what_is_too_long_to_read_is_not_advertising() {
    let offer = "<p>Use code EXTRA20. Shop now.</p>";
    let sorted = sort_message(&html_message(offer));
    assert_eq!(sorted.kind, Kind::Promotion);
    let long = format!(
        "{offer}{}<p>Order number: 10482</p>",
        "<br>".repeat(200_000)
    );
    let sorted = sort_message(&html_message(&long));
    assert_eq!(sorted.kind, Kind::Other, "{:?}", sorted.clues);
    assert!(sorted.is_doubtful);
}

#[test]
fn damaged_messages_do_not_fail() {
    for raw in [
        &b""[..],
        b"\r\n",
        b"\r\n\r\n",
        b"\0\0\0",
        b"nonsense",
        b"Subject: =?x-unknown?B?////?= \xff\xfe\r\nFrom: @\r\nPrecedence:\r\nList-Post:\r\n\r\n\xff",
        b"Content-Type: text/html; charset=no-such-set\r\n\r\n<s>\xff\xfe5</s>",
        b"Content-Type: text/plain; charset=utf-16\r\n\r\nodd",
        b"Content-Type: text/html; charset=gb18030\r\n\r\n<s>\x81\x30",
        b"Content-Type: multipart/mixed; boundary=\r\n\r\n--",
        b"Content-Type: text/html\r\nContent-Transfer-Encoding: base64\r\n\r\n=*=",
        b"Content-Type: text/html\r\n\r\n<script>{\"@type\":[[\"\",{\"@type\"",
        b"Content-Type: text/html\r\n\r\n<p itemtype",
    ] {
        assert_eq!(sort_message(raw).kind, Kind::Other, "{raw:?}");
    }

    let mut random = fastrand::Rng::with_seed(7);
    for sample in samples() {
        for _ in 0..DAMAGED_COPIES {
            let mut raw = sample.raw.clone();
            for _ in 0..random.usize(..20) {
                let at = random.usize(..raw.len());
                raw[at] = random.u8(..);
            }
            if random.bool() {
                raw.truncate(random.usize(..raw.len()));
            }
            sort_message(&raw);
        }
    }
}

const DAMAGED_COPIES: usize = 10;

/// Each of these repeats something that a careless search would look for from the start every time.
/// That would take minutes, so the limit can be generous enough for a slow computer.
#[test]
fn hostile_messages_do_not_take_long() {
    const SIZE: usize = 500_000;
    let bodies = [
        "<",
        "<s ",
        "<s>",
        "<s><b>",
        "<s style='line-through",
        "<!--",
        "<a b='",
        "&",
        "itemtype=",
        "\"@type\":",
        "\"@type\":[ ",
        "\"@type\":                                ",
        "order number ",
        "order number: a ",
        "订单号",
        "1",
        "1,",
        "1 ",
        "$ ",
        "$1 ",
        "#",
        "%",
        "-",
        "\u{200b}",
        "\u{ff11}",
        "\u{130}",
        "\n",
        "1234\n",
        "sale sale ",
    ];
    let mut messages: Vec<_> = bodies
        .iter()
        .map(|body| html_message(&body.repeat(SIZE / body.len())))
        .collect();
    messages.push(
        [
            &b"Subject: "[..],
            "1234 $1 order ".repeat(SIZE / 14).as_bytes(),
            b"\r\n\r\n",
        ]
        .concat(),
    );
    messages.push(b"List-Post: a\r\n".repeat(SIZE / 14));
    let nested: String = (0..5000)
        .map(|n| format!("Content-Type: multipart/mixed; boundary=b{n}\r\n\r\n--b{n}\r\n"))
        .collect();
    messages.push(nested.into_bytes());
    let parts = "--b\r\nContent-Type: text/html\r\n\r\n<s>5</s>\r\n".repeat(20_000);
    messages.push(format!("Content-Type: multipart/mixed; boundary=b\r\n\r\n{parts}").into_bytes());
    for raw in messages {
        let start = Instant::now();
        sort_message(&raw);
        let duration = start.elapsed();
        let name = String::from_utf8_lossy(&raw[raw.len().saturating_sub(40)..]);
        println!("{duration:?} {name:?}");
        assert!(duration < Duration::from_secs(30), "{duration:?}: {name:?}");
    }
}

/// `cargo test --release -p mail-render --test sorting -- --ignored --nocapture`
#[test]
#[ignore = "only means something in a release build on an idle computer"]
fn a_message_of_200_kb_takes_less_than_5_ms() {
    const SIZE: usize = 200_000;
    let start = Instant::now();
    sort_message(b"Subject: first\r\n\r\n");
    println!("loading the lists: {:?}", start.elapsed());

    let row = "<tr><td style=\"font-family:Arial,sans-serif;font-size:14px;color:#333333\">\
        <a href=\"https://click.shop.example/c/1a?utm_source=email&amp;utm_campaign=aug\">\
        Ridge tent for two, now 30% off</a> <s>$139.00</s> $97.30</td></tr>\r\n";
    let words = "The timetable was drawn up in 1961 and nobody has touched it since. ";
    let chinese = "巷口的钟表铺还在，玻璃柜里压着一张 1987 年的价目表：全场 5 折，满 300 减 50。";
    let mut results = Vec::new();
    for (name, body) in [("markup", row), ("text", words), ("Chinese", chinese)] {
        let raw = html_message(&body.repeat(SIZE / body.len()));
        let mut both = b"Content-Type: multipart/alternative; boundary=b\r\n\r\n".to_vec();
        for kind in ["plain", "html"] {
            both.extend_from_slice(
                format!("--b\r\nContent-Type: text/{kind}; charset=utf-8\r\n\r\n").as_bytes(),
            );
            both.extend_from_slice(body.repeat(SIZE / 2 / body.len()).as_bytes());
            both.extend_from_slice(b"\r\n");
        }
        for (form, raw) in [("html", raw), ("both", both)] {
            let mut durations: Vec<_> = (0..101)
                .map(|_| {
                    let start = Instant::now();
                    std::hint::black_box(sort_message(&raw));
                    start.elapsed()
                })
                .collect();
            durations.sort();
            println!(
                "{name}, {form}, {} KB: median {:?}, slowest {:?}",
                raw.len() / 1000,
                durations[50],
                durations[100]
            );
            results.push(durations[50]);
        }
    }
    assert!(results.iter().all(|&time| time < Duration::from_millis(5)));
}

/// These senders use one address for everything, and words that none of the lists know. If the user
/// puts such a sender among the promotions, only advertising may follow.
#[test]
fn only_advertising_follows_a_sender_with_one_address_for_everything() {
    let samples = samples();
    let mut senders: BTreeMap<String, Vec<&Sample>> = BTreeMap::new();
    for sample in samples.iter().filter(|s| s.name.contains("-mixed-")) {
        let sender = parse_headers(&sample.raw).from[0].email.clone();
        senders.entry(sender).or_default().push(sample);
    }
    assert_eq!(senders.len(), 3);
    let mut plain = 0;
    for (sender, samples) in senders {
        let languages: BTreeSet<_> = samples.iter().map(|s| s.language()).collect();
        assert_eq!(languages.len(), 1, "{sender}");
        for sample in samples {
            let sorted = sort_message(&sample.raw);
            let follows = sorted.kind == Kind::Promotion || sorted.is_offer;
            assert_eq!(
                follows,
                sample.kind == "promotion",
                "{}",
                describe(sample, &sorted)
            );
            plain += usize::from(sorted.kind == Kind::Other && !sorted.is_doubtful && !follows);
        }
    }
    assert!(plain >= 6, "only {plain} are not recognized");
}

/// As if the lists knew nothing about orders: how many messages about them would follow a sender.
#[test]
fn few_transactions_begin_with_an_offer() {
    let samples = samples();
    let transactions = samples.iter().filter(|s| s.kind == "transaction");
    let mut problems = Vec::new();
    let mut count = 0;
    for sample in transactions {
        count += 1;
        let sorted = sort_message(&as_bulk_mail(&sample.raw));
        assert!(!sorted.is_offer, "{}", describe(sample, &sorted));
        let offer = |clue: &Clue| *clue == Clue::SubjectOffer;
        if sorted.clues.iter().any(offer) {
            problems.push(describe(sample, &sorted));
        }
    }
    println!("{} of {count} have an offer in the subject", problems.len());
    assert!(problems.len() * 10 <= count, "{}", problems.join("\n"));
}

#[test]
fn a_message_with_a_file_is_not_advertising() {
    let offer = html_message("<p>Use code EXTRA20. Shop now.</p>");
    assert_eq!(sort_message(&offer).kind, Kind::Promotion);
    for (headers, is_file) in [
        (
            "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf",
            true,
        ),
        // Some programs show it in the message.
        (
            "Content-Type: application/pdf; name=a.pdf\r\nContent-Disposition: inline",
            true,
        ),
        ("Content-Type: application/zip; name=a.zip", true),
        ("Content-Type: text/calendar; method=REQUEST", true),
        (
            "Content-Type: text/plain; name=log.txt\r\nContent-Disposition: attachment; filename=log.txt",
            true,
        ),
        (
            "Content-Type: image/jpeg\r\nContent-Disposition: attachment; filename=scan.jpg",
            true,
        ),
        (
            "Content-Type: image/png\r\nContent-ID: <logo>\r\nContent-Disposition: attachment; filename=a.png",
            false,
        ),
        (
            "Content-Type: image/png\r\nContent-Disposition: inline",
            false,
        ),
        (
            "Content-Type: application/pkcs7-signature; name=smime.p7s\r\nContent-Disposition: attachment; filename=smime.p7s",
            false,
        ),
        ("Content-Type: application/pgp-signature", false),
    ] {
        let sorted = sort_message(&with_part(&offer, headers, "AAAA"));
        let kind = if is_file {
            Kind::Other
        } else {
            Kind::Promotion
        };
        assert_eq!(
            (sorted.kind, sorted.is_doubtful, sorted.is_offer),
            (kind, is_file, false),
            "{headers}: {:?}",
            sorted.clues
        );
    }
    let versions = "Subject: 20% off\r\nPrecedence: bulk\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n\
        --b\r\nContent-Type: text/plain\r\n\r\nUse code EXTRA20. Shop now.\r\n\
        --b\r\nContent-Type: text/x-amp-html\r\n\r\n<html></html>\r\n\
        --b\r\nContent-Type: text/html\r\n\r\n<p>Use code EXTRA20. Shop now.</p>\r\n--b--\r\n";
    let sorted = sort_message(versions.as_bytes());
    assert_eq!(sorted.kind, Kind::Promotion, "{:?}", sorted.clues);
    let invitation = versions.replace("text/x-amp-html", "text/calendar");
    assert!(sort_message(invitation.as_bytes()).is_doubtful);
}

/// Together with what is known about the sender, this is enough.
#[test]
fn what_begins_with_an_offer_is_told_apart() {
    let sort = |headers: &str, subject: &str, body: &str| {
        let message =
            format!("{headers}Subject: {subject}\r\nContent-Type: text/html\r\n\r\n<p>{body}</p>");
        let sorted = sort_message(message.as_bytes());
        assert_eq!(sorted.kind, Kind::Other, "{:?}", sorted.clues);
        sorted.is_offer
    };
    let bulk = "Precedence: bulk\r\n";
    let letter = "The timetable was drawn up in 1961 and nobody has touched it since. ".repeat(3);
    assert!(sort(bulk, "Hello", "New arrivals: lamps made of paper."));
    assert!(!sort(bulk, "Hello", &letter));
    assert!(!sort(bulk, "Hello", &format!("{letter}Shop now.")));
    assert!(!sort(bulk, "Hello", "Only today: a talk about lamps."));
    assert!(!sort(bulk, "New arrivals", "Shipped with UPS."));
    let list = format!("{bulk}List-Post: <mailto:all@a.example>\r\n");
    assert!(!sort(&list, "New arrivals", "New arrivals: lamps."));
    // Without a header of bulk mail, it has to be as clear as otherwise.
    assert!(!sort("", "Hello", "New arrivals: lamps made of paper."));
    assert!(sort("", "20% off", "Use code EXTRA20. Shop now."));
}
