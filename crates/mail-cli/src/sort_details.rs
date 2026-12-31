//! Numbers for work on the rules: which lines of the lists keep bulk mail out of advertising, and what
//! could be learned from the messages that were deleted unread. All words here are from the program,
//! never from a message.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt,
};

use mail_render::{Clue, Examined, Kind, Sorted};
use mail_store::{
    Result, Transaction,
    folders::FolderRole,
    habits::{Event, is_unwanted},
};

use crate::sort_report::Group;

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
    pub received_at: i64,
    /// In the trash and never opened.
    pub is_deleted_unread: bool,
    /// Marked as read, wherever it is.
    pub is_read: bool,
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
                 max(f.role IS ?2 AND p.seen = 0) AS unread, max(p.seen) AS seen,
                 max(f.role IS ?3 OR f.role IS ?4 OR f.role IS ?5) AS elsewhere
             FROM placements p JOIN folders f ON f.id = p.folder_id GROUP BY p.message_id),
         written AS (
             SELECT DISTINCT m.account_id, m.thread_id FROM messages m
             JOIN placements p ON p.message_id = m.id JOIN folders f ON f.id = p.folder_id
             WHERE f.role IS ?3)
         SELECT m.id, lower(json_extract(m.from_json, '$[0].email')), m.received_at,
             inbox, trash, unread, seen,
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
            received_at: row.get(2)?,
            is_in_inbox: row.get(3)?,
            is_in_trash: row.get(4)?,
            is_deleted_unread: row.get(5)?,
            is_read: row.get(6)?,
            is_known: row.get(7)?,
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

/// What would change if senders were learned from what is in the trash now, as the program does it.
/// Everything but the first five counts messages in the inboxes that are from the learned senders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Learning {
    pub deleted: usize,
    pub deleted_unread: usize,
    /// Those of them that count: sent to many people, and certainly neither a transaction nor from
    /// a discussion.
    pub telling: usize,
    /// How many senders have such messages, and how many are learned.
    pub senders: usize,
    pub learned: usize,
    pub moved: usize,
    pub already_promotion: usize,
    pub transactions: usize,
    pub maybe_transactions: usize,
    pub discussions: usize,
    pub personal: usize,
    pub known_senders: usize,
    pub without_offer: usize,
}

/// What the rules say about messages, by ID. Others were not judged.
pub type Judged = HashMap<i64, Sorted>;

/// What would happen if the user put every sender that has a promotion in an inbox among them.
/// Everything but the first counts messages in the inboxes that are no promotions themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Following {
    pub senders: usize,
    /// They begin with an offer, so they follow their sender.
    pub moved: usize,
    /// Why the others stay. The first that applies counts.
    pub transactions: usize,
    pub discussions: usize,
    pub with_files: usize,
    pub maybe_transactions: usize,
    pub without_offer: usize,
    pub not_judged: usize,
}

impl Following {
    pub fn new(messages: &[Treated], judged: &Judged) -> Self {
        let in_inbox = || messages.iter().filter(|message| message.is_in_inbox);
        let is_promotion = |sorted: &&Sorted| sorted.kind == Kind::Promotion;
        let senders: HashSet<&str> = in_inbox()
            .filter(|message| judged.get(&message.id).filter(is_promotion).is_some())
            .map(|message| message.sender.as_str())
            .collect();
        let mut following = Self {
            senders: senders.len(),
            ..Self::default()
        };
        for message in in_inbox().filter(|message| senders.contains(message.sender.as_str())) {
            *match judged.get(&message.id) {
                None => &mut following.not_judged,
                Some(sorted) => match sorted.kind {
                    Kind::Promotion => continue,
                    Kind::Transaction => &mut following.transactions,
                    Kind::Other if sorted.is_offer => &mut following.moved,
                    Kind::Other if is_discussion(sorted) => &mut following.discussions,
                    Kind::Other if sorted.clues.contains(&Clue::File) => &mut following.with_files,
                    Kind::Other if sorted.is_doubtful => &mut following.maybe_transactions,
                    Kind::Other => &mut following.without_offer,
                },
            } += 1;
        }
        following
    }
}

impl fmt::Display for Following {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "If the user marked all {} senders that have a promotion: {} other messages would \
             follow; kept: {} transactions, {} discussions, {} with a file, {} maybe \
             transactions, {} without an offer, {} not judged",
            self.senders,
            self.moved,
            self.transactions,
            self.discussions,
            self.with_files,
            self.maybe_transactions,
            self.without_offer,
            self.not_judged,
        )
    }
}

fn is_discussion(sorted: &Sorted) -> bool {
    sorted.clues.contains(&Clue::Discussion)
}

/// Whether deleting it without a look says something about its sender.
fn is_other(sorted: &Sorted) -> bool {
    sorted.kind == Kind::Other && !sorted.is_doubtful && !is_discussion(sorted)
}

