//! Full-text search. Text is split into words here and not in SQLite.
//!
//! Chinese, Japanese and Korean are indexed as overlapping pairs of characters, because finding
//! their words would need a dictionary: `ABCD` becomes `AB BC CD D`, where each letter stands for a
//! character. The single one at the end makes sure that each one can be found by its own prefix.

use std::ops::Range;

use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use unicode_normalization::{
    IsNormalized, UnicodeNormalization,
    char::{canonical_combining_class, is_combining_mark},
    is_nfc_quick,
};

use crate::Result;

/// How much of a text is indexed. Longer texts are attached data that claims to be text.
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
        runs(text, |run| {
            run.words(true, |word, _| {
                words.push_str(word);
                words.push(' ');
            });
        });
        Self(words)
    }
}

/// Returns the IDs of the newest messages that contain every part of `query`, the newest first.
/// Parts are separated by spaces, and the last word of each can be incomplete. The text of messages
/// that were never downloaded is not searched, only what the list shows.
pub fn search(
    tx: &Transaction<'_>,
    account_id: Option<i64>,
    query: &str,
    limit: usize,
) -> Result<Vec<i64>> {
    let Some(expression) = Terms::new(query).expression() else {
        return Ok(Vec::new());
    };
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
             WHERE id = ?1 AND (?2 IS NULL OR account_id = ?2)",
        )?;
        let mut found = Vec::new();
        for message_id in matches {
            let received_at = find
                .query_row(params![message_id, account_id], |row| row.get(0))
                .optional()?;
            found.extend(received_at.map(|received_at: i64| (received_at, message_id)));
        }
        found.sort_unstable_by(|a, b| b.cmp(a));
        for (_, message_id) in found {
            if hits.len() >= limit {
                break;
            }
            if is_visible(tx, message_id)? {
                hits.push(message_id);
            }
        }
    } else {
        let mut newest = tx.prepare_cached(
            "SELECT id FROM messages INDEXED BY messages_by_date
             WHERE ?1 IS NULL OR account_id = ?1
             ORDER BY received_at DESC, id DESC",
        )?;
        let mut newest = newest.query([account_id])?;
        while hits.len() < limit
            && let Some(row) = newest.next()?
        {
            let message_id = row.get(0)?;
            if matches.binary_search(&message_id).is_ok() && is_visible(tx, message_id)? {
                hits.push(message_id);
            }
        }
    }
    Ok(hits)
}

/// The threads with messages of which this is `sender_address`.
pub(crate) fn threads_from(tx: &Transaction<'_>, address: &str) -> Result<Vec<i64>> {
    let words = Words::new(address).0;
    let words = words.trim_end();
    let (matching, expression) = if words.is_empty() {
        // Only punctuation is not in the index.
        ("SELECT id FROM messages WHERE ?2 = ''", String::new())
    } else {
        (
            "SELECT rowid FROM search_index WHERE search_index MATCH ?2",
            format!("sender : \"{words}\""),
        )
    };
    // The same words can be written in another way.
    let mut statement = tx.prepare_cached(&format!(
        "SELECT DISTINCT thread_id FROM messages
         WHERE id IN ({matching}) AND sender_address = ?1 AND thread_id IS NOT NULL"
    ))?;
    let threads = statement.query_map([address, &expression], |row| row.get(0))?;
    Ok(threads.collect::<rusqlite::Result<_>>()?)
}

/// Whether a message is in a folder. Otherwise it was deleted or is being moved.
fn is_visible(tx: &Transaction<'_>, message_id: i64) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM placements WHERE message_id = ?1")?
        .exists([message_id])?)
}

/// Replaces what the index knows about a message by what the database has. The index cannot change
/// only a part, so `body` is lost if it is not passed again.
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

/// What the user searches for: parts that all have to be in a message, in any order.
#[derive(Clone, Debug, Default)]
pub struct Terms(Vec<Phrase>);

/// What was typed without spaces. Its words must also be next to each other in the message.
#[derive(Clone, Debug)]
struct Phrase {
    words: Vec<String>,
    /// Whether the last word can go on after what was typed.
    is_open: bool,
}

impl Terms {
    pub fn new(query: &str) -> Self {
        let parts = query.split_whitespace().filter_map(Phrase::new);
        Self(parts.take(MAX_TERMS).collect())
    }

    /// Translates them to the syntax of FTS5. Returns `None` if there is nothing to search for.
    fn expression(&self) -> Option<String> {
        let phrase = |Phrase { words, is_open }: &Phrase| {
            format!("\"{}\"{}", words.join(" "), if *is_open { "*" } else { "" })
        };
        let phrases: Vec<_> = self.0.iter().map(phrase).collect();
        (!phrases.is_empty()).then(|| phrases.join(" AND "))
    }

