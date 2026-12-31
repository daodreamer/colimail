//! Judges the downloaded messages in the inboxes, and lists the results in a page for the owner of the
//! mail. The page is the only place where anything of a message goes. Everything else has numbers and
//! fixed words only.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt::{self, Write as _},
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

use chrono::{DateTime, Local};
use mail_engine::{Store, api::Person};
use mail_render::{Clue, Examined, Kind, Sorted, examine_message};
use mail_store::{Error, Result, Transaction, folders::FolderRole};

use crate::sort_details::{Following, Judged, Learning, Reasons, treated_messages};

/// In the data directory, so that it goes away together with the data.
const FILE: &str = "sort-report.html";

/// Contains nothing of any message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub in_inboxes: usize,
    pub not_downloaded: usize,
    /// The file is gone or damaged.
    pub unreadable: usize,
    /// The rules failed.
    pub failed: usize,
    pub judged: usize,
    pub bulk: usize,
    /// Bulk mail in [`Group::Almost`] that might be about a bill or an order.
    pub doubtful: usize,
    /// Changes since the page that this one is compared with.
    pub joined: usize,
    pub left: usize,
    groups: BTreeMap<Group, usize>,
    clues: BTreeMap<Clue, [usize; 3]>,
}

/// The parts of the page, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Promotion,
    /// Enough speaks for advertising, but something else keeps it out.
    Almost,
    /// The same, because it looks like a bill or an order.
    TransactionWithOffer,
    OtherBulk,
    /// The last two are only counted.
    Transaction,
    Other,
}

impl Group {
    pub const ALL: [Self; 6] = [
        Self::Promotion,
        Self::Almost,
        Self::TransactionWithOffer,
        Self::OtherBulk,
        Self::Transaction,
        Self::Other,
    ];

    fn of(sorted: &Sorted) -> Self {
        let has_points = sorted.score >= Sorted::PROMOTION_SCORE;
        match sorted.kind {
            Kind::Promotion => Self::Promotion,
            Kind::Transaction if has_points && sorted.is_bulk => Self::TransactionWithOffer,
            Kind::Transaction => Self::Transaction,
            Kind::Other if has_points => Self::Almost,
            Kind::Other if sorted.is_bulk => Self::OtherBulk,
            Kind::Other => Self::Other,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Promotion => "promotion",
            Self::Almost => "other, almost promotion",
            Self::TransactionWithOffer => "transaction, with an offer in bulk mail",
            Self::OtherBulk => "other, bulk mail",
            Self::Transaction => "transaction, the rest",
            Self::Other => "other, the rest",
        }
    }

    /// The title and what it means.
    fn heading(self) -> (&'static str, &'static str) {
        match self {
            Self::Promotion => (
                "推广",
                "以后会从收件箱移到“推广”栏目。请逐封看：里面不应该有账单、付款、物流、预订或验证码。",
            ),
            Self::Almost => (
                "差一点就是推广",
                "很像广告，但因为别的原因留在收件箱。原因写在依据里。这里最可能有漏掉的广告。",
            ),
            Self::TransactionWithOffer => (
                "判成交易，但也像广告",
                "看起来和订单、付款或账户有关，所以留在收件箱，不过里面也有推销的内容。",
            ),
            Self::OtherBulk => (
                "其他群发邮件",
                "是群发的，但推销的证据不够，所以留在收件箱。通知、周报和订阅的文章都在这里，也会有漏掉的广告。",
            ),
            Self::Transaction | Self::Other => ("", ""),
        }
    }

    fn is_listed(self) -> bool {
        !matches!(self, Self::Transaction | Self::Other)
    }
}

impl Summary {
    pub fn count(&self, group: Group) -> usize {
        self.groups.get(&group).copied().unwrap_or_default()
    }

