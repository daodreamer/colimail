//! How long the interface waits in a mailbox with 500,000 messages.
//!
//! ```sh
//! cargo bench -p mail-store --bench large_mailbox -- <directory>
//! ```
//!
//! The first run fills the directory with made-up messages, which takes minutes. Later runs use them
//! again, so delete the directory after changing the schema, the index or this program. Choose one
//! on the kind of disk that matters. With `reading`, `saving` or `sorting` after the directory, only
//! that part is measured.

use std::{
    env, fs,
    hint::black_box,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use fastrand::Rng;
use mail_store::{
    Result, Secret, SecretError, SecretStore, Store, Transaction, addresses,
    bodies::{self, NewAttachment, NewBody},
    folders,
    messages::{self, NewMessage, Rows},
    read_all,
    search::{Terms, Words, search, utf16_places},
    sorting::{Kind, Section, choose_sender, set_kind},
};

const MESSAGES: u32 = 500_000;
/// The share of messages that were opened, so that their text is indexed: one in this many.
const OPENED: u32 = 5;
const BATCH: u32 = 500;
/// Servers do not send the history faster than this.
const BETWEEN_BATCHES: Duration = Duration::from_millis(250);
const PAGE: usize = 50;
/// How many results the interface asks for (`MAX_FOUND` in the engine).
const FOUND: usize = 10_001;
const ROUNDS: usize = 100;
/// How many messages are marked as read, as in a mailbox that was neglected for years.
const NEGLECTED: usize = 50_000;
const NOW: i64 = 1_800_000_000;
/// About six years for all messages.
const SECONDS_BETWEEN: i64 = 400;

/// Account 1 is like Gmail: everything is in `ALL`, and some of it also in `INBOX`.
const INBOX: i64 = 1;
const ALL: i64 = 2;
const OTHER_INBOX: i64 = 3;

/// Of people who are only in lists of recipients.
const ADDRESSES: u32 = 100_000;
/// How many people of one message count (`MAX_PEOPLE` in `addresses.rs`).
const IN_LIST: u32 = 50;

const ADDRESS_TARGET: Duration = Duration::from_millis(50);
const LIST_TARGET: Duration = Duration::from_millis(50);
const SEARCH_TARGET: Duration = Duration::from_millis(300);

/// Nothing here is secret, and the key has to survive until the next run.
struct KeyInDirectory(PathBuf);

impl SecretStore for KeyInDirectory {
    fn get(&self, _: &str) -> std::result::Result<Option<Secret>, SecretError> {
        Ok(fs::read(&self.0).ok().map(Secret::new))
    }

    fn set(&self, _: &str, value: &[u8]) -> std::result::Result<(), SecretError> {
        fs::write(&self.0, value).expect("the directory is writable");
        Ok(())
    }

    fn delete(&self, _: &str) -> std::result::Result<(), SecretError> {
        unreachable!()
    }
}

/// Words with the frequencies of a real language, where the second one is half as common as the
/// first, the third a third, and so on.
struct Language {
    chinese: Vec<String>,
    english: Vec<String>,
    names: Vec<(String, String)>,
}

fn pick<'a, T>(rng: &mut Rng, items: &'a [T]) -> &'a T {
    let rank = (rng.f64() * (items.len() as f64).ln()).exp() as usize;
    &items[rank.min(items.len()) - 1]
}

impl Language {
    fn new() -> Self {
        let mut rng = Rng::with_seed(1);
        let mut characters: Vec<char> = ('\u{4e00}'..='\u{9fa5}').collect();
        rng.shuffle(&mut characters);
        characters.truncate(3500);
        let chinese = (0..30_000).map(|rank| {
            let length = if rank < 50 { 1 } else { rng.usize(2..=3) };
            (0..length).map(|_| *pick(&mut rng, &characters)).collect()
        });
        let chinese: Vec<String> = chinese.collect();
        let mut english_word = || -> String {
            let syllables = rng.usize(1..=4);
            let syllable = |_| {
                let consonant = *pick(&mut rng, b"tnsrhldcmfpgwybvkxjqz") as char;
                [consonant, *pick(&mut rng, b"eaoiu") as char]
            };
            (0..syllables).flat_map(syllable).collect()
        };
        let english: Vec<_> = (0..50_000).map(|_| english_word()).collect();
        let names = (0..5000).map(|number| {
            let name = if rng.bool() {
                (0..3).map(|_| *pick(&mut rng, &characters)).collect()
            } else {
                format!(
                    "{} {}",
                    rng.choice(&english).unwrap(),
                    rng.choice(&english).unwrap()
                )
            };
            let host = rng.usize(0..500);
            (name, format!("person{number}@host{host}.example"))
        });
        Self {
            names: names.collect(),
            chinese,
            english,
        }
    }

