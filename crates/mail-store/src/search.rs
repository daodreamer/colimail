//! Full-text search (DESIGN.md section 6).
//!
//! Text is split into words here and not in SQLite. Chinese, Japanese and Korean are indexed as
//! overlapping pairs of characters, because finding their words would need a dictionary: `中文邮件`
//! becomes `中文 文邮 邮件 件`. The single character at the end makes sure that each one can be
//! found by its own prefix.

use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::Result;

/// How much of a text is indexed. Nobody writes this much; it is a limit for attached data that
/// claims to be text.
const MAX_CHARS: usize = 1_000_000;
/// How many parts of a query count. SQLite refuses queries that are too complex.
const MAX_TERMS: usize = 64;
/// Up to this many matches are looked up one by one. With more, it is faster to go through all
/// messages from new to old, because enough of them match soon.
const FEW_MATCHES: usize = 2000;

/// Text that is ready for the index. Making it takes a while for long texts, so do not do that in a
/// transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words(String);

impl Words {
    pub fn new(text: &str) -> Self {
        let mut words = String::new();
        runs(text, |run| run.write_words(&mut words, true));
        Self(words)
    }
}

/// A message that was found. Also the position from which to continue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub message_id: i64,
    pub received_at: i64,
    pub subject: Option<String>,
}

/// Finds the messages that contain every part of `query`, the newest first. Parts are separated by
/// spaces, and the last word of each can be incomplete. Pass the last hit as `after` to get more.
///
/// The text of messages that were never downloaded is not searched, only what the list shows.
pub fn search(
    tx: &Transaction<'_>,
    account_id: Option<i64>,
    query: &str,
    after: Option<&Hit>,
    limit: usize,
) -> Result<Vec<Hit>> {
    let Some(expression) = expression(query) else {
        return Ok(Vec::new());
    };
    let (time, id) = after.map_or((i64::MAX, i64::MAX), |hit| {
        (hit.received_at, hit.message_id)
    });
    // In the order of the index, which is by ID.
    let mut matches = tx.prepare_cached(
        "SELECT rowid FROM search_index WHERE search_index MATCH ?1 ORDER BY rowid",
    )?;
    let matches = matches.query_map([expression], |row| row.get(0))?;
    let matches = matches.collect::<rusqlite::Result<Vec<i64>>>()?;

    let mut hits = Vec::new();
    if matches.len() <= FEW_MATCHES {
        let mut find = tx.prepare_cached(
            "SELECT received_at FROM messages
             WHERE id = ?1 AND (?2 IS NULL OR account_id = ?2) AND (received_at, id) < (?3, ?4)",
        )?;
        let mut found = Vec::new();
        for message_id in matches {
            let received_at = find
                .query_row(params![message_id, account_id, time, id], |row| row.get(0))
                .optional()?;
            found.extend(received_at.map(|received_at: i64| (received_at, message_id)));
        }
        found.sort_unstable_by(|a, b| b.cmp(a));
        for (_, message_id) in found {
            if hits.len() >= limit {
                break;
            }
            hits.extend(visible(tx, message_id)?);
        }
    } else {
        let mut newest = tx.prepare_cached(
            "SELECT id FROM messages INDEXED BY messages_by_date
             WHERE (received_at, id) < (?2, ?3) AND (?1 IS NULL OR account_id = ?1)
             ORDER BY received_at DESC, id DESC",
        )?;
        let mut newest = newest.query(params![account_id, time, id])?;
        while hits.len() < limit
            && let Some(row) = newest.next()?
        {
            let message_id = row.get(0)?;
            if matches.binary_search(&message_id).is_ok() {
                hits.extend(visible(tx, message_id)?);
            }
        }
    }
    Ok(hits)
}

/// Returns a message unless it is in no folder, because it was deleted or is being moved.
fn visible(tx: &Transaction<'_>, message_id: i64) -> Result<Option<Hit>> {
    let hit = tx
        .prepare_cached(
            "SELECT received_at, subject FROM messages
             WHERE id = ?1 AND EXISTS (SELECT 1 FROM placements WHERE message_id = ?1)",
        )?
        .query_row([message_id], |row| {
            Ok(Hit {
                message_id,
                received_at: row.get(0)?,
                subject: row.get(1)?,
            })
        });
    Ok(hit.optional()?)
}