    /// Where a text has any of them, as ranges of its bytes, in order and apart from each other.
    /// These are the places where the index finds the same text.
    pub fn find(&self, text: &str) -> Vec<Range<usize>> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let words = PlacedWords::new(text);
        let mut found: Vec<Range<usize>> = Vec::new();
        for phrase in &self.0 {
            found.extend((0..words.ends.len()).filter_map(|first| words.find(phrase, first)));
        }
        found.sort_unstable_by_key(|place| place.start);
        found.dedup_by(|next, last| {
            let is_joined = next.start <= last.end;
            if is_joined {
                last.end = last.end.max(next.end);
            }
            is_joined
        });
        found
    }
}

impl Phrase {
    /// Returns `None` if there is only punctuation.
    fn new(part: &str) -> Option<Self> {
        let mut runs_found = Vec::new();
        runs(part, |run| runs_found.push(run.clone()));
        let last = runs_found.pop()?;
        let mut words = Vec::new();
        for run in runs_found {
            run.words(true, |word, _| words.push(word.to_owned()));
        }
        last.words(false, |word, _| words.push(word.to_owned()));
        Some(Self {
            words,
            is_open: !last.has_pairs(),
        })
    }
}

/// The words of a text, and where each of their characters is written.
#[derive(Default)]
struct PlacedWords {
    text: String,
    places: Vec<Range<usize>>,
    /// Where each word ends in `text` and in `places`.
    ends: Vec<(usize, usize)>,
}

impl PlacedWords {
    fn new(text: &str) -> Self {
        let mut words = Self::default();
        runs(text, |run| {
            run.words(true, |word, places| {
                words.text.push_str(word);
                words.places.extend_from_slice(places);
                words.ends.push((words.text.len(), words.places.len()));
            });
        });
        words
    }

    fn word(&self, index: usize) -> Option<(&str, &[Range<usize>])> {
        let &(end, places_end) = self.ends.get(index)?;
        let (start, places_start) = match index {
            0 => (0, 0),
            _ => self.ends[index - 1],
        };
        Some((
            &self.text[start..end],
            &self.places[places_start..places_end],
        ))
    }

    /// Where the text has the phrase, if that begins with the word at `first`.
    fn find(&self, phrase: &Phrase, first: usize) -> Option<Range<usize>> {
        let (last, others) = phrase.words.split_last()?;
        for (index, expected) in others.iter().enumerate() {
            if self.word(first + index)?.0 != expected {
                return None;
            }
        }
        let (word, places) = self.word(first + others.len())?;
        let is_found = if phrase.is_open {
            word.starts_with(last)
        } else {
            word == last
        };
        // Of a word that goes on, only what was typed.
        let end = places.get(last.chars().count().checked_sub(1)?)?.end;
        is_found.then_some(self.word(first)?.1.first()?.start..end)
    }
}

/// The same places in a text, counted in UTF-16 like in JavaScript.
pub fn utf16_places(text: &str, places: &[Range<usize>]) -> Vec<[u32; 2]> {
    let (mut at, mut count) = (0, 0);
    let mut position = |to: usize| {
        count += text[at..to].encode_utf16().count();
        at = to;
        u32::try_from(count).unwrap_or(u32::MAX)
    };
    let places = places.iter();
    places
        .map(|place| [position(place.start), position(place.end)])
        .collect()
}

/// The words of a text, each after a space, and with every Chinese character as a word of its own.
pub(crate) fn separate_words(text: &str) -> String {
    let mut words = String::new();
    runs(text, |run| {
        if run.is_cjk {
            for c in run.text.chars() {
                words.push(' ');
                words.push(c);
            }
        } else {
            words.push(' ');
            words.push_str(&run.text);
        }
    });
    words
}

/// Characters that belong together.
#[derive(Clone, Default)]
struct Run {
    text: String,
    /// Where each character of `text` comes from.
    places: Vec<Range<usize>>,
    is_cjk: bool,
}

impl Run {
    fn has_pairs(&self) -> bool {
        self.is_cjk && self.text.chars().nth(1).is_some()
    }

    /// Passes on the words, with the places of their characters. `is_complete` says whether the run
    /// ends here, which is recorded by its last character.
    fn words(&self, is_complete: bool, mut found: impl FnMut(&str, &[Range<usize>])) {
        if !self.has_pairs() {
            found(&self.text, &self.places);
            return;
        }
        for (index, (start, c)) in self.text.char_indices().enumerate() {
            let middle = start + c.len_utf8();
            if let Some(next) = self.text[middle..].chars().next() {
                let end = middle + next.len_utf8();
                found(&self.text[start..end], &self.places[index..index + 2]);
            } else if is_complete {
                found(&self.text[start..], &self.places[index..]);
            }
        }
    }
}

