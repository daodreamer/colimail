//! People that the user has written to or heard from, for completing addresses (DESIGN.md section 3).
//!
//! They are counted as soon as a message is saved, in the same transaction, and stay when only the
//! message is deleted. They disappear with their account.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Transaction, params, params_from_iter, types::Value};
use serde_json::Value as Json;

use crate::{Result, folders::FolderRole, messages::NewMessage, search, text_enum::text_enum};

/// How many people of one message count. Nobody knows all people in longer lists.
const MAX_PEOPLE: usize = 50;
/// Longer ones are made by programs, for example to recognize an answer.
const MAX_LOCAL: usize = 50;
const MAX_NAME: usize = 100;
/// How many words of what is typed count.
const MAX_WORDS: usize = 8;
/// How many people of a kind are compared. If more match, one more letter helps more than the order.
const MAX_CANDIDATES: usize = 3000;

text_enum!(
    /// What the user has to do with somebody, and the column that counts it.
    Tie {
        Written = "written",
        Received = "received",
        /// Another recipient of a message that the user has got.
        Together = "together",
    }
);

impl Tie {
    const ALL: [Self; 3] = [Self::Written, Self::Received, Self::Together];

    /// The value of the column `tie`.
    fn strength(self) -> i64 {
        match self {
            Self::Written => 2,
            Self::Received => 1,
            Self::Together => 0,
        }
    }
}

/// Somebody to write to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub name: Option<String>,
    pub address: String,
}

struct Person {
    name: Option<String>,
    email: String,
}

/// Reads a list like `[{"name": "A", "email": "a@example.com"}]`.
fn people(json: Option<&str>) -> Vec<Person> {
    let list: Json = json
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default();
    persons(&list, "email")
}

fn persons(list: &Json, address: &str) -> Vec<Person> {
    let list = list.as_array().into_iter().flatten();
    let person = |person: &Json| {
        Some(Person {
            name: person["name"].as_str().map(str::to_owned),
            email: person[address].as_str()?.to_owned(),
        })
    };
    list.filter_map(person).collect()
}

/// The people of a message, and where it is.
struct Source<'a> {
    account_id: i64,
    role: Option<FolderRole>,
    from: Option<&'a str>,
    to: Option<&'a str>,
    cc: Option<&'a str>,
    received_at: i64,
}

/// Counts the people of a message that was not known before.
pub(crate) fn note(
    tx: &Transaction<'_>,
    account_id: i64,
    folder_id: i64,
    message: &NewMessage,
) -> Result<()> {
    if message.flags.draft {
        return Ok(());
    }
    let role = tx
        .prepare_cached("SELECT role FROM folders WHERE id = ?1")?
        .query_row([folder_id], |row| row.get(0))?;
    count(
        tx,
        &Source {
            account_id,
            role,
            from: message.from_json.as_deref(),
            to: message.to_json.as_deref(),
            cc: message.cc_json.as_deref(),
            received_at: message.received_at,
        },
    )
}

fn count(tx: &Transaction<'_>, source: &Source<'_>) -> Result<()> {
    if matches!(source.role, Some(FolderRole::Junk | FolderRole::Drafts)) {
        return Ok(());
    }
    let own: Vec<String> = tx
        .prepare_cached("SELECT email FROM accounts")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let is_own = |person: &Person| {
        own.iter()
            .any(|own| own.eq_ignore_ascii_case(&person.email))
    };
    let from = people(source.from);
    let recipients = people(source.to).into_iter().chain(people(source.cc));
    // Anybody can write an address of the user into a message that arrives.
    let is_written = match source.role {
        Some(FolderRole::Sent) => true,
        Some(FolderRole::Inbox) => false,
        _ => from.iter().any(is_own),
    };
    let add = |person: &Person, tie| add(tx, source, person, tie);
    if is_written {
        for person in recipients.take(MAX_PEOPLE) {
            add(&person, Tie::Written)?;
        }
        return Ok(());
    }
    for person in from
        .iter()
        .take(MAX_PEOPLE)
        .filter(|person| !is_own(person))
    {
        add(person, Tie::Received)?;
    }
    for person in recipients.take(MAX_PEOPLE).filter(|person| !is_own(person)) {
        add(&person, Tie::Together)?;
    }
    Ok(())
}

