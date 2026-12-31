//! The library of messages that the sorting rules are written and checked with keeps its own rules,
//! which are described in `samples/sorting/README.md`.
//!
//! Failures name files of `holdout`, but show nothing of their text.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;

use mail_parser::MessageParser;
use mail_render::{parse_content, parse_headers};

const KINDS: [&str; 3] = ["transaction", "promotion", "other"];
const SETS: [&str; 2] = ["tuning", "holdout"];

/// These only identify a vocabulary.
const ALLOWED_HOSTS: [&str; 2] = ["schema.org", "www.w3.org"];

/// What a name without `https://` or `@` in front has to end with to count as a host. Anything
/// else could be the name of a file or a missing space after a full stop.
const TOP_LEVEL_DOMAINS: [&str; 40] = [
    "ai", "app", "at", "au", "biz", "ch", "cn", "co", "com", "de", "dev", "edu", "es", "eu", "fr",
    "gov", "hk", "info", "io", "it", "jp", "kr", "me", "net", "nl", "online", "org", "pl", "ru",
    "se", "shop", "site", "store", "top", "tv", "tw", "uk", "us", "vip", "xyz",
];

struct Sample {
    kind: &'static str,
    set: &'static str,
    /// Relative to the library, with `/` on every system.
    path: String,
    /// `zh-tricky-cart-01`
    name: String,
    raw: Vec<u8>,
}

impl Sample {
    fn language(&self) -> &str {
        self.name.split('-').next().unwrap()
    }

    fn is_tricky(&self) -> bool {
        self.name.split('-').any(|word| word == "tricky")
    }

    /// The headers of all parts as they are, and the text of all parts without its encoding.
    fn texts(&self) -> Vec<String> {
        let message = MessageParser::default().parse(&self.raw).unwrap();
        let mut texts = Vec::new();
        for part in message.root().parts() {
            texts.push(String::from_utf8_lossy(part.raw_headers()).into_owned());
            texts.extend(part.text().map(|text| text.into_owned()));
        }
        texts
    }
}

fn samples() -> Vec<Sample> {
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/samples/sorting");
    let mut samples = Vec::new();
    for kind in KINDS {
        for set in SETS {
            for entry in fs::read_dir(library.join(kind).join(set)).unwrap() {
                let file = entry.unwrap().path();
                let filename = file.file_name().unwrap().to_str().unwrap();
                let path = format!("{kind}/{set}/{filename}");
                let name = filename.strip_suffix(".eml");
                let name = name.unwrap_or_else(|| panic!("{path} is not an .eml file"));
                samples.push(Sample {
                    kind,
                    set,
                    name: name.to_owned(),
                    raw: fs::read(&file).unwrap(),
                    path,
                });
            }
        }
    }
    samples
}