    fn add(&mut self, sorted: &Sorted) {
        self.judged += 1;
        self.bulk += usize::from(sorted.is_bulk);
        let group = Group::of(sorted);
        *self.groups.entry(group).or_default() += 1;
        let has_doubt = [Clue::PossibleRecord, Clue::SmallPrint, Clue::PossibleCode]
            .iter()
            .any(|clue| sorted.clues.contains(clue));
        self.doubtful += usize::from(group == Group::Almost && sorted.is_bulk && has_doubt);
        for &clue in &sorted.clues {
            self.clues.entry(clue).or_default()[sorted.kind as usize] += 1;
        }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Messages in the inboxes: {}", self.in_inboxes)?;
        writeln!(f, "Not judged, not downloaded: {}", self.not_downloaded)?;
        writeln!(f, "Not judged, unreadable file: {}", self.unreadable)?;
        writeln!(f, "Not judged, the rules failed: {}", self.failed)?;
        writeln!(
            f,
            "Judged: {}, of which bulk mail: {}",
            self.judged, self.bulk
        )?;
        for group in Group::ALL {
            writeln!(f, "  {}: {}", group.name(), self.count(group))?;
        }
        writeln!(
            f,
            "Almost promotion, but maybe a transaction: {}",
            self.doubtful
        )?;
        writeln!(
            f,
            "Since the earlier page: {} joined promotion, {} left it",
            self.joined, self.left
        )?;
        let [transaction, promotion, other] =
            [Kind::Transaction, Kind::Promotion, Kind::Other].map(Kind::as_str);
        write!(
            f,
            "{:<18}{transaction:>12}{promotion:>12}{other:>12}",
            "Clue"
        )?;
        for (clue, [transaction, promotion, other]) in &self.clues {
            let code = clue.code();
            write!(f, "\n{code:<18}{transaction:>12}{promotion:>12}{other:>12}")?;
        }
        Ok(())
    }
}

struct Message {
    /// The local ID, which is the same in every report about the same data.
    id: i64,
    received_at: i64,
    subject: Option<String>,
    from_json: Option<String>,
    blob_key: Option<String>,
}

struct Row {
    message: Message,
    sorted: Sorted,
    change: Option<Change>,
}

/// What is different from an earlier page.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Joined,
    Left,
}

/// What comes of a report besides the page. Nothing here has anything of a message.
#[derive(Debug)]
pub struct Report {
    pub summary: Summary,
    pub reasons: Reasons,
    pub learning: Learning,
    pub following: Following,
    pub page: PathBuf,
}

/// Only reads the messages, and writes the page. `earlier` is a page from before, to list first what
/// has changed.
pub async fn sort_report(
    store: Arc<Store>,
    data_dir: &Path,
    earlier: Option<&Path>,
) -> Result<Report> {
    report_with(store, data_dir, earlier, examine_message).await
}

async fn report_with(
    store: Arc<Store>,
    data_dir: &Path,
    earlier: Option<&Path>,
    examine: fn(&[u8]) -> Examined,
) -> Result<Report> {
    let (messages, treated) = store
        .read(|tx| Ok((inbox_messages(tx)?, treated_messages(tx)?)))
        .await?;
    let deleted: HashSet<_> = treated
        .iter()
        .filter(|message| message.is_deleted_unread && !message.is_in_inbox)
        .map(|message| message.id)
        .collect();
    let deleted = store.read(move |tx| messages_with(tx, &deleted)).await?;
    let earlier = earlier.map(Path::to_owned);
    let path = data_dir.join(FILE);
    let target = path.clone();
    let work = move || {
        let earlier = match earlier {
            Some(path) => Some(promotions_in(&fs::read_to_string(path)?)),
            None => None,
        };
        let mut summary = Summary {
            in_inboxes: messages.len(),
            ..Summary::default()
        };
        let mut reasons = Reasons::default();
        let mut judged = Judged::new();
        let mut rows = Vec::new();
        for (message, outcome) in judge(&store, messages, examine)? {
            let examined = match outcome {
                Outcome::Examined(examined) => *examined,
                Outcome::NotDownloaded => {
                    summary.not_downloaded += 1;
                    continue;
                }
                Outcome::Unreadable => {
                    summary.unreadable += 1;
                    continue;
                }
                Outcome::Failed => {
                    summary.failed += 1;
                    continue;
                }
            };
            let sorted = &examined.sorted;
            let is_promotion = sorted.kind == Kind::Promotion;
            let was_promotion = earlier.as_ref().map(|ids| ids.contains(&message.id));
            let change = match was_promotion {
                Some(false) if is_promotion => Some(Change::Joined),
                Some(true) if !is_promotion => Some(Change::Left),
                _ => None,
            };
            summary.joined += usize::from(change == Some(Change::Joined));
            summary.left += usize::from(change == Some(Change::Left));
            summary.add(sorted);
            reasons.add(Group::of(sorted), &examined);
            if change == Some(Change::Left) {
                reasons.left.push(examined.clone());
            }
            judged.insert(message.id, sorted.clone());
            if change.is_some() || Group::of(sorted).is_listed() {
                rows.push(Row {
                    message,
                    sorted: examined.sorted,
                    change,
                });
            }
        }
        for (message, outcome) in judge(&store, deleted, examine)? {
            if let Outcome::Examined(examined) = outcome {
                judged.insert(message.id, examined.sorted);
            }
        }
        let learning = Learning::new(&treated, &judged);
        let following = Following::new(&treated, &judged);
        // Written elsewhere first, so that nobody takes half a list for all of it.
        let temporary = target.with_extension("new");
        fs::write(&temporary, page(&summary, &rows, earlier.is_some()))?;
        fs::rename(&temporary, &target)?;
        Ok((summary, reasons, learning, following))
    };
    let result = tokio::task::spawn_blocking(work).await;
    // The error of the task would quote the panic.
    let (summary, reasons, learning, following) = result.unwrap_or(Err(Error::JobPanicked))?;
    Ok(Report {
        summary,
        reasons,
        learning,
        following,
        page: path,
    })
}