fn add(tx: &Transaction<'_>, source: &Source<'_>, person: &Person, tie: Tie) -> Result<()> {
    let address = person.email.trim();
    if !is_address(address) || (tie != Tie::Written && is_automatic(address)) {
        return Ok(());
    }
    // What people call themselves counts more than what others call them.
    let rank = if tie == Tie::Received { 2 } else { 1 };
    let name = person
        .name
        .as_deref()
        .and_then(|name| plain_name(name, address));
    record(
        tx,
        source.account_id,
        address,
        name,
        rank,
        tie,
        source.received_at,
    )
}

fn record(
    tx: &Transaction<'_>,
    account_id: i64,
    address: &str,
    name: Option<String>,
    rank: i64,
    tie: Tie,
    at: i64,
) -> Result<()> {
    let mut known_tie = 0;
    let known: Option<(i64, Option<String>, i64, i64)> = tx
        .prepare_cached(
            "SELECT id, name, name_rank, name_at, tie FROM addresses
             WHERE account_id = ?1 AND address = ?2",
        )?
        .query_row(params![account_id, address], |row| {
            known_tie = row.get(4)?;
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    let id = match &known {
        Some((id, ..)) => *id,
        None => tx
            .prepare_cached(
                "INSERT INTO addresses (account_id, address, words, name_rank, name_at)
                 VALUES (?1, ?2, ?3, 0, 0)",
            )?
            .insert(params![
                account_id,
                address,
                words(name.as_deref(), address)
            ])?,
    };
    let (old_name, old_rank, old_at) =
        known.map_or((None, 0, 0), |(_, name, rank, at)| (name, rank, at));
    let is_better = name.is_some() && (rank, at) >= (old_rank, old_at);
    if is_better && old_name != name {
        tx.prepare_cached("UPDATE addresses SET name = ?2, words = ?3 WHERE id = ?1")?
            .execute(params![id, name, words(name.as_deref(), address)])?;
    }
    let (rank, name_at) = if is_better {
        (rank, at)
    } else {
        (old_rank, old_at)
    };
    let (column, strength) = (tie.as_str(), tie.strength());
    tx.prepare_cached(&format!(
        "UPDATE addresses SET {column} = {column} + 1, {column}_at = max({column}_at, ?2),
             name_rank = ?3, name_at = ?4{} WHERE id = ?1",
        // Only then, because it has an index.
        if known_tie >= strength {
            ""
        } else {
            ", tie = ?5"
        }
    ))?
    .execute(params_from_iter(
        [id, at, rank, name_at, strength]
            .into_iter()
            .take(if known_tie >= strength { 4 } else { 5 }),
    ))?;
    Ok(())
}

/// Records that a message was sent to these addresses, also those in Bcc, which the copy of the
/// message does not have. `names` are lists as in drafts.
pub(crate) fn written_to<'a>(
    tx: &Transaction<'_>,
    account_id: i64,
    recipients: impl IntoIterator<Item = &'a String>,
    names: &[Option<&str>],
    now: i64,
) -> Result<()> {
    let lines = names.iter().flatten();
    let lines = lines.filter_map(|json| serde_json::from_str::<Json>(json).ok());
    let names: HashMap<_, _> = lines
        .flat_map(|line| persons(&line["list"], "address"))
        .filter_map(|person| Some((person.email.to_lowercase(), person.name?)))
        .collect();
    for address in recipients.into_iter().filter(|address| is_address(address)) {
        let name = names.get(&address.to_lowercase());
        let name = name.and_then(|name| plain_name(name, address));
        record(tx, account_id, address, name, 1, Tie::Written, now)?;
        // Whoever writes to somebody again wants to see them again.
        tx.prepare_cached(
            "UPDATE addresses SET is_hidden = 0 WHERE address = ?1 AND is_hidden = 1",
        )?
        .execute([address])?;
    }
    Ok(())
}

/// Finds people whose name or address has words that start like those in `text`, those first that
/// the user most probably means. `account_id` is where the user is writing from.
pub fn find(
    tx: &Transaction<'_>,
    text: &str,
    account_id: i64,
    excluded: &[String],
    now: i64,
    limit: usize,
) -> Result<Vec<Contact>> {
    let parts: Vec<String> = text
        .split_whitespace()
        .map(address_words)
        .filter(|words| words.contains(|c| c != ' ' && c != '@'))
        .take(MAX_WORDS)
        .collect();
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    let every = |condition: &str| {
        let each =
            (0..parts.len()).map(|index| format!("instr(words, ?{}) {condition}", index + 5));
        each.collect::<Vec<_>>().join(" AND ")
    };
    let is_known = |address: &str, list: &[String]| {
        let mut list = list.iter();
        list.any(|other| other.eq_ignore_ascii_case(address))
    };
    // Everybody has a provider, so those come last of whom only that matches.
    let (mut people, mut others) = (Vec::new(), Vec::new());
    for tie in Tie::ALL {
        let column = tie.as_str();
        // This ends as soon as there are enough. The index has everything that decides who matches, and
        // only the rows of some of those are read, because all of them can match.
        let mut statement = tx.prepare_cached(&format!(
            "SELECT address, is_person FROM (
                 SELECT id, {} AS is_person FROM addresses INDEXED BY addresses_by_tie
                 WHERE tie = ?4 AND {} ORDER BY is_person DESC LIMIT {MAX_CANDIDATES}) found
             CROSS JOIN addresses a ON a.id = found.id
             ORDER BY is_person DESC, min({column}, 20) / (1.0 + max(0, ?1 - {column}_at) / 2592000.0)
                 * iif(account_id = ?2, 4, 1) DESC, address
             LIMIT ?3",
            every("< instr(words, ' @')"),
            every("> 0"),
        ))?;
        // Hardly anybody is known in many accounts.
        let fetched = (limit + excluded.len()) * 4;
        let mut parameters: Vec<Value> = vec![
            now.into(),
            account_id.into(),
            i64::try_from(fetched).unwrap_or(i64::MAX).into(),
            tie.strength().into(),
        ];
        parameters.extend(parts.iter().cloned().map(Value::from));
        let mut rows = statement.query(params_from_iter(parameters))?;
        while let Some(row) = rows.next()? {
            let address: String = row.get(0)?;
            let list = if row.get(1)? {
                &mut people
            } else {
                &mut others
            };
            if list.len() < limit
                && !is_known(&address, excluded)
                && !is_known(&address, list)
                && !is_hidden(tx, &address)?
            {
                list.push(address);
            }
        }
        if people.len() >= limit {
            break;
        }
    }
    let others = others.into_iter().filter(|other| !is_known(other, &people));
    let others: Vec<_> = others.collect();
    let mut name = tx.prepare_cached(
        "SELECT name FROM addresses WHERE address = ?1 AND name IS NOT NULL
         ORDER BY account_id = ?2 DESC, name_rank DESC, name_at DESC LIMIT 1",
    )?;
    let mut contacts = Vec::with_capacity(limit);
    for address in people.into_iter().chain(others).take(limit) {
        contacts.push(Contact {
            name: name
                .query_row(params![address, account_id], |row| row.get(0))
                .optional()?,
            address,
        });
    }
    Ok(contacts)
}