    fn text(&self, rng: &mut Rng, words: usize) -> String {
        let is_chinese = rng.u32(..5) < 3;
        let mut text = String::new();
        for _ in 0..words {
            if is_chinese && rng.u32(..20) > 0 {
                text.push_str(pick(rng, &self.chinese));
                if rng.u32(..8) == 0 {
                    text.push('，');
                }
            } else {
                text.push(' ');
                text.push_str(pick(rng, &self.english));
                text.push(' ');
            }
        }
        text
    }

    fn message(&self, number: u32) -> NewMessage {
        let mut rng = Rng::with_seed(u64::from(number));
        let person = |rng: &mut Rng| {
            let (name, email) = pick(rng, &self.names);
            format!(r#"[{{"name":"{name}","email":"{email}"}}]"#)
        };
        let words = rng.usize(2..=10);
        NewMessage {
            uid: MESSAGES - number,
            gm_msgid: (!is_other(number)).then(|| u64::from(number) + 1),
            message_id_header: Some(format!("{number}@mail.example")),
            // Half of them are answers to one of the last 1,000 messages of the same account.
            in_reply_to: rng.bool().then(|| {
                let parent = number + rng.u32(1..200) * 5;
                format!("{parent}@mail.example")
            }),
            subject: Some(self.text(&mut rng, words)),
            from_json: Some(person(&mut rng)),
            to_json: Some(r#"[{"name":"Me","email":"me@example.com"}]"#.to_owned()),
            cc_json: (rng.u32(..4) == 0).then(|| person(&mut rng)),
            received_at: NOW - i64::from(number) * SECONDS_BETWEEN,
            size: rng.u32(2_000..100_000),
            ..NewMessage::default()
        }
    }

    fn body(&self, number: u32) -> NewBody {
        let mut rng = Rng::with_seed(u64::from(number) << 32);
        let words = (rng.f64() * 4.0 + 3.0).exp() as usize; // 20 to 1100
        let text = self.text(&mut rng, words);
        let has_attachments = rng.u32(..5) == 0;
        let attachment = || NewAttachment {
            part_path: "2".to_owned(),
            filename: Some(format!("{}.pdf", pick(&mut rng, &self.chinese))),
            mime_type: "application/pdf".to_owned(),
            size: 1,
            content_id: None,
            is_inline: false,
        };
        NewBody {
            attachments: has_attachments.then(attachment).into_iter().collect(),
            blob_key: format!("{number:032x}"),
            blob_size: 1,
            preview: Some(text.chars().take(200).collect()),
            has_attachments,
            words: Words::new(&text),
            ..NewBody::default()
        }
    }
}

/// Later than all messages were received.
const OPENED_AT: i64 = u32::MAX as i64;

/// Messages are numbered from new to old, which is the order in which they are synced.
fn is_other(number: u32) -> bool {
    number.is_multiple_of(5)
}

async fn fill(store: &Store, language: &Arc<Language>) -> Result<()> {
    store
        .write(|tx| {
            tx.execute_batch(
                "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                     imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                 VALUES (1, 'me@example.com', 'gmail', 'oauth', 'h', 993, 'tls', 'h', 465, 'tls',
                         'active', 0),
                        (2, 'other@example.com', 'other', 'password', 'h', 993, 'tls', 'h', 465,
                         'tls', 'active', 0);
                 INSERT INTO folders (id, account_id, remote_name, display_name)
                 VALUES (1, 1, 'INBOX', 'Inbox'), (2, 1, 'All', 'All'), (3, 2, 'INBOX', 'Inbox');",
            )?;
            Ok(())
        })
        .await?;
    let start = Instant::now();
    for folder in [INBOX, OTHER_INBOX, ALL] {
        let is_here = |number: &u32| match folder {
            INBOX => !is_other(*number) && number.is_multiple_of(3),
            OTHER_INBOX => is_other(*number),
            _ => !is_other(*number),
        };
        let numbers: Vec<_> = (0..MESSAGES).filter(is_here).collect();
        for batch in numbers.chunks(BATCH as usize) {
            let batch: Vec<_> = batch.iter().map(|n| language.message(*n)).collect();
            let account = if folder == OTHER_INBOX { 2 } else { 1 };
            let save = move |tx: &Transaction<'_>| {
                for message in &batch {
                    messages::save(tx, account, folder, message)?;
                }
                Ok(())
            };
            store.write(save).await?;
        }
    }
    println!("saving all messages took {:.0?}", start.elapsed());
    fill_addresses(store, language).await?;

