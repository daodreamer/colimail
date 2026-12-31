//! Tells advertising from what the recipient would miss: bills, deliveries, codes. When in doubt, a
//! message is not advertising.

mod markup;
mod text;

use mail_parser::{Headers, MessageParser, PartKind, html_to_text};

use markup::find_marks;
use text::{Place, find_clues, has_code, starts_with_code};

/// Changes whenever the rules or the lists do, so that what was sorted before can be sorted again.
pub const SORTING_RULES: u32 = 1;

/// How much of the text and of its source is read. Advertising is never that long, because Gmail
/// cuts messages off after 102 KB.
const MAX_SOURCE: usize = 512 * 1024;
/// Newsletters with articles are longer than this, and most advertising is shorter.
const LONG_TEXT: usize = 2000;
/// With less text than this, the pictures are the message.
const SHORT_TEXT: usize = 100;

/// Points for clues to selling something, and for these together with the supporting ones.
const MIN_SELLING: u32 = 3;
const MIN_SCORE: u32 = 4;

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

    Bulk, "bulk", Evidence::Fact;
    /// A mailing list that its members write to.
    Discussion, "discussion", Evidence::Fact;
    LongText, "long-text", Evidence::Fact;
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
struct Clues([bool; Clue::ALL.len()]);

impl Clues {
    fn add(&mut self, clue: Clue) {
        self.0[clue as usize] = true;
    }

    fn has(&self, clue: Clue) -> bool {
        self.0[clue as usize]
    }

    fn iter(&self) -> impl Iterator<Item = Clue> {
        Clue::ALL.iter().copied().filter(|&clue| self.has(clue))
    }

    fn kind(&self) -> Kind {
        let has_evidence = |evidence| self.iter().any(|clue| clue.evidence() == evidence);
        if has_evidence(Evidence::Transaction) {
            Kind::Transaction
        } else if self.has(Clue::Bulk)
            && !has_evidence(Evidence::Doubt)
            && !self.has(Clue::Discussion)
            && !self.has(Clue::TooLong)
            && self.is_selling()
            && self.score() >= MIN_SCORE
        {
            Kind::Promotion
        } else {
            Kind::Other
        }
    }

    /// News also write about discounts and prices, and carry an advertisement among the articles.
    fn is_selling(&self) -> bool {
        let selling: u32 = self
            .iter()
            .map(|clue| match clue.evidence() {
                Evidence::Selling(points) => points,
                _ => 0,
            })
            .sum();
        let has_any = |clues: &[Clue]| clues.iter().any(|&clue| self.has(clue));
        let is_main_topic = has_any(&[Clue::SubjectOffer, Clue::StruckPrice, Clue::OfferData]);
        let asks_to_buy = has_any(&[Clue::Buy, Clue::Coupon, Clue::Cart]);
        if self.has(Clue::LongText) {
            is_main_topic && selling >= MIN_SCORE
        } else {
            (is_main_topic || asks_to_buy) && selling >= MIN_SELLING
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

/// Decides what kind of message this is from its content alone. This never fails: what cannot be
/// understood is [`Kind::Other`].
pub fn sort_message(raw: &[u8]) -> Sorted {
    let mut clues = Clues::default();
    if let Some(message) = MessageParser::default().parse(raw) {
        read_headers(message.headers(), &mut clues);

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
        for part in message.root().parts() {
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
        read_body(&html, &text, &mut clues);
    }
    Sorted {
        kind: clues.kind(),
        is_bulk: clues.has(Clue::Bulk),
        score: clues.score(),
        clues: clues.iter().collect(),
    }
}

fn read_headers(headers: Headers<'_>, clues: &mut Clues) {
    let is_list = headers.all("Precedence").any(|header| {
        let value = header.raw_value().trim_ascii();
        value.eq_ignore_ascii_case(b"bulk") || value.eq_ignore_ascii_case(b"list")
    });
    if is_list || headers.contains("List-Unsubscribe") {
        clues.add(Clue::Bulk);
    }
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
        find_clues(subject, Place::Subject, |clue| clues.add(clue));
        if starts_with_code(subject) {
            clues.add(Clue::PossibleCode);
        }
    }
    let sender = headers.from().and_then(|from| from.first()?.address());
    if let Some((mailbox, host)) = sender.and_then(|address| address.rsplit_once('@')) {
        // The rest is the name of the organization.
        let subdomain = match host.split('.').count() {
            3.. => host.split('.').next().unwrap_or_default(),
            _ => "",
        };
        let sender = format!("{mailbox} {subdomain}");
        find_clues(&sender, Place::Sender, |clue| clues.add(clue));
    }
}

fn read_body(html: &str, text: &str, clues: &mut Clues) {
    let visible = html_to_text(html);
    let mut length = 0;
    // Each can say what the other one does not.
    for text in [&visible, text] {
        length = length.max(find_clues(text, Place::Body, |clue| clues.add(clue)));
        if has_code(text) {
            clues.add(Clue::PossibleCode);
        }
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