fn is_hidden(tx: &Transaction<'_>, address: &str) -> Result<bool> {
    let query = "SELECT 1 FROM addresses WHERE address = ?1 AND is_hidden = 1";
    Ok(tx.prepare_cached(query)?.exists([address])?)
}

/// Does not suggest an address anymore, until the user writes to it again.
pub fn hide(tx: &Transaction<'_>, address: &str) -> Result<()> {
    tx.execute(
        "UPDATE addresses SET is_hidden = 1 WHERE address = ?1",
        [address],
    )?;
    Ok(())
}

/// Counts the people in some of the messages that were there before this module, the newest first.
/// Returns whether there are more.
pub fn catch_up(tx: &Transaction<'_>, limit: u32) -> Result<bool> {
    let before = "SELECT before_id FROM address_progress";
    let before: Option<i64> = tx.query_row(before, [], |row| row.get(0)).optional()?;
    let Some(before) = before else {
        return Ok(false);
    };
    let first = before - i64::from(limit);
    let mut statement = tx.prepare_cached(
        "SELECT account_id, from_json, to_json, cc_json, received_at,
             (SELECT max(CASE WHEN p.draft = 1 OR f.role IN ('drafts', 'junk') THEN 3
                 WHEN f.role = 'sent' THEN 2 WHEN f.role = 'inbox' THEN 1 ELSE 0 END)
              FROM placements p JOIN folders f ON f.id = p.folder_id WHERE p.message_id = m.id)
         FROM messages m WHERE id >= ?1 AND id < ?2 ORDER BY id DESC",
    )?;
    let mut rows = statement.query([first, before])?;
    while let Some(row) = rows.next()? {
        let role = match row.get::<_, Option<i64>>(5)? {
            Some(0) => None,
            Some(1) => Some(FolderRole::Inbox),
            Some(2) => Some(FolderRole::Sent),
            _ => continue,
        };
        let text = |index| Ok::<_, rusqlite::Error>(row.get_ref(index)?.as_str_or_null()?);
        count(
            tx,
            &Source {
                account_id: row.get(0)?,
                role,
                from: text(1)?,
                to: text(2)?,
                cc: text(3)?,
                received_at: row.get(4)?,
            },
        )?;
    }
    if first <= 1 {
        tx.execute("DELETE FROM address_progress", [])?;
        return Ok(false);
    }
    tx.execute("UPDATE address_progress SET before_id = ?1", [first])?;
    Ok(true)
}