fn assert_none(problems: &[String]) {
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn there_are_enough_samples_of_every_kind() {
    let samples = samples();
    let count = |matches: &dyn Fn(&Sample) -> bool| samples.iter().filter(|s| matches(s)).count();
    let mut problems = Vec::new();
    let mut at_least = |what: String, least: usize, found: usize| {
        if found < least {
            problems.push(format!("{what}: {found}, expected at least {least}"));
        }
    };

    for (kind, least) in [("transaction", 120), ("promotion", 80), ("other", 60)] {
        let plain = |set: Option<&str>| {
            count(&|s| s.kind == kind && !s.is_tricky() && set.is_none_or(|set| s.set == set))
        };
        at_least(kind.to_owned(), least, plain(None));
        at_least(
            format!("{kind}/holdout"),
            least.div_ceil(3),
            plain(Some("holdout")),
        );
        for set in SETS {
            for language in ["en", "zh", "de"] {
                let found = count(&|s| s.kind == kind && s.set == set && s.language() == language);
                at_least(format!("{kind}/{set} in {language}"), 1, found);
            }
        }
    }
    for (language, least) in [("en", 40), ("zh", 40), ("de", 20)] {
        let found =
            count(&|s| s.kind == "transaction" && !s.is_tricky() && s.language() == language);
        at_least(format!("transaction in {language}"), least, found);
    }
    at_least("tricky".to_owned(), 30, count(&Sample::is_tricky));
    let tricky_holdout = count(&|s| s.is_tricky() && s.set == "holdout");
    at_least("tricky in holdout".to_owned(), 10, tricky_holdout);
    assert_none(&problems);
}

#[test]
fn names_start_with_the_language_and_end_with_a_number() {
    let is_word = |word: &str| {
        !word.is_empty()
            && word
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    let is_name = |name: &str| {
        let words: Vec<_> = name.split('-').collect();
        let [language, what @ .., number] = words.as_slice() else {
            return false;
        };
        language.len() == 2
            && language.bytes().all(|b| b.is_ascii_lowercase())
            && !what.is_empty()
            && what.iter().all(|word| is_word(word))
            && number.len() == 2
            && number.bytes().all(|b| b.is_ascii_digit())
    };
    let samples = samples();
    let wrong = samples.iter().filter(|sample| !is_name(&sample.name));
    assert_none(&wrong.map(|sample| sample.path.clone()).collect::<Vec<_>>());
}

#[test]
fn every_sample_is_a_whole_readable_message() {
    let mut problems = Vec::new();
    for sample in samples() {
        let mut problem = |what: &str| problems.push(format!("{}: {what}", sample.path));
        let Some(message) = MessageParser::default().parse(&sample.raw) else {
            problem("cannot be parsed");
            continue;
        };
        if message.headers().date().is_none() {
            problem("has no date");
        }
        for part in message.root().parts() {
            if part.is_text() && part.text().is_some_and(|text| text.contains('\u{fffd}')) {
                problem("has text that does not fit its character set");
            }
        }
        let headers = parse_headers(&sample.raw);
        if headers.from.len() != 1 || headers.to.is_empty() {
            problem("has no sender or recipient");
        }
        if headers.message_id.is_none() {
            problem("has no Message-ID");
        }
        match headers.subject {
            Some(subject) if !subject.contains('\u{fffd}') => {}
            _ => problem("has no readable subject"),
        }
        let content = parse_content(&sample.raw);
        if content.text.trim().is_empty() && content.html.is_none() {
            problem("has no content");
        }
    }
    assert_none(&problems);
}

/// Git must not convert the files, and editors like to.
#[test]
fn lines_end_as_in_a_real_message() {
    let mut problems = Vec::new();
    for sample in samples() {
        let lines: Vec<_> = sample.raw.split(|&byte| byte == b'\n').collect();
        let (last, lines) = lines.split_last().unwrap();
        let ends_with_cr = |line: &&[u8]| line.ends_with(b"\r");
        let breaks = lines.iter().filter(|line| ends_with_cr(line)).count();
        let returns = sample.raw.iter().filter(|&&byte| byte == b'\r').count();
        if !last.is_empty() || breaks != lines.len() || returns != lines.len() {
            problems.push(format!("{}: not every line ends with CRLF", sample.path));
        }
        if lines.iter().any(|line| line.len() > 999) {
            problems.push(format!("{}: a line is too long", sample.path));
        }
    }
    assert_none(&problems);
}

#[test]
fn no_sample_names_a_real_host() {
    let mut problems = Vec::new();
    for sample in samples() {
        let texts = sample.texts();
        let hosts: BTreeSet<_> = texts.iter().flat_map(|text| real_hosts(text)).collect();
        problems.extend(hosts.iter().map(|host| format!("{}: {host}", sample.path)));
    }
    assert_none(&problems);
}

/// Otherwise `holdout` would only show that the rules know the senders they were written with.
#[test]
fn senders_and_messages_are_not_repeated_in_the_other_set() {
    let mut sets: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    let mut ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for sample in samples() {
        let headers = parse_headers(&sample.raw);
        let address = headers.from[0].email.to_ascii_lowercase();
        let host = address.rsplit('@').next().unwrap();
        let labels: Vec<_> = host.rsplitn(3, '.').take(2).collect();
        let organization = format!("{}.{}", labels[1], labels[0]);
        sets.entry(organization).or_default().insert(sample.set);
        let id = headers.message_id.unwrap();
        ids.entry(id).or_default().push(sample.path);
    }
    let shared = sets.iter().filter(|(_, sets)| sets.len() > 1);
    let mut problems: Vec<_> = shared
        .map(|(sender, _)| format!("{sender} is in both sets"))
        .collect();
    let repeated = ids.values().filter(|paths| paths.len() > 1);
    problems.extend(repeated.map(|paths| format!("the same Message-ID: {}", paths.join(", "))));
    assert_none(&problems);
}

#[test]
fn real_hosts_are_found_wherever_they_are() {
    for (text, expected) in [
        ("see https://shop.colimail.net/a?b=c.", "shop.colimail.net"),
        ("write to sales@firma.gmbh now", "firma.gmbh"),
        ("请访问www.colimail.net。", "www.colimail.net"),
        ("https://colimail.net:8443/", "colimail.net"),
        ("//cdn.colimail.net/logo.png", "cdn.colimail.net"),
        ("https://localhost/", "localhost"),
        ("https://shop.example.com/", "shop.example.com"),
        ("https://notschema.org", "notschema.org"),
        ("Received: from [8.8.8.8]", "8.8.8.8"),
    ] {
        assert_eq!(real_hosts(text), [expected], "{text}");
    }
    let harmless = "https://a.example/x.html b@a.b.EXAMPLE http://schema.org/Order \
        http://www.w3.org/1999/xhtml invoice.pdf 13.04.2025 1.099 @media 192.0.2.1 10.1.4.7 \
        Ende.Anfang 你好https://a.example。 -//W3C//DTD";
    assert_eq!(real_hosts(harmless), [] as [String; 0]);
}

/// Finds the hosts and addresses in a text that could exist.
fn real_hosts(text: &str) -> Vec<String> {
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    let mut hosts = Vec::new();
    let mut end = 0;
    while let Some(start) = text[end..].find(is_part).map(|offset| end + offset) {
        let length = text[start..].find(|c| !is_part(c));
        end = length.map_or(text.len(), |length| start + length);
        let word = text[start..end].trim_matches(['.', '-']);
        let host = word.to_ascii_lowercase();

        let before = text[..start].trim_end_matches(['.', '-']);
        let (_, last_label) = host.rsplit_once('.').unwrap_or_default();
        let is_user = text[end..].starts_with('@');
        let is_host = !is_user
            && !host.is_empty()
            && (before.ends_with("://")
                || (before.ends_with("//") || before.ends_with('@')) && !last_label.is_empty()
                || TOP_LEVEL_DOMAINS.contains(&last_label));

        let is_real = match host.parse::<Ipv4Addr>() {
            Ok(address) => !address.is_documentation() && !address.is_private(),
            Err(_) => is_host && last_label != "example" && !ALLOWED_HOSTS.contains(&host.as_str()),
        };
        if is_real {
            hosts.push(host);
        }
    }
    hosts
}
