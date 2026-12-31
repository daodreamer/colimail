//! Tells advertising from what the recipient would miss: bills, deliveries, codes. When in doubt, a
//! message is not advertising.

mod markup;
mod text;

use std::collections::BTreeSet;

use mail_parser::{Headers, MessageParser, PartKind, html_to_text};

use markup::find_marks;
use text::{Place, find_clues, find_code, starts_with_code};

use crate::content::has_files;

/// Changes whenever the rules or the lists do, so that what was sorted before can be sorted again.
pub const SORTING_RULES: u32 = 1;

/// How much of the text and of its source is read. Advertising is never that long, because Gmail
/// cuts messages off after 102 KB.
const MAX_SOURCE: usize = 512 * 1024;
/// Newsletters with articles are longer than this, and most advertising is shorter.
const LONG_TEXT: usize = 2000;
/// Who sells something says so before this much other text. A message about an order begins with that,
/// and often ends with a coupon.
const BEGINNING: usize = 100;
/// With less text than this, the pictures are the message.
const SHORT_TEXT: usize = 100;

/// All headers that show whether a message was sent to many people: the two that every mailing list
/// can have, and those that services for campaigns add. Those that also mark single messages, such
/// as `X-SES-Outgoing`, are not here.
pub const BULK_HEADERS: &[&str] = &[
    "Precedence",
    "List-Unsubscribe",
    "Feedback-ID",
    "List-Id",
    "X-CSA-Complaints",
    "X-Campaign",
    "X-Campaign-Id",
    "X-CampaignID",
    "X-Mailing-Id",
    "X-MailingID",
    "X-MC-User",
    "X-SFMC-Stack",
    "X-Kmail-Account",
    "X-Kmail-Message",
    "X-Mailin-Campaign",
    "X-Mailjet-Campaign",
    "X-rpcampaign",
    "X-elqPod",
    "X-PVIQ",
    "X-ulpe",
];
const CAMPAIGN_HEADERS: &[&str] = BULK_HEADERS.split_at(2).1;

/// Points for clues to selling something, and for these together with the supporting ones.
const MIN_SELLING: u32 = 3;
const MIN_SCORE: u32 = 4;
/// So many different phrases and clues to selling make it the main topic of a longer text. An
/// advertisement among articles has fewer.
const MANY_PHRASES: usize = 6;
const MANY_CLUES: usize = 4;
/// What comes after so many phrases about selling is the small print. A message about an order says
/// that first.
const FIRST_PHRASES: usize = 3;
/// With so many points, one phrase that may be about a transaction does not matter.
const CLEAR_SELLING: u32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// About money, an order, a delivery, a booking or the safety of an account.
    Transaction,
    /// A campaign that wants to sell something.
    Promotion,
    /// Everything else, and whatever is not certain.
    Other,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transaction => "transaction",
            Self::Promotion => "promotion",
            Self::Other => "other",
        }
    }
}

/// The result of [`sort_message`]. It contains nothing of the message itself, and is safe to log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sorted {
    pub kind: Kind,
    /// Of [`Kind::Other`]: it may be a transaction, or not everything of it was read.
    pub is_doubtful: bool,
    /// Of [`Kind::Other`]: it begins with something to sell, but that is not enough to be certain. It is
    /// advertising if its sender is known for that. Never true if [`Self::is_doubtful`] is.
    pub is_offer: bool,
    /// Sent to many people, according to the headers.
    pub is_bulk: bool,
    /// What speaks for advertising. At least [`Sorted::PROMOTION_SCORE`] if it is, but the
    /// opposite is not true.
    pub score: u32,
    /// Everything that was found, whether or not it decided. Each clue is there once, in the order
    /// of [`Clue`].
    pub clues: Vec<Clue>,
}

impl Sorted {
    pub const PROMOTION_SCORE: u32 = MIN_SCORE;
}