    let start = Instant::now();
    let mut numbers: Vec<_> = (0..MESSAGES).step_by(OPENED as usize).collect();
    // `is_other` has the same period.
    numbers.iter_mut().for_each(|n| *n += *n / OPENED % OPENED);
    Rng::with_seed(2).shuffle(&mut numbers);
    for batch in numbers.chunks(100) {
        let bodies: Vec<_> = batch.iter().map(|n| (*n, language.body(*n))).collect();
        let save = move |tx: &Transaction<'_>| {
            for (number, body) in &bodies {
                let id = "SELECT message_id FROM placements WHERE uid = ?1 AND folder_id IN (2, 3)";
                let id = tx
                    .prepare_cached(id)?
                    .query_row([MESSAGES - number], |row| row.get(0))?;
                bodies::save(tx, id, body, OPENED_AT)?;
            }
            Ok(())
        };
        store.write(save).await?;
    }
    println!("saving all texts took {:.0?}", start.elapsed());
    Ok(())
}

/// Adds messages that were sent to many people, to a folder that is not measured.
async fn fill_addresses(store: &Store, language: &Language) -> Result<()> {
    let start = Instant::now();
    let mut rng = Rng::with_seed(5);
    let messages: Vec<_> = (0..ADDRESSES / IN_LIST)
        .map(|number| {
            let people: Vec<_> = (0..IN_LIST)
                .map(|n| {
                    let name = if rng.bool() {
                        pick(&mut rng, &language.chinese).clone()
                    } else {
                        let words = [
                            pick(&mut rng, &language.english),
                            pick(&mut rng, &language.english),
                        ];
                        format!("{} {}", words[0], words[1])
                    };
                    let user = pick(&mut rng, &language.english);
                    let id = number * IN_LIST + n;
                    let host = rng.u32(..5000);
                    format!(r#"{{"name":"{name}","email":"{user}.{id}@office{host}.example"}}"#)
                })
                .collect();
            NewMessage {
                uid: number + 1,
                from_json: Some(r#"[{"name":"List","email":"list@lists.example"}]"#.to_owned()),
                to_json: Some(format!("[{}]", people.join(","))),
                received_at: NOW - i64::from(number) * SECONDS_BETWEEN,
                size: 1,
                ..NewMessage::default()
            }
        })
        .collect();
    for batch in messages.chunks(100) {
        let batch = batch.to_vec();
        let save = move |tx: &Transaction<'_>| {
            tx.execute(
                "INSERT OR IGNORE INTO folders (id, account_id, remote_name, display_name)
                 VALUES (5, 2, 'Lists', 'Lists')",
                [],
            )?;
            for message in &batch {
                messages::save(tx, 2, 5, message)?;
            }
            Ok(())
        };
        store.write(save).await?;
    }
    println!("saving {ADDRESSES} addresses took {:.0?}", start.elapsed());
    Ok(())
}

async fn suggestions(store: &Store, language: &Language) -> Result<Vec<Duration>> {
    let mut rng = Rng::with_seed(6);
    let mut all = Vec::new();
    for kind in [
        "one letter",
        "two letters",
        "one character",
        "a name",
        "an address",
        "a provider",
        "nobody",
    ] {
        let name = format!("suggesting: {kind}");
        let times = measure(&name, ROUNDS, async |_| {
            let letter = char::from(*pick(&mut rng, b"tnsrhldcmfpgwybvkxjqz"));
            let text = match kind {
                "one letter" => letter.to_string(),
                "two letters" => format!("{letter}e"),
                "one character" => pick(&mut rng, &language.chinese).chars().take(1).collect(),
                "a name" => pick(&mut rng, &language.names).0.clone(),
                "an address" => pick(&mut rng, &language.names).1.clone(),
                "a provider" => "@office".to_owned(),
                _ => format!("zzzz{letter}"),
            };
            store
                .read(move |tx| addresses::find(tx, &text, 1, &[], NOW, 8))
                .await
        });
        all.extend(times.await?);
    }
    Ok(all)
}

/// Measures `work` and prints the result. Returns all times.
async fn measure<T>(
    name: &str,
    rounds: usize,
    mut work: impl AsyncFnMut(usize) -> Result<T>,
) -> Result<Vec<Duration>> {
    let mut times = Vec::new();
    for round in 0..rounds {
        let start = Instant::now();
        work(round).await?;
        times.push(start.elapsed());
    }
    let mut sorted = times.clone();
    println!(
        "{name:<34} p50 {:>8.1?}  p95 {:>8.1?}  max {:>8.1?}",
        percentile(&mut sorted, 50),
        percentile(&mut sorted, 95),
        percentile(&mut sorted, 100),
    );
    Ok(times)
}

fn percentile(times: &mut [Duration], percent: usize) -> Duration {
    times.sort();
    times[(times.len() * percent).div_ceil(100).max(1) - 1]
}

/// What the interface reads for one page of a folder: the rows and how many there are.
async fn page(
    store: &Store,
    folders: &'static [i64],
    section: Section,
    kind: Rows,
    offset: usize,
) -> Result<usize> {
    let rows_and_total = store
        .read(move |tx| {
            let mut total = 0;
            for folder in folders {
                total += messages::count(tx, *folder, section, kind)?;
            }
            Ok((
                messages::list(tx, folders, section, kind, offset, PAGE)?,
                total,
            ))
        })
        .await?;
    let (rows, total) = rows_and_total;
    let total = total as usize;
    assert!(offset >= total || !rows.is_empty());
    Ok(total)
}

/// Scrolls through a folder, or jumps to random places in it, as dragging the scroll bar does.
async fn list(
    store: &Store,
    name: &str,
    folders: &'static [i64],
    section: Section,
    kind: Rows,
) -> Result<Vec<Duration>> {
    let total = page(store, folders, section, kind, 0).await?;
    let mut times = measure(&format!("{name}, scrolling"), ROUNDS, async |round| {
        page(store, folders, section, kind, round * PAGE).await
    })
    .await?;
    let mut rng = Rng::with_seed(3);
    let random = measure(&format!("{name}, anywhere"), ROUNDS, async |_| {
        page(store, folders, section, kind, rng.usize(..total)).await
    })
    .await?;
    times.extend(random);
    let end = measure(
        &format!("{name}, the oldest page"),
        ROUNDS / 10,
        async |_| page(store, folders, section, kind, total.saturating_sub(PAGE)).await,
    )
    .await?;
    times.extend(end);
    Ok(times)
}

async fn all_lists(store: &Store) -> Result<Vec<Duration>> {
    let mut times = Vec::new();
    for (kind, name) in [
        (Rows::Messages, "messages"),
        (Rows::Conversations, "conversations"),
    ] {
        println!("{name}:");
        times.extend(list(store, "inbox", &[INBOX], Section::Everything, kind).await?);
        times.extend(list(store, "all mail", &[ALL], Section::Everything, kind).await?);
        // More than the inboxes have: everything, from two folders.
        times.extend(
            list(
                store,
                "folders together",
                &[ALL, OTHER_INBOX],
                Section::Everything,
                kind,
            )
            .await?,
        );
    }
    Ok(times)
}

async fn searches(store: &Store, language: &Language) -> Result<Vec<Duration>> {
    let mut rng = Rng::with_seed(4);
    let chinese = &language.chinese;
    let common: Vec<_> = chinese[..10].to_vec();
    let characters: Vec<String> = chinese[50..]
        .iter()
        .flat_map(|w| w.chars().take(1))
        .map(String::from)
        .collect();
    let mut queries: Vec<(&str, Option<i64>, Vec<String>)> = Vec::new();
    let mut add = |name, account, query: &mut dyn FnMut(&mut Rng) -> String| {
        let queries_of_kind = (0..ROUNDS).map(|_| query(&mut rng)).collect();
        queries.push((name, account, queries_of_kind));
    };
    let letter = |rng: &mut Rng| pick(rng, b"tnsrhldcmfpgwybvkxjqz").to_owned();
    add("one very common character", None, &mut |rng| {
        rng.choice(&common).unwrap().clone()
    });
    add("one character", None, &mut |rng| {
        rng.choice(&characters).unwrap().clone()
    });
    add("one letter", None, &mut |rng| {
        char::from(letter(rng)).to_string()
    });
    add("two letters", None, &mut |rng| {
        format!("{}e", char::from(letter(rng)))
    });
    add("very common words", None, &mut |rng| {
        pick(rng, &language.english[..10]).clone()
    });
    add("in every message", None, &mut |_| {
        "me@example.com".to_owned()
    });
    add("in every message, one account", Some(2), &mut |_| {
        "me@example.com".to_owned()
    });
    add("one word", None, &mut |rng| {
        pick(rng, &chinese[50..]).clone()
    });
    add("two words", None, &mut |rng| {
        format!(
            "{} {}",
            pick(rng, &chinese[50..]),
            pick(rng, &chinese[50..])
        )
    });
    add("a common and a rare word", None, &mut |rng| {
        format!("example {}", rng.choice(&chinese[5000..]).unwrap())
    });
    add("a whole subject", None, &mut |rng| {
        language.message(rng.u32(..MESSAGES)).subject.unwrap()
    });
    add("a person", None, &mut |rng| {
        pick(rng, &language.names).0.clone()
    });
    add("an address", None, &mut |rng| {
        pick(rng, &language.names).1.clone()
    });
    add("nothing", None, &mut |rng| format!("zzzz{}", rng.u32(..)));

    let mut all = Vec::new();
    for (name, account, queries) in queries {
        let times = measure(name, ROUNDS, async |round| {
            let query = queries[round].clone();
            store
                .read(move |tx| {
                    let found = search(tx, account, &query, FOUND)?;
                    let page = &found[..found.len().min(PAGE)];
                    for id in page {
                        messages::folders(tx, *id)?;
                    }
                    let rows = messages::rows(tx, page)?;
                    let terms = Terms::new(&query);
                    for row in &rows {
                        for text in [&row.subject, &row.from_json, &row.to_json, &row.preview] {
                            let text = text.as_deref().unwrap_or_default();
                            black_box(utf16_places(text, &terms.find(text)));
                        }
                    }
                    Ok(rows)
                })
                .await
        });
        all.extend(times.await?);
    }
    Ok(all)
}

/// What every sync does in a folder where nothing has changed, and the regular comparison.
async fn sync(store: &Store) -> Result<()> {
    measure("count", 20, async |_| {
        store
            .read(|tx| messages::count(tx, ALL, Section::Everything, Rows::Messages))
            .await
    })
    .await?;
    measure("10,000 UIDs", 20, async |round| {
        let top = MESSAGES - round as u32 * 10_000;
        store
            .read(move |tx| messages::uids_up_to(tx, ALL, top, 10_000))
            .await
    })
    .await?;
    // The slowest case: all downloaded messages have to be added up.
    measure("next to download", 20, async |_| {
        store
            .read(|tx| bodies::next_missing(tx, 1, i64::MAX, OPENED_AT, |_| false))
            .await
    })
    .await?;
    measure("orphans", 20, async |_| {
        store
            .write(|tx| messages::remove_orphans(tx, 1, 1000))
            .await
    })
    .await?;
    Ok(())
}

/// Marks many messages as read, while the interface shows the list and new messages are saved.
async fn reading(store: &Arc<Store>) -> Result<Vec<Duration>> {
    println!("\nmarking {NEGLECTED} messages as read:");
    measure("asking, for all of them", 10, async |_| {
        store
            .read(|tx| read_all::unread(tx, &[ALL], Section::Everything))
            .await
    })
    .await?;
    let mut unread = store
        .read(|tx| read_all::unread(tx, &[ALL], Section::Everything))
        .await?;
    unread.messages.truncate(NEGLECTED);
    let start = Instant::now();
    store
        .write(move |tx| read_all::plan(tx, &unread.messages))
        .await?;
    println!("planning: {:.1?}", start.elapsed());

    let marking = tokio::spawn({
        let store = Arc::clone(store);
        async move {
            let (start, mut steps) = (Instant::now(), Vec::new());
            loop {
                let step = Instant::now();
                let done = store.write(|tx| read_all::step(tx, NOW)).await.unwrap();
                if done.is_none() {
                    return (start.elapsed(), steps);
                }
                steps.push(step.elapsed());
            }
        }
    });
    let (mut lists, mut others) = (Vec::new(), Vec::new());
    while !marking.is_finished() {
        let start = Instant::now();
        page(store, &[ALL], Section::Everything, Rows::Conversations, 0).await?;
        lists.push(start.elapsed());
        // The time that one new message waits for its turn.
        let start = Instant::now();
        store
            .write(|tx| {
                let update = "UPDATE folders SET last_reconciled_at = ?1 WHERE id = ?2";
                tx.execute(update, [NOW, OTHER_INBOX])?;
                Ok(())
            })
            .await?;
        others.push(start.elapsed());
    }
    let (total, mut steps) = marking.await.unwrap();
    println!("all of them: {total:.1?}, in {} steps", steps.len());
    for (name, times) in [
        ("one step", &mut steps),
        ("the list meanwhile", &mut lists),
        ("another write meanwhile", &mut others),
    ] {
        println!(
            "{name:<34} p50 {:>8.1?}  p95 {:>8.1?}  max {:>8.1?}",
            percentile(times, 50),
            percentile(times, 95),
            percentile(times, 100),
        );
    }
    // Leave the messages as they were for the next run.
    store
        .write(|tx| {
            tx.execute("DELETE FROM operations", [])?;
            let undo = "UPDATE placements SET seen = server_seen, server_seen = NULL
                        WHERE server_seen IS NOT NULL";
            tx.execute(undo, [])?;
            Ok(())
        })
        .await?;
    Ok(lists)
}

/// Saves new messages in an inbox while nothing else happens, and removes them again.
async fn saving(store: &Store, language: &Arc<Language>) -> Result<()> {
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO folders (id, account_id, remote_name, display_name, role)
                 VALUES (6, 2, 'New', 'New', 'inbox')",
                [],
            )?;
            Ok(())
        })
        .await?;
    measure("saving 500 in an inbox", ROUNDS, async |round| {
        let first = round as u32 * BATCH;
        let message = |offset| NewMessage {
            uid: MESSAGES + first + offset,
            gm_msgid: None,
            message_id_header: None,
            ..language.message(first + offset)
        };
        let batch: Vec<_> = (1..=BATCH).map(message).collect();
        store
            .write(move |tx| {
                for message in &batch {
                    messages::save(tx, 2, 6, message)?;
                }
                Ok(())
            })
            .await
    })
    .await?;
    store
        .write(|tx| {
            tx.execute("DELETE FROM folders WHERE id = 6", [])?;
            messages::remove_orphans(tx, 2, usize::MAX)
        })
        .await?;
    Ok(())
}

