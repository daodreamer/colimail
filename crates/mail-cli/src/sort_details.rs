//! Numbers for work on the rules: which lines of the lists keep bulk mail out of advertising, and what
//! could be learned from the messages that were deleted unread. All words here are from the program,
//! never from a message.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt,
};

use chrono::{DateTime, Local, NaiveDate};
use mail_render::{Clue, Examined, Kind};
use mail_store::{Result, Transaction, folders::FolderRole};

use crate::sort_report::Group;

/// How many days with unread deleted messages teach a sender.
const DAYS: [usize; 3] = [2, 3, 5];
/// How many of the last messages of a sender show what the user does with them now.
const RECENT: usize = 10;

/// Why messages were not sorted as advertising.
#[derive(Clone, Debug, Default)]
pub struct Reasons {
    /// Per line of a list against advertising: the messages of each group that have it, and in how
    /// many bulk messages it alone keeps them out.
    against: BTreeMap<(Clue, &'static str), ([usize; 6], usize)>,
    others: BTreeMap<(Clue, &'static str), [usize; 6]>,
    /// Bulk mail that would be advertising, by how many different lines are against it. The second
    /// number is for those whose subject sells something.
    lines_against: BTreeMap<usize, (usize, usize)>,
    /// Bulk mail with nothing against it that still is not advertising, by why.
    too_little: BTreeMap<(bool, usize, usize), usize>,
    /// Advertising that is not bulk mail.
    single: usize,
    /// What was found in messages that are no longer advertising since an earlier page.
    pub left: Vec<Examined>,
}

impl Reasons {
    pub fn add(&mut self, group: Group, examined: &Examined) {
        let Examined {
            sorted,
            is_advertising,
            against,
            others,
        } = examined;
        let has = |clue| sorted.clues.contains(&clue);
        let is_blocked = *is_advertising
            && sorted.is_bulk
            && sorted.kind != Kind::Promotion
            && !against.is_empty();
        for line in against {
            let (groups, alone) = self.against.entry(*line).or_default();
            groups[group as usize] += 1;
            *alone += usize::from(is_blocked && against.len() == 1);
        }
        for line in others {
            self.others.entry(*line).or_default()[group as usize] += 1;
        }
        if is_blocked {
            let (all, selling) = self.lines_against.entry(against.len().min(10)).or_default();
            *all += 1;
            *selling += usize::from(has(Clue::SubjectOffer));
        }
        self.single += usize::from(*is_advertising && !sorted.is_bulk);
        if !*is_advertising && sorted.is_bulk && against.is_empty() && !has(Clue::Discussion) {
            let clues: BTreeSet<_> = others.iter().map(|(clue, _)| clue).collect();
            let key = (has(Clue::LongText), others.len().min(12), clues.len());
            *self.too_little.entry(key).or_default() += 1;
        }
    }
}

impl fmt::Display for Reasons {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Bulk mail that would be advertising, by the number of lines against it:"
        )?;
        for (count, (all, selling)) in &self.lines_against {
            writeln!(
                f,
                "  {count}: {all}, of which with an offer in the subject: {selling}"
            )?;
        }
        writeln!(f, "Advertising that is not bulk mail: {}", self.single)?;
        writeln!(
            f,
            "Bulk mail with nothing against it that does not sell enough, by lines and clues:"
        )?;
        for ((is_long, lines, clues), count) in &self.too_little {
            writeln!(
                f,
                "  long: {is_long}, lines: {lines}, clues: {clues}: {count}"
            )?;
        }
        for examined in &self.left {
            let codes: Vec<_> = examined
                .sorted
                .clues
                .iter()
                .map(|clue| clue.code())
                .collect();
            writeln!(f, "Left promotion: {}", codes.join(", "))?;
            for (clue, line) in examined.against.iter().chain(&examined.others) {
                writeln!(f, "  {}: {line}", clue.code())?;
            }
        }
        writeln!(f, "Groups: {}", Group::ALL.map(Group::name).join(" | "))?;
        writeln!(
            f,
            "Lines against advertising, and how many messages each alone keeps out:"
        )?;
        let mut lines: Vec<_> = self.against.iter().collect();
        lines.sort_by_key(|(_, (groups, alone))| Reverse((*alone, groups.iter().sum::<usize>())));
        for ((clue, line), (groups, alone)) in lines {
            writeln!(f, "  {alone} {groups:?} {}: {line}", clue.code())?;
        }
        writeln!(f, "Other lines:")?;
        let mut lines: Vec<_> = self.others.iter().collect();
        lines.sort_by_key(|(_, groups)| Reverse(groups.iter().sum::<usize>()));
        for ((clue, line), groups) in lines {
            writeln!(f, "  {groups:?} {}: {line}", clue.code())?;
        }
        Ok(())
    }
}