/// The numbers of the messages that a page lists as advertising. Text of a message cannot look like
/// this, because it is escaped.
fn promotions_in(page: &str) -> BTreeSet<i64> {
    let cell = format!("</td><td>{}</td><td>", kind_name(Kind::Promotion));
    let rows = page.lines().filter(|line| line.contains(&cell));
    rows.filter_map(|row| {
        let (id, _) = row.strip_prefix("<tr><td>")?.split_once('<')?;
        id.parse().ok()
    })
    .collect()
}

fn inbox_messages(tx: &Transaction<'_>) -> Result<Vec<Message>> {
    let mut statement = tx.prepare(
        "SELECT DISTINCT p.message_id FROM placements p JOIN folders f ON f.id = p.folder_id
         WHERE f.role = ?1",
    )?;
    let ids = statement.query_map([FolderRole::Inbox], |row| row.get(0))?;
    messages_with(tx, &ids.collect::<mail_store::rusqlite::Result<_>>()?)
}

/// From new to old.
fn messages_with(tx: &Transaction<'_>, ids: &HashSet<i64>) -> Result<Vec<Message>> {
    let mut statement = tx.prepare(
        "SELECT id, received_at, subject, from_json, blob_key FROM messages
         ORDER BY received_at DESC, id DESC",
    )?;
    let messages = statement.query_map([], |row| {
        Ok(Message {
            id: row.get(0)?,
            received_at: row.get(1)?,
            subject: row.get(2)?,
            from_json: row.get(3)?,
            blob_key: row.get(4)?,
        })
    })?;
    let mut messages = messages.collect::<mail_store::rusqlite::Result<Vec<_>>>()?;
    messages.retain(|message| ids.contains(&message.id));
    Ok(messages)
}

enum Outcome {
    Examined(Box<Examined>),
    NotDownloaded,
    Unreadable,
    Failed,
}

/// Keeps the order.
fn judge(
    store: &Store,
    messages: Vec<Message>,
    examine: fn(&[u8]) -> Examined,
) -> Result<Vec<(Message, Outcome)>> {
    let judge_one = |message: &Message| {
        let Some(key) = &message.blob_key else {
            return Ok(Outcome::NotDownloaded);
        };
        let raw = match store.blobs().read(key) {
            Ok(raw) => raw,
            Err(Error::BlobUnreadable) => return Ok(Outcome::Unreadable),
            Err(error) => return Err(error),
        };
        let examined = catch_unwind(AssertUnwindSafe(|| examine(&raw)));
        Ok(examined.map_or(Outcome::Failed, |examined| {
            Outcome::Examined(Box::new(examined))
        }))
    };
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let size = messages.len().div_ceil(threads).max(1);
    let outcomes = thread::scope(|scope| {
        let work = |part| scope.spawn(move || part_outcomes(part, judge_one));
        let threads: Vec<_> = messages.chunks(size).map(work).collect();
        let mut outcomes = Vec::with_capacity(messages.len());
        for thread in threads {
            outcomes.extend(thread.join().unwrap_or(Err(Error::JobPanicked))?);
        }
        Ok::<_, Error>(outcomes)
    })?;
    Ok(messages.into_iter().zip(outcomes).collect())
}

fn part_outcomes(
    messages: &[Message],
    judge_one: impl Fn(&Message) -> Result<Outcome>,
) -> Result<Vec<Outcome>> {
    messages.iter().map(judge_one).collect()
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Transaction => "交易",
        Kind::Promotion => "推广",
        Kind::Other => "其他",
    }
}