/// Sorts half of the conversations of two large inboxes into the promotions, and lists both halves
/// and all of it. Leaves the messages as they were for the next run.
async fn sorting(store: &Store, language: &Arc<Language>) -> Result<Vec<Duration>> {
    println!("\npromotions:");
    let start = Instant::now();
    store
        .write(|tx| {
            let update = "UPDATE folders SET role = 'inbox' WHERE id IN (?1, ?2)";
            Ok(tx.execute(update, [ALL, OTHER_INBOX])?)
        })
        .await?;
    println!("making inboxes of them: {:.1?}", start.elapsed());

    let ids: Vec<(i64, i64)> = store
        .read(|tx| {
            let mut statement =
                tx.prepare("SELECT id, thread_id FROM messages ORDER BY id DESC")?;
            let ids = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(ids.collect::<std::result::Result<_, _>>()?)
        })
        .await?;
    let batches: Vec<Vec<_>> = ids.chunks(BATCH as usize).map(<[_]>::to_vec).collect();
    let start = Instant::now();
    measure("sorting 500 messages", batches.len(), async |round| {
        let batch = batches[round].clone();
        store
            .write(move |tx| {
                for (id, thread) in batch {
                    let kind = if thread % 2 == 0 {
                        Kind::Promotion
                    } else {
                        Kind::Other
                    };
                    set_kind(tx, id, kind, 1)?;
                }
                Ok(())
            })
            .await
    })
    .await?;
    println!("all of them: {:.1?}", start.elapsed());

    let mut times = Vec::new();
    for (kind, name) in [
        (Rows::Messages, "messages"),
        (Rows::Conversations, "conversations"),
    ] {
        println!("{name}:");
        for (folders, name) in [
            (&[ALL][..], "one inbox"),
            (&[ALL, OTHER_INBOX], "two inboxes"),
        ] {
            for (section, part) in [
                (Section::Main, "main"),
                (Section::Promotions, "promotions"),
                (Section::Everything, "both"),
            ] {
                let mut total = 0;
                for folder in folders {
                    let count =
                        move |tx: &Transaction<'_>| messages::count(tx, *folder, section, kind);
                    total += store.read(count).await?;
                }
                println!("{name}, {part}: {total} rows");
                let name = format!("{name}, {part}");
                times.extend(list(store, &name, folders, section, kind).await?);
            }
        }
    }
    measure("unread in the inboxes", 20, async |_| {
        store
            .read(|tx| folders::unread_in_inboxes(tx, Section::Main))
            .await
    })
    .await?;
    saving(store, language).await?;
    // The sender with the most messages.
    let sender: String = store
        .read(|tx| {
            let query = "SELECT sender_address FROM messages WHERE sender_address IS NOT NULL
                GROUP BY sender_address ORDER BY count(*) DESC LIMIT 1";
            Ok(tx.query_row(query, [], |row| row.get(0))?)
        })
        .await?;
    let count = sender.clone();
    let count: u32 = store
        .read(move |tx| {
            let query = "SELECT count(*) FROM messages WHERE sender_address = ?1";
            Ok(tx.query_row(query, [count], |row| row.get(0))?)
        })
        .await?;
    println!("one sender with {count} messages:");
    measure("choosing for the sender", 20, async |round| {
        let sender = sender.clone();
        let choice = [Some(true), Some(false), None][round % 3];
        store
            .write(move |tx| choose_sender(tx, &sender, choice))
            .await
    })
    .await?;

    store
        .write(|tx| {
            tx.execute("DELETE FROM sorted_senders", [])?;
            tx.execute(
                "UPDATE folders SET role = NULL WHERE id IN (?1, ?2)",
                [ALL, OTHER_INBOX],
            )?;
            tx.execute("UPDATE messages SET kind = NULL, kind_rules = NULL", [])?;
            Ok(())
        })
        .await?;
    Ok(times)
}