/// Replaces what the index knows about a message by what the database has now. The index cannot
/// change only a part, so `body` is lost if it is not passed again.
pub(crate) fn index(tx: &Transaction<'_>, message_id: i64, body: Option<&Words>) -> Result<()> {
    let headers = "SELECT subject, from_json, to_json, cc_json FROM messages WHERE id = ?1";
    let (subject, from, to, cc) = tx.prepare_cached(headers)?.query_row([message_id], |row| {
        let column = |index| row.get::<_, Option<String>>(index);
        Ok((column(0)?, column(1)?, column(2)?, column(3)?))
    })?;
    let recipients = [to, cc].map(|json| addresses(json.as_deref())).join("\n");

    let mut filenames = tx.prepare_cached(
        "SELECT filename FROM attachments WHERE message_id = ?1 AND filename IS NOT NULL ORDER BY id",
    )?;
    let filenames = filenames.query_map([message_id], |row| row.get::<_, String>(0))?;
    // Two line breaks, so that the end of one name is not joined with the next.
    let filenames = filenames
        .collect::<rusqlite::Result<Vec<_>>>()?
        .join("\n\n");

    tx.prepare_cached(
        "INSERT OR REPLACE INTO search_index
             (rowid, subject, sender, recipients, body, attachments)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute(params![
        message_id,
        Words::new(subject.as_deref().unwrap_or_default()).0,
        Words::new(&addresses(from.as_deref())).0,
        Words::new(&recipients).0,
        body.map(|words| words.0.as_str()).unwrap_or_default(),
        Words::new(&filenames).0,
    ])?;
    Ok(())
}

/// The names and addresses of a list like `[{"name": "A", "email": "a@example.com"}]`.
fn addresses(json: Option<&str>) -> String {
    let list: Value = json
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default();
    let mut text = String::new();
    for address in list.as_array().into_iter().flatten() {
        for part in ["name", "email"] {
            if let Some(part) = address[part].as_str() {
                text.push_str(part);
                text.push_str("\n\n");
            }
        }
    }
    text
}

/// Translates what the user typed to the syntax of FTS5. Returns `None` if there is nothing to
/// search for.
fn expression(query: &str) -> Option<String> {
    let mut terms = Vec::new();
    for part in query.split_whitespace() {
        let mut found = Vec::new();
        runs(part, |run| found.push(run));
        let Some(last) = found.pop() else {
            continue; // Only punctuation.
        };
        // What was typed without spaces must also be next to each other in the message.
        let mut words = String::new();
        for run in found {
            run.write_words(&mut words, true);
        }
        // The text can go on after what was typed.
        last.write_words(&mut words, false);
        let prefix = if last.has_pairs() { "" } else { "*" };
        terms.push(format!("\"{}\"{prefix}", words.trim_end()));
        if terms.len() == MAX_TERMS {
            break;
        }
    }
    (!terms.is_empty()).then(|| terms.join(" AND "))
}

/// Characters that belong together.
struct Run {
    text: String,
    is_cjk: bool,
}

impl Run {
    fn has_pairs(&self) -> bool {
        self.is_cjk && self.text.chars().nth(1).is_some()
    }

    /// Appends the words, each followed by a space. `is_complete` says whether the run ends here,
    /// which is recorded by its last character.
    fn write_words(&self, words: &mut String, is_complete: bool) {
        if !self.has_pairs() {
            words.push_str(&self.text);
            words.push(' ');
            return;
        }
        let following = self.text.chars().skip(1).map(Some).chain([None]);
        for (c, next) in self.text.chars().zip(following) {
            if next.is_some() || is_complete {
                words.push(c);
                words.extend(next);
                words.push(' ');
            }
        }
    }
}

/// Splits text into runs, in which different ways to write the same thing are made equal: case,
/// accents, and the width of characters.
fn runs(text: &str, mut found: impl FnMut(Run)) {
    let chars = text
        .chars()
        .take(MAX_CHARS)
        .nfkd()
        .filter(|&c| !is_ignored(c))
        .flat_map(char::to_lowercase)
        // Only used at the end of words, which an incomplete word does not have.
        .map(|c| if c == 'ς' { 'σ' } else { c })
        .filter(|&c| !is_ignored(c))
        .nfc();
    let mut run = Run {
        text: String::new(),
        is_cjk: false,
    };
    let mut flush = |run: &mut Run| {
        if !run.text.is_empty() {
            let text = std::mem::take(&mut run.text);
            found(Run { text, ..*run });
        }
    };
    // Spaces after the run, and how many of them are line breaks.
    let (mut spaces, mut breaks) = (0, 0);
    for c in chars {
        let is_cjk = is_cjk(c);
        if is_cjk || c.is_alphanumeric() || is_combining_mark(c) {
            // Mail programs break long lines. Chinese does not have spaces where that happens, so
            // the characters on both sides can be one word.
            let is_wrapped = is_cjk && breaks == 1;
            if is_cjk != run.is_cjk || (spaces > 0 && !is_wrapped) {
                flush(&mut run);
            }
            run.is_cjk = is_cjk;
            run.text.push(c);
            (spaces, breaks) = (0, 0);
        } else if c.is_whitespace() {
            spaces += 1;
            breaks += usize::from(c == '\n');
        } else {
            flush(&mut run);
            (spaces, breaks) = (0, 0);
        }
    }
    flush(&mut run);
}

/// Accents that are written on top of a letter, and characters that show nothing. The marks of
/// Japanese and of Indian scripts make another letter, so they are not here.
fn is_ignored(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}'
        // Vowels in Hebrew and Arabic, which are usually left out.
        | '\u{591}'..='\u{5bd}' | '\u{5bf}' | '\u{5c1}'..='\u{5c2}' | '\u{5c4}'..='\u{5c5}'
        | '\u{5c7}' | '\u{640}' | '\u{64b}'..='\u{65f}' | '\u{670}'
        | '\u{ad}' | '\u{61c}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' | '\u{e0100}'..='\u{e01ef}')
}