fn reason(clue: Clue) -> &'static str {
    match clue {
        Clue::TransactionData => "带有订单、发票、物流或预订的数据",
        Clue::SubjectOrder => "主题说的是订单",
        Clue::SubjectPayment => "主题说的是付款或账单",
        Clue::SubjectDelivery => "主题说的是发货或送达",
        Clue::SubjectBooking => "主题说的是预订",
        Clue::SubjectAccount => "主题说的是账户安全",
        Clue::Reference => "有订单号、发票号、运单号或验证码",
        Clue::Record => "说到已经下单、付款、发货、预订，或者要付款",
        Clue::PossibleRecord => "可能和你的订单、快递或账户有关",
        Clue::SmallPrint => "说到付款、寄送或登录，也可能只是广告的小字",
        Clue::PossibleCode => "可能有验证码",
        Clue::SubjectOffer => "主题就在推销",
        Clue::OfferData => "带有折扣的数据",
        Clue::Discount => "有折扣",
        Clue::StruckPrice => "有划掉的原价",
        Clue::Coupon => "有优惠码或优惠券",
        Clue::Season => "说到节日或促销季",
        Clue::Offer => "说到优惠",
        Clue::Cart => "提醒看过或放进购物车的东西",
        Clue::Buy => "请你购买或预订",
        Clue::Urgency => "催你抓紧时间",
        Clue::Price => "列出了几个价格",
        Clue::OneClick => "能一键退订",
        Clue::CampaignLink => "链接带有营销活动的标记",
        Clue::OfferSender => "发件地址是专门发优惠的",
        Clue::PicturesOnly => "几乎只有图片",
        Clue::Bulk => "是群发的",
        Clue::Harmless => "有广告常用的小字",
        Clue::Campaign => "是用群发营销邮件的服务发的",
        Clue::ManyOffers => "很多内容都在推销",
        Clue::Discussion => "是大家都能发言的邮件列表，不算推广",
        Clue::LongText => "文字很长，像文章或周报",
        Clue::File => "带有文件，不算推广",
        Clue::TooLong => "太长，没有读完，不算推广",
    }
}

fn reasons(sorted: &Sorted) -> String {
    let mut reasons: Vec<_> = sorted.clues.iter().map(|&clue| reason(clue)).collect();
    if Group::of(sorted) == Group::Almost {
        let known_reasons = [
            Clue::PossibleRecord,
            Clue::SmallPrint,
            Clue::PossibleCode,
            Clue::Discussion,
            Clue::TooLong,
        ];
        if !sorted.is_bulk {
            reasons.push("没有群发的标记，不算推广");
        } else if !known_reasons.iter().any(|clue| sorted.clues.contains(clue)) {
            reasons.push("推销得不够明显，不算推广");
        }
    }
    reasons.join("；")
}

/// Makes text of a message safe to show: it stays text, in one line, and cannot reorder what is next
/// to it.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for char in text.chars() {
        match char {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => {}
            char if char.is_control() => escaped.push(' '),
            char => escaped.push(char),
        }
    }
    escaped
}

fn sender(from_json: Option<&str>) -> String {
    let people = from_json.and_then(|json| serde_json::from_str::<Vec<Person>>(json).ok());
    match people.and_then(|people| people.into_iter().next()) {
        Some(Person {
            name: Some(name),
            email,
        }) if !name.trim().is_empty() => {
            format!(
                "<bdi>{}</bdi><br><small>{}</small>",
                escape(&name),
                escape(&email)
            )
        }
        Some(person) => format!("<bdi>{}</bdi>", escape(&person.email)),
        None => "（没有）".to_owned(),
    }
}

fn date(timestamp: i64) -> String {
    let time = DateTime::from_timestamp(timestamp, 0);
    time.map_or_else(String::new, |time| {
        time.with_timezone(&Local).format("%Y-%m-%d").to_string()
    })
}

