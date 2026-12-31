use std::sync::LazyLock;

use aho_corasick::AhoCorasick;

use super::Clue;

/// Longer than any name of a type or an old price with the tags around it.
const LOOK_AHEAD: usize = 300;

const TYPE_NAMES: [&str; 2] = ["itemtype", "\"@type\""];
const STRUCK: [&str; 7] = [
    "<s>",
    "<s ",
    "<del>",
    "<del ",
    "<strike>",
    "<strike ",
    "line-through",
];
/// The parameters that services for campaigns add to links.
const CAMPAIGN: [&str; 14] = [
    "utm_source=",
    "utm_medium=",
    "utm_campaign=",
    "mc_cid=",
    "mc_eid=",
    "wt_mc=",
    "wt.mc_id=",
    "_hsenc=",
    "mkt_tok=",
    "cm_mmc=",
    "trk_contact=",
    "vero_id=",
    "elqtrackid=",
    "_ke=",
];
const PICTURE: [&str; 1] = ["<img"];
const LINK: [&str; 1] = ["href"];

const GROUPS: [(Mark, &[&str]); 5] = [
    (Mark::TypeName, &TYPE_NAMES),
    (Mark::Struck, &STRUCK),
    (Mark::Campaign, &CAMPAIGN),
    (Mark::Picture, &PICTURE),
    (Mark::Link, &LINK),
];

#[derive(Clone, Copy)]
enum Mark {
    TypeName,
    Struck,
    Campaign,
    Picture,
    Link,
}

static MARKS: LazyLock<(AhoCorasick, Vec<Mark>)> = LazyLock::new(|| {
    let all = || {
        GROUPS
            .iter()
            .flat_map(|(mark, words)| words.iter().map(move |word| (*mark, word)))
    };
    let words = AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .build(all().map(|(_, word)| word))
        .expect("the lists are small");
    (words, all().map(|(mark, _)| mark).collect())
});

/// What the source of a text or an HTML part has besides its words.
#[derive(Default)]
pub(super) struct Markup {
    pub has_pictures: bool,
    pub has_links: bool,
}

/// Nothing is run or resolved: the source is only searched, also inside of scripts, where the data
/// about orders is.
pub(super) fn find_marks(source: &str, mut found: impl FnMut(Clue)) -> Markup {
    let (words, marks) = &*MARKS;
    let mut markup = Markup::default();
    for hit in words.find_iter(source) {
        let end = source.floor_char_boundary(hit.end() + LOOK_AHEAD);
        let after = &source[hit.end()..end];
        match marks[hit.pattern().as_usize()] {
            Mark::TypeName => {
                if let Some(clue) = clue_of_type(after) {
                    found(clue);
                }
            }
            Mark::Struck => {
                let is_tag_closed = source[..hit.end()].ends_with('>');
                if is_old_price(after, is_tag_closed) {
                    found(Clue::StruckPrice);
                }
            }
            Mark::Campaign => found(Clue::CampaignLink),
            Mark::Picture => markup.has_pictures = true,
            Mark::Link => markup.has_links = true,
        }
    }
    markup
}

/// The names are from schema.org.
fn clue_of_type(after: &str) -> Option<Clue> {
    let value = after.trim_start_matches(|c: char| {
        c.is_ascii_whitespace() || matches!(c, ':' | '=' | '[' | '"' | '\'')
    });
    let is_end = |c: char| c.is_ascii_whitespace() || matches!(c, '"' | '\'' | '>' | ',' | ']');
    let name = value.split(is_end).next()?.rsplit(['/', '#', ':']).next()?;
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "order" | "invoice" | "parceldelivery" => Some(Clue::TransactionData),
        name if name.ends_with("reservation") => Some(Clue::TransactionData),
        "discountoffer" | "promotioncard" => Some(Clue::OfferData),
        _ => None,
    }
}

/// Whether the text that is struck through is a price. Reviews of code and documents have such text
/// too.
fn is_old_price(after: &str, is_tag_closed: bool) -> bool {
    let mut rest = after;
    if !is_tag_closed {
        let Some((tag, inside)) = rest.split_once('>') else {
            return false;
        };
        // A rule of a style sheet.
        if tag.contains(['{', '}']) {
            return false;
        }
        rest = inside;
    }
    // The price can be in tags of its own.
    for _ in 0..4 {
        let Some((text, tag)) = rest.split_once('<') else {
            return false;
        };
        if !text.trim().is_empty() {
            return is_price(text);
        }
        match tag.split_once('>') {
            Some((tag, inside)) if !tag.starts_with('/') => rest = inside,
            _ => return false,
        }
    }
    false
}

fn is_price(text: &str) -> bool {
    let mut letters = 0;
    let mut has_digit = false;
    let mut is_entity = false;
    for c in text.chars() {
        match c {
            '&' => is_entity = true,
            ';' if is_entity => is_entity = false,
            _ if is_entity => {}
            c if c.is_ascii_digit() => has_digit = true,
            c if c.is_alphabetic() => letters += 1,
            _ => {}
        }
    }
    has_digit && letters <= 4
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clues(source: &str) -> Vec<&'static str> {
        let mut clues = Vec::new();
        find_marks(source, |clue| clues.push(clue.code()));
        clues
    }

    #[test]
    fn data_about_orders_is_found() {
        for source in [
            r#"<script type="application/ld+json">{"@type":"Order"}</script>"#,
            r#"{"@context": "http://schema.org", "@type" : "http:\/\/schema.org\/Invoice"}"#,
            r#"[{"@type":["FlightReservation"]"#,
            r#"<div itemscope itemtype="http://schema.org/ParcelDelivery">"#,
            "<div itemtype=https://schema.org/LodgingReservation>",
        ] {
            assert_eq!(clues(source), ["transaction-data"], "{source}");
        }
        assert_eq!(clues(r#"{"@type":"DiscountOffer"}"#), ["offer-data"]);
        for source in [
            r#""@type":"EmailMessage""#,
            r#""@type""#,
            r#""@type":""#,
            "itemtype=",
            "itemtype",
        ] {
            assert_eq!(clues(source), [] as [&str; 0], "{source}");
        }
    }

    #[test]
    fn old_prices_are_found() {
        for source in [
            "<s>799 €</s>",
            "<DEL>$28.00</DEL>",
            r#"<span style="text-decoration: line-through; color: gray">&yen;98</span>"#,
            r#"<s style="color:gray"><span><b>was $35</b></span></s>"#,
        ] {
            assert_eq!(clues(source), ["struck-price"], "{source}");
        }
        for source in [
            "<s>let count = 5;</s>",
            "<s></s> 5 €",
            "<s>",
            "<s ",
            "<style>.old{text-decoration:line-through}</style><p>5 €</p>",
            "<strong>5 €</strong>",
        ] {
            assert_eq!(clues(source), [] as [&str; 0], "{source}");
        }
    }
}