/// Splits text into runs, in which different ways to write the same thing are made equal.
fn runs(text: &str, mut found: impl FnMut(&Run)) {
    let mut run = Run::default();
    let mut flush = |run: &mut Run| {
        if !run.text.is_empty() {
            found(run);
            run.text.clear();
            run.places.clear();
        }
    };
    // Spaces after the run, and how many of them are line breaks.
    let (mut spaces, mut breaks) = (0, 0);
    fold_in_place(text, |c, place| {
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
            run.places.push(place);
            (spaces, breaks) = (0, 0);
        } else if c.is_whitespace() {
            spaces += 1;
            breaks += usize::from(c == '\n');
        } else {
            flush(&mut run);
            (spaces, breaks) = (0, 0);
        }
    });
    flush(&mut run);
}

/// Passes on the characters of [`fold`], each with the bytes of `text` that it is made of. What is
/// combined or replaced together also has its place together, like a letter and its accents.
fn fold_in_place(text: &str, mut found: impl FnMut(char, Range<usize>)) {
    let end = text.char_indices().nth(MAX_CHARS);
    let text = end.map_or(text, |(end, _)| &text[..end]);
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let mut end = start + c.len_utf8();
        while let Some((at, next)) = chars.next_if(|&(_, next)| !is_separate(next)) {
            end = at + next.len_utf8();
        }
        if c.is_ascii() && end == start + 1 {
            found(c.to_ascii_lowercase(), start..end);
        } else {
            fold(text[start..end].chars()).for_each(|c| found(c, start..end));
        }
    }
}

/// Whether a text can be split in front of this character without changing what [`fold`] makes of
/// it, and without taking a letter apart.
fn is_separate(c: char) -> bool {
    // Most of them, without looking them up.
    if c.is_ascii() || matches!(c, '\u{4e00}'..='\u{9fff}') {
        return true;
    }
    let is_start =
        |c| canonical_combining_class(c) == 0 && is_nfc_quick([c].into_iter()) == IsNormalized::Yes;
    !is_combining_mark(c) && decompose([c].into_iter()).next().is_some_and(is_start)
}

/// Makes different ways to write the same thing equal: case, accents, and the width of characters.
fn fold(chars: impl Iterator<Item = char>) -> impl Iterator<Item = char> {
    decompose(chars).nfc()
}

fn decompose(chars: impl Iterator<Item = char>) -> impl Iterator<Item = char> {
    chars
        .nfkd()
        .filter(|&c| !is_ignored(c))
        .flat_map(char::to_lowercase)
        // Only used at the end of words, which an incomplete word does not have.
        .map(|c| if c == 'ς' { 'σ' } else { c })
        .filter(|&c| !is_ignored(c))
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
    use unicode_normalization::char::is_public_assigned;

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
            assert_eq!(
                Terms::new(query).expression().as_deref(),
                expected,
                "{query:?}"
            );
        }
    }

    /// Splitting it first must not change what is in the index.
    #[test]
    fn folding_in_place_is_the_same_as_folding_everything() {
        let check = |text: &str| {
            let mut folded = String::new();
            let mut last = 0..0;
            fold_in_place(text, |c, place| {
                folded.push(c);
                assert!(place == last || place.start >= last.end, "{text:?}");
                assert!(!text[place.clone()].is_empty(), "{text:?}");
                last = place;
            });
            assert_eq!(folded, fold(text.chars()).collect::<String>(), "{text:?}");
        };
        let all = || ('\0'..=char::MAX).filter(|&c| is_public_assigned(c) && !is_han(c));
        for c in all() {
            // After a letter, a syllable that can go on, a sign, and in front of an accent.
            check(&format!(
                "a{c}\u{301}가{c}ᆨㅏক{c}\u{9be}か{c}\u{3099}\u{200b}{c}{c}"
            ));
        }
        // Characters that act on each other, in any order.
        let special: Vec<_> = all()
            .filter(|&c| !is_separate(c) || is_nfc_quick([c].into_iter()) != IsNormalized::Yes)
            .chain("aA eßİıﬁ①½㍿ｶﾞ가각각한中文か\n\r👍👩\u{200d}".chars())
            .collect();
        let mut state = 1_u64;
        let mut random = |below: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize % below
        };
        for _ in 0..50_000 {
            let text: String = (0..random(12) + 1)
                .map(|_| special[random(special.len())])
                .collect();
            check(&text);
            Terms::new(&text).find(&text);
        }
    }

    fn is_han(c: char) -> bool {
        matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{20000}'..='\u{323af}')
    }

    #[test]
    fn places_are_in_order_and_do_not_overlap() {
        let found = |query: &str, text: &str| -> Vec<String> {
            let places = Terms::new(query).find(text);
            places
                .into_iter()
                .map(|place| text[place].to_owned())
                .collect()
        };
        assert_eq!(found("b a ab", "xa ab b a"), ["ab", "b", "a"]);
        assert_eq!(found("哈哈", "哈哈哈，哈"), ["哈哈哈"]);
        assert_eq!(found("会议 议通", "会议通知"), ["会议通"]);
        assert!(found("", "a").is_empty() && found("-", "a - b").is_empty());
        assert!(found("a", "").is_empty());
    }
}