const STYLE: &str = "
body { font: 15px/1.6 system-ui, 'Microsoft YaHei', sans-serif; max-width: 1200px; margin: 0 auto;
  padding: 24px; color: #222; background: #fff; }
h1 { font-size: 24px; } h2 { font-size: 19px; display: inline; }
.guide { background: #f3f6fa; border-radius: 8px; padding: 8px 24px; }
details { margin: 24px 0; } summary { cursor: pointer; padding: 6px 0; }
table { border-collapse: collapse; width: 100%; table-layout: fixed; }
th, td { text-align: left; vertical-align: top; padding: 6px 10px; border-bottom: 1px solid #ddd;
  overflow-wrap: anywhere; }
th { background: #f3f3f3; position: sticky; top: 0; }
th:nth-child(1) { width: 60px; } th:nth-child(2) { width: 90px; } th:nth-child(3) { width: 22%; }
th:nth-child(5) { width: 45px; } th:nth-child(6) { width: 32%; }
small, td:nth-child(6) { color: #555; font-size: 13px; }
";

const GUIDE: &str = "
<div class=\"guide\">
<p><b>请你看什么：</b>Colimail 以后会把广告从收件箱移到“推广”栏目。这份清单是它对你收件箱里已经下载的邮件的判断，请看它分得对不对。你的邮件没有被移动或修改。</p>
<ol>
<li><b>最重要的是“推广”这一组。</b>里面只要有一封账单、付款、物流、预订或验证码的邮件，或者别的你不想错过的邮件，就请告诉我。</li>
<li>再看“差一点就是推广”，然后点开后面两组，大致看看漏掉了多少广告。漏掉的会留在收件箱，不会误事。你觉得漏得太多，也请告诉我。</li>
</ol>
<p><b>怎么回答：</b>用自己的话说是哪一种邮件，例如“推广里有一封酒店的预订确认”，或者写编号，例如“推广里 1024 是账单”。编号不连续是正常的。都对的话，回答“推广里没有问题，漏掉的可以接受”。</p>
<p>这份清单只在这台电脑上，做它的 AI 没有看过里面的内容。请不要把整份清单或截图发到对话里。这里只按邮件的内容判断；以后你写过信的人发来的邮件总会留在收件箱，这一点还没有算进来。</p>
</div>
";

const NEW_GUIDE: &str = "
<div class=\"guide\">
<p><b>这是第二份清单。</b>你说上次的推广里没有分错的，但漏掉的广告太多，所以放宽了规则，对同一批邮件重新判断了一遍。你的邮件没有被移动或修改。</p>
<ol>
<li><b>请逐封看第一组“这次新进推广的”。</b>里面只要有一封账单、付款、物流、预订或验证码的邮件，或者别的你不想错过的邮件，就请告诉我。</li>
<li>如果有“这次退出推广的”，看看它们该不该留在推广里。</li>
<li>再大致看看“差一点就是推广”和后面收起的两组，漏掉的广告是不是还太多。漏掉的会留在收件箱，不会误事。</li>
</ol>
<p><b>怎么回答：</b>用自己的话说是哪一种邮件，例如“新进的里有一封酒店的预订确认”，或者写编号，例如“1024 是账单”“2048 是漏掉的广告”。编号和上次的一样，不连续是正常的。都对的话，回答“新进的没有问题，漏掉的可以接受”。</p>
<p>这份清单只在这台电脑上，做它的 AI 没有看过里面的内容。请不要把整份清单或截图发到对话里。这里只按邮件的内容判断；以后你写过信的人发来的邮件总会留在收件箱，你总是不看就删的发件人会被学进推广，这两点还没有算进来。</p>
</div>
";

/// What has changed since the last page comes first.
const CHANGES: [(Change, &str, &str); 2] = [
    (
        Change::Joined,
        "这次新进推广的",
        "规则放宽以后新认出来的广告。请逐封看这一组：里面不应该有账单、付款、物流、预订或验证码。",
    ),
    (
        Change::Left,
        "这次退出推广的",
        "上次在推广里，这次留在收件箱。",
    ),
];

fn page(summary: &Summary, rows: &[Row], is_compared: bool) -> String {
    let guide = if is_compared { NEW_GUIDE } else { GUIDE };
    let mut page = format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" \
         content=\"default-src 'none'; style-src 'unsafe-inline'\">\n\
         <title>推广邮件的判断结果</title>\n<style>{STYLE}</style>\n</head>\n<body>\n\
         <h1>推广邮件的判断结果</h1>\n{guide}"
    );
    let skipped = summary.in_inboxes - summary.judged;
    let _ = writeln!(
        page,
        "<p>收件箱里一共 {} 封，判断了 {} 封；另外 {skipped} 封没有判断，多半是因为正文还没有下载。</p>",
        summary.in_inboxes, summary.judged
    );
    if is_compared {
        for (change, title, meaning) in CHANGES {
            let rows = rows.iter().filter(|row| row.change == Some(change));
            section(&mut page, title, meaning, true, rows.collect());
        }
    }
    for group in Group::ALL.into_iter().filter(|group| group.is_listed()) {
        let (title, meaning) = group.heading();
        let is_open = match group {
            Group::Promotion => !is_compared,
            Group::Almost => true,
            _ => false,
        };
        let (title, meaning) = match group {
            Group::Promotion if is_compared => ("上次就在推广里的", "你已经看过，不用再看。"),
            _ => (title, meaning),
        };
        let rows = rows
            .iter()
            .filter(|row| row.change.is_none() && Group::of(&row.sorted) == group);
        section(&mut page, title, meaning, is_open, rows.collect());
    }
    let _ = write!(
        page,
        "<p>没有列出来的：交易 {} 封，不是群发的其他邮件 {} 封。它们都留在收件箱。</p>\n</body>\n</html>\n",
        summary.count(Group::Transaction),
        summary.count(Group::Other)
    );
    page
}

fn section(page: &mut String, title: &str, meaning: &str, is_open: bool, rows: Vec<&Row>) {
    let open = if is_open { " open" } else { "" };
    let _ = write!(
        page,
        "<details{open}>\n<summary><h2>{title}（{} 封）</h2></summary>\n<p>{meaning}</p>\n\
         <table>\n<thead><tr><th>编号</th><th>日期</th><th>发件人</th><th>主题</th>\
         <th>种类</th><th>依据</th></tr></thead>\n<tbody>\n",
        rows.len()
    );
    for Row {
        message, sorted, ..
    } in rows
    {
        let _ = writeln!(
            page,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td><bdi>{}</bdi></td><td>{}</td><td>{}</td></tr>",
            message.id,
            date(message.received_at),
            sender(message.from_json.as_deref()),
            message
                .subject
                .as_deref()
                .map_or_else(|| "（没有主题）".to_owned(), escape),
            kind_name(sorted.kind),
            reasons(sorted),
        );
    }
    page.push_str("</tbody>\n</table>\n</details>\n");
}

#[cfg(test)]
mod tests {
    use mail_engine::MemorySecretStore;
    use mail_store::{
        bodies::{self, NewBody},
        folders::{self, NewFolder},
        messages::{self, NewMessage},
    };
    use tempfile::TempDir;

    use super::*;

    const OFFER: &str = "Use code EXTRA20. Shop now. 20% off everything.";
    const BULK: &str = "List-Unsubscribe: <https://a.example>\r\n";

    struct Mail {
        dir: TempDir,
        store: Arc<Store>,
    }

    impl Mail {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
            let setup = |tx: &Transaction<'_>| {
                tx.execute_batch(
                    "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                         imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                     VALUES (1, 'a', 'other', 'password', 'h', 993, 'implicit', 'h', 465,
                         'implicit', 'active', 0)",
                )?;
                for (name, role) in [
                    ("INBOX", Some(FolderRole::Inbox)),
                    ("Trash", Some(FolderRole::Trash)),
                    ("Other", None),
                ] {
                    let folder = NewFolder {
                        remote_name: name.to_owned(),
                        display_name: name.to_owned(),
                        role,
                        delimiter: None,
                        selectable: true,
                    };
                    folders::save(tx, 1, &folder)?;
                }
                Ok(())
            };
            store.write(setup).await.unwrap();
            Self {
                dir,
                store: Arc::new(store),
            }
        }

        /// `raw` is the downloaded message, if it was downloaded.
        async fn add(&self, folder: &'static str, uid: u32, subject: &str, raw: Option<&[u8]>) {
            let message = NewMessage {
                uid,
                subject: Some(subject.to_owned()),
                from_json: Some(
                    r#"[{"name":"<b>Sender</b>","email":"marker@shop.example"}]"#.to_owned(),
                ),
                received_at: 1_700_000_000 + i64::from(uid),
                ..NewMessage::default()
            };
            let blob_key = raw.map(|raw| self.store.blobs().write(raw).unwrap());
            let save = move |tx: &Transaction<'_>| {
                let folder = folders::list(tx, 1)?
                    .into_iter()
                    .find(|item| item.remote_name == folder);
                messages::save(tx, 1, folder.unwrap().id, &message)?;
                if let Some(blob_key) = blob_key {
                    let id = tx.query_row("SELECT max(id) FROM messages", [], |row| row.get(0))?;
                    let body = NewBody {
                        blob_key,
                        ..NewBody::default()
                    };
                    assert!(bodies::save(tx, id, &body, 0)?);
                }
                Ok(())
            };
            self.store.write(save).await.unwrap();
        }

        async fn report(&self) -> (Summary, String) {
            let report = sort_report(self.store.clone(), self.dir.path(), None);
            let report = report.await.unwrap();
            (report.summary, fs::read_to_string(report.page).unwrap())
        }
    }

    fn raw(headers: &str, body: &str) -> Vec<u8> {
        format!("{headers}Subject: Hello\r\n\r\n{body}\r\n").into_bytes()
    }

    #[tokio::test]
    async fn messages_are_listed_by_group() {
        let mail = Mail::new().await;
        let numbered = format!("{OFFER}\r\nOrder number: 10482");
        let possible = format!("{OFFER}\r\n482 913");
        let long = format!("Shop now. 20% off.\r\n{}", "A long article. ".repeat(200));
        for (uid, subject, headers, body) in [
            (1, "s-promotion", BULK, OFFER),
            (2, "s-almost", BULK, possible.as_str()),
            (3, "s-single", "", OFFER),
            (4, "s-order", BULK, numbered.as_str()),
            (5, "s-notice", BULK, "Somebody has answered."),
            (6, "s-bill", BULK, "Order number: 10482"),
            (7, "s-friend", "", "See you tomorrow."),
            (10, "s-article", BULK, long.as_str()),
        ] {
            mail.add("INBOX", uid, subject, Some(&raw(headers, body)))
                .await;
        }
        mail.add("INBOX", 8, "s-missing", None).await;
        mail.add("Other", 9, "s-elsewhere", Some(&raw(BULK, OFFER)))
            .await;

        let (summary, page) = mail.report().await;
        assert_eq!(
            Group::ALL.map(|group| summary.count(group)),
            [1, 3, 1, 1, 1, 1]
        );
        assert_eq!((summary.in_inboxes, summary.judged), (9, 8));
        assert_eq!((summary.not_downloaded, summary.bulk), (1, 6));

        assert_eq!(summary.doubtful, 1);

        let places = ["s-promotion", "s-single", "s-almost", "s-order", "s-notice"]
            .map(|subject| page.find(subject).unwrap_or_else(|| panic!("{subject}")));
        assert!(places.is_sorted(), "{places:?}");
        for subject in ["s-bill", "s-friend", "s-missing", "s-elsewhere"] {
            assert!(!page.contains(subject), "{subject}");
        }
        assert_eq!(page.matches("<details open>").count(), 2);
        assert_eq!(page.matches("没有群发的标记").count(), 1);
        assert_eq!(page.matches("推销得不够明显").count(), 1);
        assert!(page.contains(reason(Clue::PossibleCode)));
        assert!(!page.contains("possible-code"));
    }

    #[tokio::test]
    async fn a_message_in_two_inboxes_or_with_a_damaged_file_is_counted_once() {
        let mail = Mail::new().await;
        mail.add("INBOX", 1, "one", Some(&raw(BULK, OFFER))).await;
        mail.add("INBOX", 2, "two", Some(&raw(BULK, OFFER))).await;
        let key = |tx: &Transaction<'_>| {
            tx.execute(
                "INSERT INTO placements (folder_id, message_id, uid, received_at)
                 SELECT folder_id, message_id, 99, received_at FROM placements WHERE uid = 1",
                [],
            )?;
            let query = "SELECT blob_key FROM messages WHERE subject = 'two'";
            Ok(tx.query_row(query, [], |row| row.get::<_, String>(0))?)
        };
        let key = mail.store.write(key).await.unwrap();
        mail.store.blobs().remove(&key).unwrap();

        let (summary, _) = mail.report().await;
        assert_eq!(
            (summary.in_inboxes, summary.judged, summary.unreadable),
            (2, 1, 1)
        );
        // A report changes nothing, not even for a file that is gone.
        let known = mail.store.read(|tx| {
            let query = "SELECT count(*) FROM messages WHERE body_state = 'downloaded'";
            Ok(tx.query_row(query, [], |row| row.get::<_, i64>(0))?)
        });
        assert_eq!(known.await.unwrap(), 2);
    }

    #[tokio::test]
    async fn changes_since_an_earlier_page_come_first() {
        let mail = Mail::new().await;
        mail.add("INBOX", 1, "s-stays", Some(&raw(BULK, OFFER)))
            .await;
        mail.add("INBOX", 2, "s-joins", Some(&raw(BULK, OFFER)))
            .await;
        mail.add("INBOX", 3, "s-leaves", Some(&raw(BULK, "Hello")))
            .await;
        let id = |page: &str, subject: &str| {
            let row = page.lines().find(|line| line.contains(subject)).unwrap();
            row.split(['<', '>'])
                .nth(4)
                .unwrap()
                .parse::<i64>()
                .unwrap()
        };
        let (_, page) = mail.report().await;
        let ids = ["s-stays", "s-joins", "s-leaves"].map(|subject| id(&page, subject));
        assert_eq!(promotions_in(&page), BTreeSet::from([ids[0], ids[1]]));

        let row = |id| format!("<tr><td>{id}</td><td>x</td><td>推广</td><td>x</td></tr>\n");
        let earlier = mail.dir.path().join("earlier.html");
        fs::write(&earlier, row(ids[0]) + &row(ids[2])).unwrap();
        let report = sort_report(mail.store.clone(), mail.dir.path(), Some(&earlier));
        let report = report.await.unwrap();
        assert_eq!((report.summary.joined, report.summary.left), (1, 1));
        let details = report.reasons.to_string();
        assert!(details.contains("Left promotion: bulk\n"), "{details}");
        assert!(!details.contains("s-leaves"), "{details}");
        let page = fs::read_to_string(report.page).unwrap();
        let places = [
            "这次新进推广的（1",
            "s-joins",
            "这次退出推广的（1",
            "s-leaves",
            "上次就在推广里的（1",
            "s-stays",
        ]
        .map(|text| page.find(text).unwrap_or_else(|| panic!("{text}")));
        assert!(places.is_sorted(), "{places:?}");
        assert_eq!(page.matches("s-leaves").count(), 1);
        assert_eq!(promotions_in(&page), BTreeSet::from([ids[0], ids[1]]));
    }

    #[tokio::test]
    async fn text_of_messages_stays_text() {
        let mail = Mail::new().await;
        let subject = "<script>alert(1)</script> \"'&amp; <img src=https://x.example/a.png>\
             \u{202e}\u{2067}\r\n\0end";
        mail.add("INBOX", 1, subject, Some(&raw(BULK, OFFER))).await;
        let (_, page) = mail.report().await;
        assert!(page.contains(
            "&lt;script&gt;alert(1)&lt;/script&gt; &quot;&#39;&amp;amp; \
             &lt;img src=https://x.example/a.png&gt;   end"
        ));
        assert!(page.contains("&lt;b&gt;Sender&lt;/b&gt;"));
        for tag in [
            "<script",
            "<img",
            "<b>Sender",
            "<a ",
            "<link",
            "@import",
            "url(",
        ] {
            assert!(!page.contains(tag), "{tag}");
        }
        assert!(page.contains("default-src 'none'"));
    }

    #[tokio::test]
    async fn nothing_of_a_message_is_printed() {
        let mail = Mail::new().await;
        let body = format!("{OFFER} marker");
        mail.add("INBOX", 1, "marker", Some(&raw(BULK, &body)))
            .await;
        let body = format!("{OFFER} Track your marker.");
        let raw = raw("Feedback-ID: marker\r\n", &body);
        mail.add("INBOX", 2, "marker: 20% off", Some(&raw)).await;
        mail.add("Trash", 3, "marker", Some(&raw)).await;
        let report = sort_report(mail.store.clone(), mail.dir.path(), None);
        let report = report.await.unwrap();
        let page = fs::read_to_string(&report.page).unwrap();
        assert!(page.contains("marker"));
        assert_eq!(report.learning.deleted_unread, 1);
        let details = report.reasons.to_string();
        for expected in ["track your", "20% off"] {
            let expected = expected.replace("20", "#");
            assert!(details.contains(&expected), "{details}");
        }
        for text in [
            report.summary.to_string(),
            report.learning.to_string(),
            details,
            format!(
                "{:?} {:?} {:?}",
                report.summary, report.learning, report.reasons
            ),
        ] {
            assert!(!text.contains("marker"), "{text}");
        }

        let fail = |raw: &[u8]| -> Examined { panic!("{}", String::from_utf8_lossy(raw)) };
        let failed = report_with(mail.store.clone(), mail.dir.path(), None, fail);
        let summary = failed.await.unwrap().summary;
        assert_eq!((summary.failed, summary.judged), (2, 0));

        // The page cannot be replaced by a file.
        fs::remove_file(mail.dir.path().join(FILE)).unwrap();
        fs::create_dir_all(mail.dir.path().join(FILE).join("marker")).unwrap();
        let failed = sort_report(mail.store.clone(), mail.dir.path(), None);
        let error = failed.await.unwrap_err();
        assert!(!error.to_string().contains("marker"), "{error}");
    }

    /// To look at the page, name a file for it in `COLIMAIL_KEEP_REPORT`.
    #[tokio::test]
    async fn the_samples_for_the_rules_can_be_listed() {
        let samples =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../mail-render/tests/samples/sorting");
        let mail = Mail::new().await;
        let mut uid = 0;
        for kind in ["transaction", "promotion", "other"] {
            for entry in fs::read_dir(samples.join(kind).join("tuning")).unwrap() {
                let raw = fs::read(entry.unwrap().path()).unwrap();
                let subject = mail_render::parse_headers(&raw).subject.unwrap_or_default();
                uid += 1;
                mail.add("INBOX", uid, &subject, Some(&raw)).await;
            }
        }
        let (summary, page) = mail.report().await;
        assert_eq!(summary.judged, uid as usize);
        let listed = Group::ALL.into_iter().filter(|group| group.is_listed());
        let listed: usize = listed.map(|group| summary.count(group)).sum();
        assert_eq!(page.matches("<tr><td>").count(), listed);
        if let Some(path) = std::env::var_os("COLIMAIL_KEEP_REPORT") {
            // As if some of them had changed since an earlier page.
            let earlier = mail.dir.path().join("earlier.html");
            let row = |id| format!("<tr><td>{id}</td><td>x</td><td>推广</td><td>x</td></tr>\n");
            let ids = promotions_in(&page).into_iter().skip(10).chain([1]);
            fs::write(&earlier, ids.map(row).collect::<String>()).unwrap();
            let report = sort_report(mail.store.clone(), mail.dir.path(), Some(&earlier));
            let report = report.await.unwrap();
            println!("{}", report.summary);
            fs::copy(report.page, path).unwrap();
        }
    }
}