/// A message that is not in the inbox, or how the user has treated one in the inbox.
pub struct Treated {
    pub id: i64,
    pub sender: String,
    pub day: NaiveDate,
    /// In the trash and never opened.
    pub is_deleted_unread: bool,
    pub is_in_inbox: bool,
    pub is_in_trash: bool,
    /// The user has written to this sender, or in this conversation.
    pub is_known: bool,
}

/// All messages that somebody else has sent and that are not junk.
pub fn treated_messages(tx: &Transaction<'_>) -> Result<Vec<Treated>> {
    let mut statement = tx.prepare(
        "WITH places AS (
             SELECT p.message_id, max(f.role IS ?1) AS inbox, max(f.role IS ?2) AS trash,
                 max(f.role IS ?2 AND p.seen = 0) AS unread,
                 max(f.role IS ?3 OR f.role IS ?4 OR f.role IS ?5) AS elsewhere
             FROM placements p JOIN folders f ON f.id = p.folder_id GROUP BY p.message_id),
         written AS (
             SELECT DISTINCT m.account_id, m.thread_id FROM messages m
             JOIN placements p ON p.message_id = m.id JOIN folders f ON f.id = p.folder_id
             WHERE f.role IS ?3)
         SELECT m.id, lower(json_extract(m.from_json, '$[0].email')), m.received_at,
             inbox, trash, unread,
             EXISTS (SELECT 1 FROM written w
                 WHERE w.account_id = m.account_id AND w.thread_id = m.thread_id)
         FROM messages m JOIN places ON places.message_id = m.id
         WHERE NOT elsewhere AND json_extract(m.from_json, '$[0].email') IS NOT NULL",
    )?;
    let roles = (
        FolderRole::Inbox,
        FolderRole::Trash,
        FolderRole::Sent,
        FolderRole::Drafts,
        FolderRole::Junk,
    );
    let messages = statement.query_map(roles, |row| {
        Ok(Treated {
            id: row.get(0)?,
            sender: row.get(1)?,
            day: day(row.get(2)?),
            is_in_inbox: row.get(3)?,
            is_in_trash: row.get(4)?,
            is_deleted_unread: row.get(5)?,
            is_known: row.get(6)?,
        })
    })?;
    let mut messages = messages.collect::<mail_store::rusqlite::Result<Vec<_>>>()?;
    let mut statement = tx.prepare("SELECT lower(address) FROM addresses WHERE written > 0")?;
    let written = statement.query_map([], |row| row.get(0))?;
    let written = written.collect::<mail_store::rusqlite::Result<HashSet<String>>>()?;
    for message in &mut messages {
        message.is_known |= written.contains(&message.sender);
    }
    Ok(messages)
}

fn day(timestamp: i64) -> NaiveDate {
    let time = DateTime::from_timestamp(timestamp, 0).unwrap_or_default();
    time.with_timezone(&Local).date_naive()
}

/// What would change if senders were learned from messages that were deleted unread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Learning {
    pub deleted: usize,
    pub deleted_unread: usize,
    /// Those of them that say nothing about the sender: transactions, and messages without a body.
    pub without_meaning: usize,
    /// How many senders have messages that were deleted unread.
    pub senders: usize,
    pub results: Vec<Learned>,
}

/// The result for one threshold. Everything but `senders` counts messages in the inboxes that are
/// from the learned senders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Learned {
    pub days: usize,
    /// Whether most of the last messages of the sender have to be deleted unread.
    pub needs_most: bool,
    pub senders: usize,
    pub already_promotion: usize,
    pub moved: usize,
    pub transactions: usize,
    pub maybe_transactions: usize,
    pub discussions: usize,
    pub known_senders: usize,
}

/// What the rules say about messages, by ID. Others were not judged.
pub type Judged = HashMap<i64, (Kind, Vec<Clue>)>;