macro_rules! clues {
    ($($(#[$doc:meta])* $name:ident, $code:literal, $evidence:expr;)*) => {
        /// Something in a message that says what kind it is.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Clue {
            $($(#[$doc])* $name,)*
        }

        impl Clue {
            const ALL: &[Self] = &[$(Self::$name,)*];

            pub fn code(self) -> &'static str {
                match self {
                    $(Self::$name => $code,)*
                }
            }

            fn evidence(self) -> Evidence {
                match self {
                    $(Self::$name => $evidence,)*
                }
            }
        }
    };
}

/// What a clue is worth.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Evidence {
    /// One is enough.
    Transaction,
    /// Not enough to be sure that it is a transaction, but enough to keep it out of advertising.
    Doubt,
    /// Points for wanting to sell something.
    Selling(u32),
    /// Points that only count if something is for sale. Other bulk mail has these too.
    Supporting(u32),
    Fact,
}

clues! {
    /// Data for programs: an order, an invoice, a delivery or a reservation.
    TransactionData, "transaction-data", Evidence::Transaction;
    SubjectOrder, "subject-order", Evidence::Transaction;
    SubjectPayment, "subject-payment", Evidence::Transaction;
    SubjectDelivery, "subject-delivery", Evidence::Transaction;
    SubjectBooking, "subject-booking", Evidence::Transaction;
    SubjectAccount, "subject-account", Evidence::Transaction;
    /// The number of an order, an invoice or a parcel, or a code, with a label.
    Reference, "reference", Evidence::Transaction;
    /// Says that something has been ordered, paid, sent or booked, or has to be paid.
    Record, "record", Evidence::Transaction;
    /// Mentions something that belongs to the recipient, such as a delivery or a bank account.
    PossibleRecord, "possible-record", Evidence::Doubt;
    /// Something that messages about a delivery or a payment say, but the small print of advertising
    /// as well.
    SmallPrint, "small-print", Evidence::Doubt;
    /// A number that stands alone, such as a code to sign in with.
    PossibleCode, "possible-code", Evidence::Doubt;

    /// The subject already has one of the clues to selling below.
    SubjectOffer, "subject-offer", Evidence::Selling(2);
    /// Data for programs: a discount.
    OfferData, "offer-data", Evidence::Selling(3);
    Discount, "discount", Evidence::Selling(2);
    /// A price that is crossed out.
    StruckPrice, "struck-price", Evidence::Selling(2);
    Coupon, "coupon", Evidence::Selling(2);
    /// Christmas, Black Friday and the like.
    Season, "season", Evidence::Selling(2);
    Offer, "offer", Evidence::Selling(2);
    /// Something was looked at or put in a shopping cart, but not ordered.
    Cart, "cart", Evidence::Selling(2);
    /// Asks to buy or book.
    Buy, "buy", Evidence::Selling(2);
    Urgency, "urgency", Evidence::Selling(1);
    /// Several prices.
    Price, "price", Evidence::Selling(1);

    /// It can be unsubscribed from with one click.
    OneClick, "one-click", Evidence::Supporting(1);
    CampaignLink, "campaign-link", Evidence::Supporting(1);
    /// The name of the mailbox says that it is for offers.
    OfferSender, "offer-sender", Evidence::Supporting(1);
    /// Pictures with links and almost no text.
    PicturesOnly, "pictures-only", Evidence::Supporting(1);

    /// The small print of advertising: a phrase inside of this is no reason for doubt.
    Harmless, "harmless", Evidence::Fact;
    Bulk, "bulk", Evidence::Fact;
    /// A service for campaigns has sent it, according to the headers.
    Campaign, "campaign", Evidence::Fact;
    /// Very much in the text is about selling something.
    ManyOffers, "many-offers", Evidence::Fact;
    /// A mailing list that its members write to.
    Discussion, "discussion", Evidence::Fact;
    LongText, "long-text", Evidence::Fact;
    /// It has a file, such as an invoice or an invitation. Advertising has none.
    File, "file", Evidence::Fact;
    /// Not everything was read.
    TooLong, "too-long", Evidence::Fact;
}

impl Clue {
    fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|clue| clue.code() == code)
    }

    /// The only place where phrases are a clue to this. `None` if it does not matter.
    fn place(self) -> Option<Place> {
        match self {
            Self::SubjectOrder
            | Self::SubjectPayment
            | Self::SubjectDelivery
            | Self::SubjectBooking
            | Self::SubjectAccount => Some(Place::Subject),
            Self::OfferSender => Some(Place::Sender),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Clues {
    found: BTreeSet<Clue>,
    /// The lines of the lists that were found, or nothing if a clue comes from something else.
    lines: BTreeSet<(Clue, &'static str)>,
    /// The lines that raise a doubt before anything is sold.
    early_doubts: BTreeSet<(Clue, &'static str)>,
    has_doubtful_subject: bool,
    /// It does not take long until something is sold.
    begins_with_offer: bool,
    /// The subject promises a discount. A voucher in the subject can be one that was bought.
    has_cheaper_subject: bool,
}

impl Clues {
    fn add(&mut self, clue: Clue) {
        self.found.insert(clue);
    }

    fn add_line(&mut self, clue: Clue, line: &'static str) {
        self.add(clue);
        self.lines.insert((clue, line));
    }

    fn has(&self, clue: Clue) -> bool {
        self.found.contains(&clue)
    }

    fn iter(&self) -> impl Iterator<Item = Clue> {
        self.found.iter().copied()
    }

    fn has_evidence(&self, evidence: Evidence) -> bool {
        self.iter().any(|clue| clue.evidence() == evidence)
    }

    fn is_bulk(&self) -> bool {
        self.has(Clue::Bulk) || self.has(Clue::Campaign)
    }

    fn kind(&self) -> Kind {
        if self.has_evidence(Evidence::Transaction) {
            Kind::Transaction
        } else if self.is_bulk() && !self.is_doubtful() && self.is_advertising() {
            Kind::Promotion
        } else {
            Kind::Other
        }
    }

    /// Whether it may be a transaction. The small print of advertising often says something that
    /// sounds like one.
    fn is_doubtful(&self) -> bool {
        if self.has(Clue::File) {
            return true;
        }
        if !self.has_evidence(Evidence::Doubt) {
            return false;
        }
        let is_record = |(clue, _): &&(Clue, &str)| *clue == Clue::PossibleRecord;
        let is_clear = self.has_cheaper_subject && self.selling() >= CLEAR_SELLING;
        self.has_doubtful_subject
            || self.lines.iter().filter(is_record).count() > 1
            || match self.early_doubts.len() {
                0 => !is_clear && !self.has(Clue::ManyOffers),
                1 => !is_clear,
                _ => true,
            }
    }

    /// Whether it would be a promotion if it is bulk mail and nothing looks like a transaction.
    fn is_advertising(&self) -> bool {
        !self.has(Clue::Discussion)
            && !self.has(Clue::TooLong)
            && self.is_selling()
            && self.score() >= MIN_SCORE
    }

    /// Whether it seems to be advertising, although too little is known to be certain.
    fn is_offer(&self) -> bool {
        !self.has(Clue::Discussion)
            && !self.has(Clue::TooLong)
            && !self.is_doubtful()
            && if self.is_bulk() {
                self.begins_with_offer
            } else {
                // Most messages about orders have no header of bulk mail either.
                self.is_advertising()
            }
    }

    /// News also write about discounts and prices, and carry an advertisement among the articles.
    fn is_selling(&self) -> bool {
        let has_any = |clues: &[Clue]| clues.iter().any(|&clue| self.has(clue));
        // Below a message about an order, there can be other goods with their prices.
        let is_main_topic = has_any(&[Clue::SubjectOffer, Clue::OfferData, Clue::ManyOffers])
            || self.begins_with_offer && self.has(Clue::StruckPrice);
        let asks_to_buy = has_any(&[Clue::Buy, Clue::Coupon, Clue::Cart]);
        if self.has(Clue::LongText) {
            is_main_topic && self.selling() >= MIN_SCORE
        } else {
            (is_main_topic || asks_to_buy && self.begins_with_offer)
                && self.selling() >= MIN_SELLING
        }
    }

    fn selling(&self) -> u32 {
        let points = self.iter().map(|clue| match clue.evidence() {
            Evidence::Selling(points) => points,
            _ => 0,
        });
        points.sum()
    }

    fn has_many_offers(&self) -> bool {
        let lines = || {
            self.lines.iter().filter(|(clue, _)| {
                // The same line is already there without the subject.
                *clue != Clue::SubjectOffer && matches!(clue.evidence(), Evidence::Selling(_))
            })
        };
        let clues: BTreeSet<_> = lines().map(|(clue, _)| clue).collect();
        lines().count() >= MANY_PHRASES && clues.len() >= MANY_CLUES
    }

    fn sorted(&self) -> Sorted {
        let kind = self.kind();
        Sorted {
            kind,
            is_doubtful: kind == Kind::Other && (self.is_doubtful() || self.has(Clue::TooLong)),
            is_offer: kind == Kind::Other && self.is_offer(),
            is_bulk: self.is_bulk(),
            score: self.score(),
            clues: self.iter().collect(),
        }
    }

    fn score(&self) -> u32 {
        let points = self.iter().map(|clue| match clue.evidence() {
            Evidence::Selling(points) | Evidence::Supporting(points) => points,
            Evidence::Transaction | Evidence::Doubt | Evidence::Fact => 0,
        });
        points.sum()
    }
}

/// Why a message was sorted as it was, to work on the rules. Like [`Sorted`], this has nothing of the
/// message itself.
#[derive(Clone, Debug)]
pub struct Examined {
    pub sorted: Sorted,
    /// Whether it would be a promotion if it is bulk mail and nothing looks like a transaction.
    pub is_advertising: bool,
    /// The lines of the lists that speak for a transaction. They are empty for what is found
    /// without a list.
    pub against: BTreeSet<(Clue, &'static str)>,
    /// The other lines that were found.
    pub others: BTreeSet<(Clue, &'static str)>,
}

/// Decides what kind of message this is from its content alone. This never fails: what cannot be
/// understood is [`Kind::Other`].
pub fn sort_message(raw: &[u8]) -> Sorted {
    find(raw).sorted()
}

pub fn examine_message(raw: &[u8]) -> Examined {
    let clues = find(raw);
    let is_against =
        |clue: Clue| matches!(clue.evidence(), Evidence::Transaction | Evidence::Doubt);
    let (against, others) = clues.lines.iter().partition(|(clue, _)| is_against(*clue));
    Examined {
        sorted: clues.sorted(),
        is_advertising: clues.is_advertising(),
        against,
        others,
    }
}

fn find(raw: &[u8]) -> Clues {
    let mut clues = Clues::default();
    if let Some(message) = MessageParser::default().parse(raw) {
        read_headers(message.headers(), &mut clues);
        if has_files(&message) {
            clues.add(Clue::File);
        }

        let mut left = MAX_SOURCE;
        let mut html = String::new();
        let mut text = String::new();
        let is_read =
            |part: &mail_parser::MessagePart<'_>, target: &mut String, left: &mut usize| {
                let Some(part) = part.text_prefix_bytes(*left + 1) else {
                    return true;
                };
                let end = part.floor_char_boundary(*left);
                target.push_str(&part[..end]);
                target.push('\n');
                *left -= end;
                end == part.len()
            };
        // Otherwise the text is another version of the same.
        let mut is_text_shown = false;
        for part in message.root().parts() {
            is_text_shown |= matches!(part.kind(), PartKind::Text) && part.in_html_body();
            let target = match part.kind() {
                PartKind::Html if part.in_html_body() => &mut html,
                PartKind::Text if part.in_html_body() || part.in_text_body() => &mut text,
                _ => continue,
            };
            if !is_read(&part, target, &mut left) {
                clues.add(Clue::TooLong);
                break;
            }
        }
        read_body(&html, &text, is_text_shown, &mut clues);
    }
    clues
}

/// Whether a message was sent to many people. Only [`BULK_HEADERS`] matter.
pub(crate) fn is_bulk(headers: Headers<'_>) -> bool {
    let mut clues = Clues::default();
    find_bulk(headers, &mut clues);
    clues.is_bulk()
}

fn find_bulk(headers: Headers<'_>, clues: &mut Clues) {
    let is_list = headers.all("Precedence").any(|header| {
        let value = header.raw_value().trim_ascii();
        value.eq_ignore_ascii_case(b"bulk") || value.eq_ignore_ascii_case(b"list")
    });
    if is_list || headers.contains("List-Unsubscribe") {
        clues.add(Clue::Bulk);
    }
    if CAMPAIGN_HEADERS.iter().any(|name| headers.contains(*name)) {
        clues.add(Clue::Campaign);
    }
}

fn read_headers(headers: Headers<'_>, clues: &mut Clues) {
    find_bulk(headers, clues);
    if headers.contains("List-Unsubscribe-Post") {
        clues.add(Clue::OneClick);
    }
    // `NO` means that only the owner writes to it.
    let is_open = |value: &[u8]| !value.trim_ascii().eq_ignore_ascii_case(b"no");
    if headers
        .all("List-Post")
        .any(|header| is_open(header.raw_value()))
    {
        clues.add(Clue::Discussion);
    }

    if let Some(subject) = headers.subject() {
        let subject = &subject[..subject.floor_char_boundary(LONG_TEXT)];
        find_clues(subject, Place::Subject, |clue, line, _| {
            clues.add_line(clue, line)
        });
        if starts_with_code(subject) {
            clues.add_line(Clue::PossibleCode, "");
        }
        clues.has_cheaper_subject = clues.has(Clue::Discount);
        clues.has_doubtful_subject = clues.has_evidence(Evidence::Doubt);
    }
    let sender = headers.from().and_then(|from| from.first()?.address());
    if let Some((mailbox, host)) = sender.and_then(|address| address.rsplit_once('@')) {
        // The rest is the name of the organization.
        let subdomain = match host.split('.').count() {
            3.. => host.split('.').next().unwrap_or_default(),
            _ => "",
        };
        let sender = format!("{mailbox} {subdomain}");
        find_clues(&sender, Place::Sender, |clue, line, _| {
            clues.add_line(clue, line)
        });
    }
}

fn read_body(html: &str, text: &str, is_text_shown: bool, clues: &mut Clues) {
    let visible = html_to_text(html);
    let mut length = 0;
    let (mut begins_with_offer, mut begins_with_other) = (false, false);
    // Each can say what the other one does not.
    for text in [&visible, text] {
        let mut selling = BTreeSet::new();
        let mut offer: Option<usize> = None;
        let text_length = find_clues(text, Place::Body, |clue, line, at| {
            clues.add_line(clue, line);
            match clue.evidence() {
                Evidence::Selling(_) => {
                    selling.insert(line);
                    // Prices only count together, so they have no place.
                    // One word about time is not an offer.
                    if clue != Clue::Price && clue != Clue::Urgency {
                        offer = offer.or(Some(at));
                    }
                }
                Evidence::Doubt if selling.len() < FIRST_PHRASES => {
                    clues.early_doubts.insert((clue, line));
                }
                _ => {}
            }
        });
        length = length.max(text_length);
        begins_with_offer |= offer.is_some_and(|at| at < BEGINNING);
        begins_with_other |= offer.is_none() && text_length >= BEGINNING;
        if let Some(code) = find_code(text) {
            clues.add_line(Clue::PossibleCode, "");
            selling.clear();
            find_clues(&text[..code], Place::Body, |clue, line, _| {
                if matches!(clue.evidence(), Evidence::Selling(_)) {
                    selling.insert(line);
                }
            });
            if selling.len() < FIRST_PHRASES {
                clues.early_doubts.insert((Clue::PossibleCode, ""));
            }
        }
    }
    clues.begins_with_offer = begins_with_offer && !(is_text_shown && begins_with_other);
    if clues.has_many_offers() {
        clues.add(Clue::ManyOffers);
    }
    if length > LONG_TEXT {
        clues.add(Clue::LongText);
    }
    find_marks(text, |clue| clues.add(clue));
    let markup = find_marks(html, |clue| clues.add(clue));
    if markup.has_pictures && markup.has_links && length < SHORT_TEXT {
        clues.add(Clue::PicturesOnly);
    }
}