impl Learning {
    pub fn new(messages: &[Treated], judged: &Judged) -> Self {
        let mut learning = Self::default();
        let mut senders: HashMap<&str, (Vec<Event>, Vec<&Treated>)> = HashMap::new();
        for message in messages {
            let (events, all) = senders.entry(&message.sender).or_default();
            all.push(message);
            learning.deleted += usize::from(message.is_in_trash);
            let is_deleted = message.is_deleted_unread && !message.is_in_inbox;
            learning.deleted_unread += usize::from(is_deleted);
            let Some(sorted) = judged.get(&message.id).filter(|sorted| sorted.is_bulk) else {
                continue;
            };
            let is_telling = is_deleted && is_other(sorted);
            learning.telling += usize::from(is_telling);
            let is_look =
                message.is_in_inbox && message.is_read && sorted.kind != Kind::Transaction;
            if is_telling || is_look {
                events.push(Event {
                    at: message.received_at,
                    is_look,
                    is_older: true,
                });
            }
        }
        for (events, all) in senders.values_mut() {
            events.sort_by_key(|event| event.at);
            learning.senders += usize::from(events.iter().any(|event| !event.is_look));
            if !is_unwanted(events) {
                continue;
            }
            learning.learned += 1;
            for message in all.iter().filter(|message| message.is_in_inbox) {
                let Some(sorted) = judged.get(&message.id) else {
                    continue;
                };
                *match sorted.kind {
                    Kind::Promotion => &mut learning.already_promotion,
                    Kind::Transaction => &mut learning.transactions,
                    Kind::Other if sorted.is_doubtful => &mut learning.maybe_transactions,
                    Kind::Other if is_discussion(sorted) => &mut learning.discussions,
                    Kind::Other if !sorted.is_bulk => &mut learning.personal,
                    Kind::Other if message.is_known => &mut learning.known_senders,
                    Kind::Other if !sorted.is_offer => &mut learning.without_offer,
                    Kind::Other => &mut learning.moved,
                } += 1;
            }
        }
        learning
    }
}

impl fmt::Display for Learning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Deleted: {}, unread: {}, of which count: {}, from senders: {}",
            self.deleted, self.deleted_unread, self.telling, self.senders
        )?;
        writeln!(
            f,
            "Learned senders: {}. In the inboxes: {} would move, {} are promotion already; kept: \
             {} transactions, {} maybe transactions, {} discussions, {} to one person, {} from \
             known senders, {} without an offer",
            self.learned,
            self.moved,
            self.already_promotion,
            self.transactions,
            self.maybe_transactions,
            self.discussions,
            self.personal,
            self.known_senders,
            self.without_offer,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn senders_are_learned_from_the_trash() {
        let mut messages = Vec::new();
        let mut judged = Judged::new();
        let mut add = |sender: &str, day: i64, is_deleted: bool, is_read: bool, sorted: Sorted| {
            let id = i64::try_from(messages.len()).unwrap();
            messages.push(Treated {
                id,
                sender: sender.to_owned(),
                received_at: day * 86_400,
                is_deleted_unread: is_deleted && !is_read,
                is_read,
                is_in_inbox: !is_deleted,
                is_in_trash: is_deleted,
                is_known: sender == "friend",
            });
            judged.insert(id, sorted);
        };
        let sorted = |kind, is_doubtful, is_bulk| Sorted {
            kind,
            is_doubtful,
            is_offer: kind == Kind::Other && !is_doubtful,
            is_bulk,
            score: 0,
            clues: Vec::new(),
        };
        let other = || sorted(Kind::Other, false, true);
        for day in 0..8 {
            for sender in ["shop", "friend", "kept"] {
                add(sender, day, true, false, other());
            }
            add("bank", day, true, false, sorted(Kind::Other, true, true));
            // Cleaning up once is one day.
            add("news", 1, true, false, other());
        }
        add("shop", 8, true, true, other());
        add("kept", 8, false, true, other());
        for sender in ["shop", "friend", "kept", "bank", "news"] {
            add(sender, 9, false, false, other());
        }
        for (kind, is_doubtful, is_bulk) in [
            (Kind::Transaction, false, true),
            (Kind::Promotion, false, true),
            (Kind::Other, true, true),
            (Kind::Other, false, false),
        ] {
            add("shop", 9, false, false, sorted(kind, is_doubtful, is_bulk));
        }
        let expected = Learning {
            deleted: 41,
            deleted_unread: 40,
            telling: 32,
            senders: 4,
            learned: 2,
            moved: 1,
            already_promotion: 1,
            transactions: 1,
            maybe_transactions: 1,
            discussions: 0,
            personal: 1,
            known_senders: 1,
            without_offer: 0,
        };
        assert_eq!(Learning::new(&messages, &judged), expected);
        let expected = Following {
            senders: 1,
            moved: 2,
            transactions: 1,
            maybe_transactions: 1,
            ..Following::default()
        };
        assert_eq!(Following::new(&messages, &judged), expected);
    }
}