/// Grows if the readers never leave the writer a moment to clean it up.
fn log_size(dir: &Path) -> u64 {
    fs::metadata(dir.join("mail.db-wal")).map_or(0, |file| file.len() >> 20)
}

async fn run(dir: &Path, only: Option<&str>) -> Result<bool> {
    let language = Arc::new(Language::new());
    let open = || Store::open(dir, &KeyInDirectory(dir.join("bench.key")));
    let marker = dir.join("bench.filled");
    if !marker.exists() {
        fs::create_dir_all(dir)?;
        let store = open()?;
        fill(&store, &language).await?;
        store.close();
        fs::write(marker, "")?;
    }
    let size = fs::metadata(dir.join("mail.db"))?.len() >> 20;
    println!("database: {size} MB, log: {} MB\n", log_size(dir));

    let start = Instant::now();
    let store = Arc::new(open()?);
    store
        .read(|tx| messages::list(tx, &[INBOX], Section::Everything, Rows::Messages, 0, PAGE))
        .await?;
    println!("opening and the first page: {:.1?}", start.elapsed());
    let start = Instant::now();
    store.read(|tx| search(tx, None, "example", FOUND)).await?;
    println!("first search: {:.1?}\n", start.elapsed());

    match only {
        Some("saving") => {
            saving(&store, &language).await?;
            return Ok(true);
        }
        Some("sorting") => {
            let mut lists = sorting(&store, &language).await?;
            return Ok(percentile(&mut lists, 95) <= LIST_TARGET);
        }
        _ => {}
    }
    let mut while_reading = reading(&store).await?;
    println!();
    if only == Some("reading") {
        return Ok(percentile(&mut while_reading, 95) <= LIST_TARGET);
    }
    let mut lists = all_lists(&store).await?;
    lists.extend(while_reading);
    println!();
    let mut found = searches(&store, &language).await?;
    println!();
    let mut people = suggestions(&store, &language).await?;
    println!();
    sync(&store).await?;

    // The history of another folder is being fetched meanwhile.
    println!("\nduring a sync:");
    let is_done = Arc::new(AtomicBool::new(false));
    let writer = tokio::spawn({
        let (store, language, is_done) = (store.clone(), language.clone(), is_done.clone());
        async move {
            let mut uid = 0;
            let mut batches = Vec::new();
            while !is_done.load(Ordering::Relaxed) {
                let message = |offset| NewMessage {
                    uid: MESSAGES + uid + offset,
                    gm_msgid: None,
                    message_id_header: None,
                    ..language.message(uid + offset)
                };
                let batch: Vec<_> = (1..=BATCH).map(message).collect();
                uid += BATCH;
                let start = Instant::now();
                let save = move |tx: &Transaction<'_>| {
                    tx.execute(
                        "INSERT OR IGNORE INTO folders (id, account_id, remote_name, display_name)
                         VALUES (4, 2, 'Temporary', 'Temporary')",
                        [],
                    )?;
                    for message in &batch {
                        messages::save(tx, 2, 4, message)?;
                    }
                    Ok(())
                };
                store.write(save).await.unwrap();
                batches.push(start.elapsed());
                tokio::time::sleep(BETWEEN_BATCHES).await;
            }
            batches
        }
    });
    lists.extend(all_lists(&store).await?);
    found.extend(searches(&store, &language).await?);
    people.extend(suggestions(&store, &language).await?);
    is_done.store(true, Ordering::Relaxed);
    let mut batches = writer.await.unwrap();
    println!(
        "saving {BATCH} messages: p50 {:.0?}, p95 {:.0?}, {} times",
        percentile(&mut batches, 50),
        percentile(&mut batches, 95),
        batches.len()
    );
    println!("log: {} MB", log_size(dir));
    // Leave the messages as they were for the next run.
    store
        .write(|tx| {
            tx.execute("DELETE FROM folders WHERE id = 4", [])?;
            messages::remove_orphans(tx, 2, usize::MAX)
        })
        .await?;

    lists.extend(sorting(&store, &language).await?);
    let (list, search) = (percentile(&mut lists, 95), percentile(&mut found, 95));
    println!("\nlist p95 {list:.1?} (at most {LIST_TARGET:?})");
    println!("search p95 {search:.1?} (at most {SEARCH_TARGET:?})");
    let people = percentile(&mut people, 95);
    println!("suggesting p95 {people:.1?} (at most {ADDRESS_TARGET:?})");
    Ok(list <= LIST_TARGET && search <= SEARCH_TARGET && people <= ADDRESS_TARGET)
}

fn main() {
    // Cargo adds `--bench`.
    let mut arguments = env::args()
        .skip(1)
        .filter(|argument| !argument.starts_with("--"));
    let dir = arguments
        .next()
        .expect("pass the directory for the database");
    let only = arguments.next();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    if !runtime
        .block_on(run(Path::new(&dir), only.as_deref()))
        .unwrap()
    {
        println!("TOO SLOW");
        std::process::exit(1);
    }
}