/// Letters of scripts in which words are not separated, and of Korean, where they have endings.
fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{1100}'..='\u{11ff}' // Hangul
        | '\u{3005}'..='\u{3007}' | '\u{3021}'..='\u{3029}' | '\u{3038}'..='\u{303c}'
        | '\u{3041}'..='\u{309f}' | '\u{30a1}'..='\u{30fa}' | '\u{30fc}'..='\u{30ff}' // Kana
        | '\u{3105}'..='\u{312f}' | '\u{31a0}'..='\u{31bf}' // Bopomofo
        | '\u{31f0}'..='\u{31ff}'
        | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' // Han
        | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}'
        | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3fffd}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_split_into_words() {
        for (text, expected) in [
            ("中文邮件", "中文 文邮 邮件 件"),
            ("件", "件"),
            ("第3季度", "第 3 季度 度"),
            ("iPhone手机", "iphone 手机 机"),
            ("会议，通知", "会议 议 通知 知"),
            ("メール が", "メー ール ル が"),
            ("ﾒｰﾙ", "メー ール ル"),
            ("ガ か\u{3099}", "ガ が"),
            ("회의는", "회의 의는 는"),
            ("𰻝𰻝面", "𰻝𰻝 𰻝面 面"),
            ("Ｆｕｌｌ ①", "full 1"),
            ("Crème BRÛLÉE İstanbul", "creme brulee istanbul"),
            ("Cre\u{301}me", "creme"),
            ("ΟΔΟΣ οδός", "οδοσ οδοσ"),
            ("हिन्दी", "हिन्दी"),
            ("soft\u{ad}hyphen 中\u{200b}文", "softhyphen 中文 文"),
            ("don't a.b@example.com x_1", "don t a b example com x 1"),
            // Broken lines, as opposed to paragraphs and lists.
            ("今天\r\n下午", "今天 天下 下午 午"),
            ("今天\n\n下午", "今天 天 下午 午"),
            ("今天 下午", "今天 天 下午 午"),
            ("long\nline", "long line"),
            ("\"*() -:^ 👍\0", ""),
        ] {
            assert_eq!(Words::new(text).0.trim_end(), expected, "{text:?}");
        }
    }

    #[test]
    fn long_text_is_cut() {
        let words = Words::new(&"a ".repeat(MAX_CHARS));
        assert_eq!(words.0.len(), MAX_CHARS);
    }

    #[test]
    fn queries_are_translated() {
        for (query, expected) in [
            ("件", Some("\"件\"*")),
            ("邮件", Some("\"邮件\"")),
            ("中文邮件", Some("\"中文 文邮 邮件\"")),
            ("Meet", Some("\"meet\"*")),
            ("项目 meet", Some("\"项目\" AND \"meet\"*")),
            ("会议,通知", Some("\"会议 议 通知\"")),
            ("第3季", Some("\"第 3 季\"*")),
            (
                "a OR \"b\" NOT",
                Some("\"a\"* AND \"or\"* AND \"b\"* AND \"not\"*"),
            ),
            ("subject:x*", Some("\"subject x\"*")),
            (" \" - ", None),
            ("", None),
        ] {
            assert_eq!(expression(query).as_deref(), expected, "{query:?}");
        }
    }
}