impl Learning {
    pub fn new(messages: &[Treated], judged: &Judged) -> Self {
        #[derive(Default)]
        struct Sender<'a> {
            days: BTreeSet<NaiveDate>,
            messages: Vec<&'a Treated>,
        }
        let mut learning = Self::default();
        let mut senders: HashMap<&str, Sender<'_>> = HashMap::new();
        for message in messages {
            let sender = senders.entry(&message.sender).or_default();
            sender.messages.push(message);
            learning.deleted += usize::from(message.is_in_trash);
            if message.is_deleted_unread && !message.is_in_inbox {
                learning.deleted_unread += 1;
                match judged.get(&message.id) {
                    None | Some((Kind::Transaction, _)) => learning.without_meaning += 1,
                    Some(_) => {
                        sender.days.insert(message.day);
                    }
                }
            }
        }
        for sender in senders.values_mut() {
            let from_new_to_old = |message: &&Treated| Reverse((message.day, message.id));
            sender.messages.sort_by_key(from_new_to_old);
        }
        learning.senders = senders.values().filter(|s| !s.days.is_empty()).count();
        for needs_most in [true, false] {
            for days in DAYS {
                let mut learned = Learned {
                    days,
                    needs_most,
                    ..Learned::default()
                };
                let is_learned = |sender: &&Sender<'_>| {
                    let recent = &sender.messages[..sender.messages.len().min(RECENT)];
                    let deleted = recent.iter().filter(|m| m.is_deleted_unread).count();
                    sender.days.len() >= days && (!needs_most || deleted * 2 > recent.len())
                };
                for sender in senders.values().filter(is_learned) {
                    learned.senders += 1;
                    for message in sender.messages.iter().filter(|m| m.is_in_inbox) {
                        let Some((kind, clues)) = judged.get(&message.id) else {
                            continue;
                        };
                        let has = |clue| clues.contains(&clue);
                        let count = if *kind == Kind::Promotion {
                            &mut learned.already_promotion
                        } else if *kind == Kind::Transaction {
                            &mut learned.transactions
                        } else if [Clue::PossibleRecord, Clue::SmallPrint, Clue::PossibleCode]
                            .into_iter()
                            .any(has)
                        {
                            &mut learned.maybe_transactions
                        } else if has(Clue::Discussion) {
                            &mut learned.discussions
                        } else if message.is_known {
                            &mut learned.known_senders
                        } else {
                            &mut learned.moved
                        };
                        *count += 1;
                    }
                }
                learning.results.push(learned);
            }
        }
        learning
    }
}

impl fmt::Display for Learning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Deleted: {}, unread: {}, of which transactions or without a body: {}, senders of the rest: {}",
            self.deleted, self.deleted_unread, self.without_meaning, self.senders
        )?;
        for learned in &self.results {
            let most = if learned.needs_most {
                ", most of its last messages"
            } else {
                ""
            };
            writeln!(
                f,
                "  {} days{most}: {} senders. In the inboxes: {} would move, {} are promotion already; \
                 kept: {} transactions, {} maybe transactions, {} discussions, {} known senders",
                learned.days,
                learned.senders,
                learned.moved,
                learned.already_promotion,
                learned.transactions,
                learned.maybe_transactions,
                learned.discussions,
                learned.known_senders,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn senders_are_learned_from_different_days() {
        let mut messages = Vec::new();
        let mut judged = Judged::new();
        let mut add = |sender: &str, day: u32, is_deleted: bool, kind, clues: &[Clue]| {
            let id = i64::try_from(messages.len()).unwrap();
            messages.push(Treated {
                id,
                sender: sender.to_owned(),
                day: NaiveDate::from_ymd_opt(2026, 1, day).unwrap(),
                is_deleted_unread: is_deleted,
                is_in_inbox: !is_deleted,
                is_in_trash: is_deleted,
                is_known: sender == "friend",
            });
            judged.insert(id, (kind, clues.to_vec()));
        };
        for day in 1..=5 {
            add("shop", day, true, Kind::Other, &[]);
            add("bank", day, true, Kind::Transaction, &[]);
            add("friend", day, true, Kind::Other, &[]);
            // Cleaning up once is one day.
            add("news", 1, true, Kind::Other, &[]);
        }
        add("shop", 6, false, Kind::Other, &[]);
        add("shop", 6, false, Kind::Transaction, &[]);
        add("shop", 6, false, Kind::Promotion, &[]);
        add("shop", 6, false, Kind::Other, &[Clue::PossibleRecord]);
        add("friend", 6, false, Kind::Other, &[]);
        add("bank", 6, false, Kind::Other, &[]);
        add("news", 6, false, Kind::Other, &[]);

        let learning = Learning::new(&messages, &judged);
        assert_eq!((learning.deleted, learning.deleted_unread), (20, 20));
        assert_eq!((learning.without_meaning, learning.senders), (5, 3));
        // Now the user reads what this one sends.
        for id in 100..110 {
            messages.push(Treated {
                id,
                sender: "friend".to_owned(),
                day: NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(),
                is_deleted_unread: false,
                is_in_inbox: false,
                is_in_trash: false,
                is_known: true,
            });
        }
        let later = Learning::new(&messages, &judged);
        let senders: Vec<_> = later
            .results
            .iter()
            .map(|learned| learned.senders)
            .collect();
        assert_eq!(senders, [1, 1, 1, 2, 2, 2]);

        for learned in &learning.results {
            let expected = Learned {
                days: learned.days,
                needs_most: learned.needs_most,
                senders: 2,
                already_promotion: 1,
                moved: 1,
                transactions: 1,
                maybe_transactions: 1,
                discussions: 0,
                known_senders: 1,
            };
            assert_eq!(*learned, expected);
        }
    }
}