/// Whether this looks like an address that mail can be sent to. It is not checked any further, because
/// the window for writing does that.
fn is_address(address: &str) -> bool {
    address.len() <= 254
        && address.rsplit_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && local.len() <= MAX_LOCAL && domain.contains('.')
        })
        && !address
            .contains(|c: char| c.is_whitespace() || c.is_control() || "<>()\",;:".contains(c))
}

/// Whether nobody reads what is sent there.
fn is_automatic(address: &str) -> bool {
    let local = address.rsplit_once('@').map_or(address, |(local, _)| local);
    let local: String = local
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    ["noreply", "donotreply", "mailerdaemon"]
        .iter()
        .any(|word| local.contains(word))
        || local.starts_with("bounce")
        || local == "postmaster"
}

/// A name without anything that could mislead: characters that show nothing, or another address.
fn plain_name(name: &str, address: &str) -> Option<String> {
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|&c| !is_invisible(c))
        .collect();
    let name: Vec<_> = name.split_whitespace().collect();
    let name: String = name.join(" ").chars().take(MAX_NAME).collect();
    let name = name.trim_matches(['\'', '"', ' ']);
    let is_named = !name.is_empty() && !name.contains('@') && !name.eq_ignore_ascii_case(address);
    is_named.then(|| name.to_owned())
}

/// Characters without a shape of their own, which can also turn the text around.
fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{61c}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// What is searched: the words of the name and the address, each after a space. The part of the
/// address for the server starts with ` @`.
fn words(name: Option<&str>, address: &str) -> String {
    let mut words = search::separate_words(name.unwrap_or_default());
    words.push_str(&address_words(address));
    words
}

fn address_words(text: &str) -> String {
    let parts: Vec<_> = text.split('@').map(search::separate_words).collect();
    parts.join(" @")
}
