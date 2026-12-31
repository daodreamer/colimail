use std::{ops::Range, sync::LazyLock};

use aho_corasick::{AhoCorasick, MatchKind};

use super::{Clue, Evidence};
use crate::content::is_invisible;

const LISTS: [&str; 5] = [
    include_str!("common.txt"),
    include_str!("en.txt"),
    include_str!("de.txt"),
    include_str!("zh.txt"),
    include_str!("others.txt"),
];

/// Where the number has to start after a label such as "order number".
const REFERENCE_CHARS: usize = 24;
/// One or two prices are also in an ordinary message.
const MANY_PRICES: usize = 3;
/// How many phrases from `[harmless]` can end inside or right after another phrase.
const MAX_AROUND: usize = 8;

static WORDS: LazyLock<Words> = LazyLock::new(Words::load);

struct Words {
    phrases: AhoCorasick,
    /// In the order of the patterns in `phrases`.
    meanings: Vec<Meaning>,
}

struct Meaning {
    clue: Clue,
    phrase: &'static str,
    /// Whether it also matches inside a word.
    is_open_before: bool,
    is_open_after: bool,
}

impl Words {
    fn load() -> Self {
        let mut phrases = Vec::new();
        let mut meanings = Vec::new();
        for list in LISTS {
            let mut clue = None;
            for line in list.lines().map(str::trim) {
                let section = line
                    .strip_prefix('[')
                    .and_then(|line| line.strip_suffix(']'));
                if let Some(code) = section {
                    clue = Some(Clue::from_code(code).expect("a section has the code of a clue"));
                } else if !line.is_empty() && !line.starts_with("//") {
                    let clue = clue.expect("phrases are below a section");
                    let start = line.strip_prefix('*');
                    let phrase = start.unwrap_or(line);
                    let end = phrase.strip_suffix('*');
                    phrases.push(end.unwrap_or(phrase));
                    meanings.push(Meaning {
                        clue,
                        phrase: line,
                        is_open_before: start.is_some(),
                        is_open_after: end.is_some(),
                    });
                }
            }
        }
        let phrases = AhoCorasick::builder()
            .match_kind(MatchKind::Standard)
            .build(phrases)
            .expect("the lists are small");
        Self { phrases, meanings }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// The mailbox and the subdomain it is on.
    Sender,
    Subject,
    Body,
}

/// Reports what the phrases in a text are clues to, with the line of the list. The same one can be reported many times.
/// The last argument is where it is in the text, roughly.
/// Returns the length of the text without what cannot be seen.
pub(super) fn find_clues(
    text: &str,
    place: Place,
    mut found: impl FnMut(Clue, &'static str, usize),
) -> usize {
    let text = normalized(text);
    let mut prices = 0;
    let mut harmless = Vec::new();
    let mut hits = Vec::new();
    for hit in WORDS.phrases.find_overlapping_iter(&text) {
        let meaning = &WORDS.meanings[hit.pattern().as_usize()];
        let (before, phrase, after) = (
            &text[..hit.start()],
            &text[hit.start()..hit.end()],
            &text[hit.end()..],
        );
        let is_whole = (meaning.is_open_before || !continues_before(before, phrase))
            && (meaning.is_open_after || !continues_after(phrase, after));
        if !is_whole {
            continue;
        }
        if meaning.clue == Clue::Harmless {
            harmless.push(hit.start()..hit.end());
        }
        hits.push((hit.start()..hit.end(), meaning));
    }
    // Both are in the order of their ends, so those that ended before cannot matter again.
    let mut harmless = harmless.as_slice();
    for (span, meaning) in hits {
        while harmless.first().is_some_and(|range| range.end < span.end) {
            harmless = &harmless[1..];
        }
        let is_around = |range: &Range<usize>| range.start <= span.start && span.end <= range.end;
        let is_against = matches!(
            meaning.clue.evidence(),
            Evidence::Transaction | Evidence::Doubt
        );
        if is_against && harmless.iter().take(MAX_AROUND).any(is_around) {
            continue;
        }
        let after = &text[span.end..];
        match meaning.clue {
            clue if place == Place::Sender && clue.place() != Some(place) => {}
            Clue::Reference if !starts_with_number(after) => {}
            // `Code 20OFF` is not a number to sign in with.
            Clue::SmallPrint if meaning.phrase.ends_with('#') && after.starts_with(is_letter) => {}
            Clue::Price => prices += 1,
            clue if clue.place().is_some_and(|only| only != place) => {}
            clue => {
                found(clue, meaning.phrase, span.start);
                let is_offer = matches!(clue.evidence(), Evidence::Selling(2..));
                // News have a season in their subject too.
                if place == Place::Subject && is_offer && clue != Clue::Season {
                    found(Clue::SubjectOffer, meaning.phrase, span.start);
                }
            }
        }
    }
    if prices >= MANY_PRICES {
        found(Clue::Price, "", text.len());
    }
    text.len()
}

/// Where the text has a number like `482 913` in a line of its own. Most codes to sign in with look
/// like that, whatever the language.
pub(super) fn find_code(text: &str) -> Option<usize> {
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if is_code(line.trim()) {
            return Some(start);
        }
        start += line.len();
    }
    None
}

/// The same for a number at the start of a subject.
pub(super) fn starts_with_code(subject: &str) -> bool {
    let mut spaces = subject.match_indices(' ').map(|(space, _)| space);
    spaces.by_ref().take(2).any(|end| is_code(&subject[..end]))
}

fn is_code(text: &str) -> bool {
    // The longest are two groups of four digits.
    if text.len() > 9 {
        return false;
    }
    let groups: Vec<_> = text.split([' ', '-']).collect();
    let digits: usize = groups.iter().map(|group| group.len()).sum();
    let is_number = |group: &&str| group.len() >= 3 && group.bytes().all(|b| b.is_ascii_digit());
    let is_year =
        groups.len() == 1 && digits == 4 && (text.starts_with("19") || text.starts_with("20"));
    (4..=8).contains(&digits) && groups.iter().all(is_number) && !is_year
}

fn continues_before(before: &str, phrase: &str) -> bool {
    let Some(last) = before.chars().next_back() else {
        return false;
    };
    match phrase.chars().next() {
        // `10-20%` is not a discount of 20%.
        Some('-') => last == '#' || is_letter(last),
        Some(first) if first == '#' || is_letter(first) => is_letter(last),
        _ => false,
    }
}

fn continues_after(phrase: &str, after: &str) -> bool {
    phrase.chars().next_back().is_some_and(is_letter) && after.chars().next().is_some_and(is_letter)
}

/// Whether a number is among the first two words, as in `: SWF 4410` or ` is 10482`.
fn starts_with_number(text: &str) -> bool {
    let end = text
        .char_indices()
        .nth(REFERENCE_CHARS)
        .map_or(text.len(), |(end, _)| end);
    let mut words = text[..end]
        .split([' ', ':', '|', '(', ')'])
        .filter(|word| !word.is_empty());
    let mut has_number = |word: &str| {
        let latin = word.split(is_cjk).next();
        latin.is_some_and(|word| word.contains('#'))
    };
    words.by_ref().take(2).any(&mut has_number)
}

/// A letter of a script that puts spaces between words.
fn is_letter(c: char) -> bool {
    c.is_alphabetic() && !is_cjk(c)
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

fn is_currency(c: char) -> bool {
    matches!(c, '$' | '¢' | '£' | '¥' | '\u{20a0}'..='\u{20cf}')
}

/// Removes the differences that do not matter to the lists. `en.txt` describes the result.
fn normalized(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut last = ' ';
    // Whether the last sign belongs to the number before it, as in `5 €`, and whether the last number
    // has one before it.
    let mut is_sign_after = false;
    let mut is_sign_before = false;
    let mut has_space = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let c = match c {
            // The full-width forms of ASCII.
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            '\u{ffe5}' => '¥',
            '’' | '‘' | '`' | '´' => '\'',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            c => c,
        };
        if c.is_whitespace() || c == '#' {
            has_space = true;
            continue;
        }
        if is_invisible(c) {
            continue;
        }
        let c = if c.is_ascii_digit() {
            while let Some(&next) = chars.peek() {
                let is_part = next.is_ascii_digit()
                    || matches!(next, '\u{ff10}'..='\u{ff19}')
                    || matches!(next, '.' | ',' | '\'') && {
                        let mut ahead = chars.clone();
                        ahead.next();
                        ahead.peek().is_some_and(char::is_ascii_digit)
                    };
                if !is_part {
                    break;
                }
                chars.next();
            }
            '#'
        } else if is_currency(c) {
            '$'
        } else {
            c
        };
        let is_joined = is_cjk(c)
            || is_cjk(last)
            || last == '#' && (c == '%' || c == '$' && !is_sign_before)
            || last == '$' && c == '#' && !is_sign_after;
        if has_space && !is_joined && !result.is_empty() {
            result.push(' ');
        }
        has_space = false;
        (is_sign_before, is_sign_after) = (
            c == '#' && last == '$' && !is_sign_after,
            c == '$' && last == '#' && !is_sign_before,
        );
        last = c;
        result.extend(c.to_lowercase());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_normalized() {
        for (text, expected) in [
            ("  Use\r\n\tCODE  RIDGE30 ", "use code ridge#"),
            ("$139.00 $97.30", "$# $#"),
            ("799 € 599 €", "#$ #$"),
            ("€ 5 off, 1'099.00 CHF", "$# off, # chf"),
            ("–50 % \u{200b}bis 8.9.", "-#% bis #."),
            ("Don’t miss", "don't miss"),
            ("满 ３００ 减 50，全场５ 折", "满#减#,全场#折"),
            ("订单号：250418", "订单号:#"),
            ("Order #PG-7719", "order pg-#"),
            ("", ""),
        ] {
            assert_eq!(normalized(text), expected, "{text:?}");
        }
    }

    /// Otherwise they could never match.
    #[test]
    fn phrases_are_normalized() {
        for list in LISTS {
            for line in list
                .lines()
                .filter(|line| !line.starts_with('[') && !line.starts_with("//"))
            {
                let phrase = line.trim_matches('*').replace('#', "1");
                assert_eq!(normalized(&phrase), line.trim_matches('*'), "{line:?}");
            }
        }
    }

    fn clues(text: &str) -> Vec<&'static str> {
        let mut clues = Vec::new();
        find_clues(text, Place::Body, |clue, _, _| clues.push(clue.code()));
        clues.dedup();
        clues
    }

    #[test]
    fn a_reference_needs_a_number() {
        for text in [
            "Order number: 10482",
            "Your order number is OS-61822",
            "Tracking number SWF 4410 2298",
            "Bestellnummer: 30077",
            "订单号：WS-20250402",
            "快递单号 YQ7730",
        ] {
            assert!(clues(text).contains(&"reference"), "{text:?}");
        }
        for text in [
            "Have your order number at hand when you call us within 30 days",
            "请提供订单号，我们会在 3 天内回复",
            "Reorder number 5",
        ] {
            assert!(!clues(text).contains(&"reference"), "{text:?}");
        }
    }

    #[test]
    fn small_print_is_not_about_an_order() {
        assert_eq!(
            clues("wurde an deine E-Mail-Adresse versandt"),
            ["harmless"]
        );
        assert_eq!(clues("Die Hose ist versandt"), ["small-print"]);
        let clues_twice = clues("Rabatt auf deine Bestellung. Deine Bestellung kommt.");
        assert_eq!(clues_twice, ["discount", "harmless", "possible-record"]);
        assert!(!clues("Code 20OFF").contains(&"small-print"));
        assert!(clues("Code 482913").contains(&"small-print"));
    }

    #[test]
    fn codes_are_found_without_words() {
        assert!(starts_with_code("482 913 is yours"));
        assert!(starts_with_code("482913 is yours"));
        assert!(!starts_with_code("2025 in pictures"));
        assert!(!starts_with_code("Over 1000 shoes"));
        for text in ["Hallo,\r\n 482-913 \r\nbis bald", "4711"] {
            assert!(find_code(text).is_some(), "{text:?}");
        }
        assert_eq!(find_code("a\r\n482 913\r\n4711"), Some(3));
        for text in ["2025", "1.299", "96", "call 482 913 now", "- 1234", ""] {
            assert_eq!(find_code(text), None, "{text:?}");
        }
    }

    #[test]
    fn only_whole_words_count() {
        assert_eq!(clues("wholesale onions"), [] as [&str; 0]);
        assert_eq!(clues("growth of 10-20%"), [] as [&str; 0]);
        assert_eq!(clues("Newsletter-Rabatt"), ["discount"]);
        assert_eq!(clues("jetzt -20%"), ["discount"]);
        assert_eq!(clues("今年双十一见"), ["season"]);
        assert_eq!(clues("双11 来了"), ["season"]);
    }
}
