//! Finds messages in a real database, and checks that the index follows every change.

use mail_store::{
    MemorySecretStore, Result, Store, Transaction,
    bodies::{self, Headers, NewAttachment, NewBody},
    folders,
    messages::{self, NewMessage, Rows},
    search::{Terms, Words, search, utf16_places},
    sorting::Section,
};
use serde_json::Value;
use tempfile::TempDir;

struct Fixture {
    store: Store,
    _dir: TempDir,
}

/// Two accounts with the same ID as their folder.
async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    let fixture = Fixture { store, _dir: dir };
    fixture
        .write(|tx| {
            for id in 1..=2 {
                tx.execute_batch(&format!(
                    "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                         imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
                     VALUES ({id}, '{id}@example.com', 'other', 'password', 'h', 993, 'tls', 'h',
                         465, 'tls', 'active', 0);
                     INSERT INTO folders (id, account_id, remote_name, display_name)
                     VALUES ({id}, {id}, 'INBOX', 'Inbox'), ({id}0, {id}, 'Other', 'Other');"
                ))?;
            }
            Ok(())
        })
        .await;
    fixture
}

impl Fixture {
    async fn write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    ) -> T {
        self.store.write(work).await.unwrap()
    }

    async fn save(&self, account: i64, folder: i64, message: NewMessage) {
        self.write(move |tx| messages::save(tx, account, folder, &message))
            .await;
    }

    async fn download(&self, message: i64, body: NewBody) {
        assert!(
            self.write(move |tx| bodies::save(tx, message, &body, 0))
                .await
        );
    }

    async fn search(&self, account: Option<i64>, query: &str, limit: usize) -> Vec<i64> {
        let query = query.to_owned();
        let read = self
            .store
            .read(move |tx| search(tx, account, &query, limit));
        read.await.unwrap()
    }

    async fn find(&self, query: &str) -> Vec<i64> {
        self.search(None, query, 100).await
    }

    async fn assert_finds(&self, message: i64, queries: &[&str]) {
        for query in queries {
            assert_eq!(self.find(query).await, [message], "{query:?}");
        }
    }

    async fn assert_finds_nothing(&self, queries: &[&str]) {
        for query in queries {
            assert!(self.find(query).await.is_empty(), "{query:?}");
        }
    }
}

fn message(uid: u32, subject: &str) -> NewMessage {
    NewMessage {
        uid,
        message_id_header: Some(format!("{uid}@example.com")),
        subject: Some(subject.to_owned()),
        received_at: i64::from(uid),
        ..NewMessage::default()
    }
}

fn body(text: &str, filenames: &[&str]) -> NewBody {
    let attachment = |(index, name): (usize, &&str)| NewAttachment {
        part_path: (index + 2).to_string(),
        filename: Some((*name).to_owned()),
        mime_type: "application/pdf".to_owned(),
        size: 1,
        content_id: None,
        is_inline: false,
    };
    NewBody {
        blob_key: "file".to_owned(),
        blob_size: 1,
        words: Words::new(text),
        attachments: filenames.iter().enumerate().map(attachment).collect(),
        ..NewBody::default()
    }
}

const SENTENCE: &str = "请各部门负责人在本周五下午三点之前提交第四季度的预算报告";

#[tokio::test]
async fn chinese_and_english_are_found() {
    let fixture = fixture().await;
    let found = NewMessage {
        from_json: Some(r#"[{"name":"王小明","email":"wang@corp.example"}]"#.to_owned()),
        to_json: Some(
            r#"[{"email":"to@example.com"},{"name":"Zoë","email":"z@x.org"}]"#.to_owned(),
        ),
        cc_json: Some(r#"[{"name":"李四","email":"li@example.com"}]"#.to_owned()),
        ..message(1, "关于项目会议的通知 Quarterly Meeting")
    };
    fixture.save(1, 1, found).await;
    fixture.save(1, 1, message(2, "Unrelated 其他")).await;
    let text = format!("大家好，\r\n{SENTENCE}。\r\nThe deadline is Friday.");
    fixture
        .download(1, body(&text, &["预算_2026.pdf", "chart.PNG"]))
        .await;

    let long_lines = SENTENCE.replace("下午", "下午\n");
    fixture
        .assert_finds(
            1,
            &[
                // One character: at the beginning, in the middle and at the end of a sentence.
                "关",
                "议",
                "知",
                "告",
                "周",
                // Two characters and more.
                "会议",
                "通知",
                "项目会议",
                SENTENCE,
                &long_lines,
                // English words, their beginnings, and any case.
                "meeting",
                "MEET",
                "quarterly meeting",
                "q",
                "dead fri",
                // Several fields at once.
                "王小明 会议 deadline 预算",
                // People, by name and address.
                "小明",
                "wang@corp.example",
                "wang",
                "corp",
                "zoe",
                "z@x.org",
                "李四",
                // Files.
                "预算_2026.pdf",
                "chart",
                "2026",
            ],
        )
        .await;
    fixture
        .assert_finds_nothing(&[
            "会通",
            "议会",
            "项目通知",
            "eeting",
            "meeting missing",
            "明王",
            "",
            "***",
            "\"",
        ])
        .await;
    // Not syntax.
    fixture
        .assert_finds_nothing(&["subject:nothing", "meeting OR unrelated", "NEAR(会议 通知)"])
        .await;
}

#[tokio::test]
async fn index_follows_every_change() {
    let fixture = fixture().await;
    // The headers could not be read in the first folder.
    let unknown = NewMessage {
        uid: 1,
        gm_msgid: Some(7),
        ..NewMessage::default()
    };
    fixture.save(1, 1, unknown.clone()).await;
    let known = NewMessage {
        gm_msgid: Some(7),
        ..message(1, "标题")
    };
    fixture.save(1, 10, known.clone()).await;
    fixture.assert_finds(1, &["标题"]).await;

    fixture.download(1, body("旧正文", &["old.pdf"])).await;
    fixture.assert_finds(1, &["标题 旧正文 old"]).await;

    // The cache is cleaned up. Everything can still be found.
    fixture.write(|tx| bodies::forget(tx, 1, "file")).await;
    fixture.assert_finds(1, &["标题 旧正文 old"]).await;

    // Downloaded again.
    fixture.download(1, body("新内容", &["new.pdf"])).await;
    fixture.assert_finds(1, &["标题 新内容 new"]).await;
    fixture.assert_finds_nothing(&["旧正", "old"]).await;

    // Gone from the server, but not yet cleaned up.
    let removed = fixture.write(|tx| {
        messages::remove(tx, 1, &[1])?;
        messages::remove(tx, 10, &[1])
    });
    removed.await;
    fixture.assert_finds_nothing(&["标题"]).await;
    // It was only moved.
    fixture.save(1, 10, known).await;
    fixture.assert_finds(1, &["标题 新内容"]).await;

    fixture
        .write(|tx| {
            messages::remove(tx, 10, &[1])?;
            messages::remove_orphans(tx, 1, 10)?;
            let left = "SELECT count(*) FROM search_index WHERE search_index MATCH '标题 OR 新内'";
            let left: u32 = tx.query_row(left, [], |row| row.get(0))?;
            assert_eq!(left, 0);
            tx.execute_batch("INSERT INTO search_index (search_index) VALUES ('integrity-check')")?;
            Ok(())
        })
        .await;
}

/// The whole message has no headers, but another folder claims that there are. The index cannot
/// keep the text while it gets a new subject.
#[tokio::test]
async fn text_is_not_lost_when_headers_arrive_late() {
    let fixture = fixture().await;
    let unknown = NewMessage {
        uid: 1,
        gm_msgid: Some(7),
        ..NewMessage::default()
    };
    fixture.save(1, 1, unknown).await;
    fixture.download(1, body("正文", &[])).await;
    let late = NewMessage {
        gm_msgid: Some(7),
        ..message(1, "Late")
    };
    fixture.save(1, 10, late).await;
    fixture.assert_finds(1, &["正文"]).await;
}

#[tokio::test]
async fn downloaded_headers_are_indexed() {
    let fixture = fixture().await;
    let unknown = NewMessage {
        uid: 1,
        ..NewMessage::default()
    };
    fixture.save(1, 1, unknown).await;
    let body = NewBody {
        headers: Headers {
            subject: Some("迟到的标题".to_owned()),
            ..Headers::default()
        },
        ..body("正文", &[])
    };
    fixture.download(1, body).await;
    fixture.assert_finds(1, &["迟到 正文"]).await;
}

#[tokio::test]
async fn results_are_the_newest_from_new_to_old() {
    let fixture = fixture().await;
    // IDs do not follow the dates, and two messages have the same one.
    for (uid, received_at) in [(1, 30), (2, 10), (3, 20), (4, 20), (5, 40)] {
        let account = if uid == 5 { 2 } else { 1 };
        let message = NewMessage {
            received_at,
            ..message(uid, "news")
        };
        fixture.save(account, account, message).await;
    }
    assert_eq!(fixture.find("news").await, [5, 1, 4, 3, 2]);
    assert_eq!(fixture.search(None, "news", 3).await, [5, 1, 4]);
    assert_eq!(fixture.search(Some(1), "news", 9).await, [1, 4, 3, 2]);
    assert_eq!(fixture.search(Some(2), "news", 9).await, [5]);
}

/// With many matches, the search goes another way. It must find the same.
#[tokio::test]
async fn many_matches_are_found_in_the_same_order() {
    const MESSAGES: u32 = 5000;
    let fixture = fixture().await;
    let received_at = |uid: u32| i64::from(uid * 7919 % MESSAGES / 3);
    fixture
        .write(move |tx| {
            for uid in 1..=MESSAGES {
                let account = if uid % 10 == 0 { 2 } else { 1 };
                let subject = if uid % 4 == 0 { "other" } else { "news" };
                let message = NewMessage {
                    received_at: received_at(uid),
                    ..message(uid, subject)
                };
                messages::save(tx, account, account, &message)?;
            }
            // In no folder.
            messages::remove(tx, 1, &[1, 2, 3])
        })
        .await;
    for account in [None, Some(1), Some(2)] {
        // Saved one after the other, so the IDs are the same as the UIDs.
        let is_expected = |uid: &u32| {
            *uid > 3
                && !uid.is_multiple_of(4)
                && account.is_none_or(|id| (id == 2) == uid.is_multiple_of(10))
        };
        let expected = (1..=MESSAGES).filter(is_expected);
        let mut expected: Vec<_> = expected
            .map(|uid| (received_at(uid), i64::from(uid)))
            .collect();
        expected.sort_by(|a, b| b.cmp(a));

        let expected: Vec<_> = expected.into_iter().map(|(_, id)| id).collect();
        let found = fixture.search(account, "news", MESSAGES as usize).await;
        assert_eq!(found, expected, "{account:?}");
        let found = fixture.search(account, "news", 100).await;
        assert_eq!(found, expected[..100], "{account:?}");
    }
}

#[tokio::test]
async fn folder_is_listed_by_position_from_new_to_old() {
    let fixture = fixture().await;
    for (uid, received_at) in [(1, 30), (2, 10), (3, 20), (4, 20), (5, 40)] {
        let message = NewMessage {
            received_at,
            ..message(uid, &format!("Number {uid}"))
        };
        let folder = if uid == 5 { 10 } else { 1 };
        fixture.save(1, folder, message).await;
    }
    fixture.download(4, body("", &[])).await;
    let pages = fixture.store.read(|tx| {
        Ok((
            messages::list(tx, &[1], Section::Everything, Rows::Messages, 0, 3)?,
            messages::list(tx, &[1], Section::Everything, Rows::Messages, 3, 3)?,
            messages::list(tx, &[1], Section::Everything, Rows::Messages, 4, 3)?,
            messages::count(tx, 1, Section::Everything, Rows::Messages)?,
            messages::ids(tx, &[1], Section::Everything, Rows::Messages, 1, 2)?,
            messages::count(tx, 99, Section::Everything, Rows::Messages)?,
        ))
    });
    let (first, second, beyond, count, ids_at, empty) = pages.await.unwrap();
    let ids = |page: &[messages::Listed]| -> Vec<_> { page.iter().map(|m| m.message_id).collect() };
    assert_eq!((ids(&first), ids(&second)), (vec![1, 4, 3], vec![2]));
    assert!(beyond.is_empty());
    // Folder 10 holds message 5; it is not counted here.
    assert_eq!((count, empty), (4, 0));
    assert_eq!(ids_at, [4, 3]);
    assert_eq!(first[0].subject.as_deref(), Some("Number 1"));
    assert_eq!(first[0].has_attachments, None);
    assert_eq!(first[1].has_attachments, Some(false));
}

#[tokio::test]
async fn folders_are_listed_together_in_the_order_of_dates() {
    let fixture = fixture().await;
    // Three folders of two accounts, with equal dates across them.
    let received_at = |uid: u32| i64::from(uid * 7 % 40);
    let folder = |uid: u32| [1, 2, 10][uid as usize % 3];
    for uid in 1..=100 {
        let message = NewMessage {
            received_at: received_at(uid),
            ..message(uid, "news")
        };
        let account = if folder(uid) == 2 { 2 } else { 1 };
        fixture.save(account, folder(uid), message).await;
    }
    // Saved one after the other, so the IDs are the same as the UIDs.
    let mut expected: Vec<_> = (1..=100)
        .filter(|uid| folder(*uid) != 10)
        .map(|uid| (received_at(uid), i64::from(uid)))
        .collect();
    expected.sort_by(|a, b| b.cmp(a));
    let expected: Vec<_> = expected.into_iter().map(|(_, id)| id).collect();

    let read = fixture.store.read(|tx| {
        let mut listed = Vec::new();
        for offset in (0..100).step_by(9) {
            listed.extend(messages::list(
                tx,
                &[1, 2],
                Section::Everything,
                Rows::Messages,
                offset,
                9,
            )?);
        }
        assert!(messages::list(tx, &[], Section::Everything, Rows::Messages, 0, 9)?.is_empty());
        assert!(messages::ids(tx, &[], Section::Everything, Rows::Messages, 0, 9)?.is_empty());
        Ok((
            listed,
            messages::ids(tx, &[1, 2], Section::Everything, Rows::Messages, 5, 20)?,
        ))
    });
    let (listed, ids) = read.await.unwrap();
    let listed_ids: Vec<_> = listed.iter().map(|row| row.message_id).collect();
    assert_eq!(listed_ids, expected);
    assert_eq!(ids, expected[5..25]);
    for row in listed {
        let account = if folder(row.message_id as u32) == 2 {
            2
        } else {
            1
        };
        assert_eq!(row.account_id, account);
    }
}

#[tokio::test]
async fn inboxes_of_all_accounts_are_known() {
    let fixture = fixture().await;
    let inboxes = fixture.write(|tx| {
        assert!(folders::inboxes(tx)?.is_empty());
        tx.execute("UPDATE folders SET role = 'inbox' WHERE id IN (1, 2)", [])?;
        tx.execute("UPDATE folders SET role = 'sent' WHERE id = 10", [])?;
        folders::inboxes(tx)
    });
    assert_eq!(inboxes.await, [1, 2]);
}

#[tokio::test]
async fn message_counts_follow_every_change() {
    let fixture = fixture().await;
    for uid in 1..=5 {
        fixture.save(1, 1, message(uid, "Count me")).await;
    }
    // Saving a message that is already there changes nothing.
    fixture.save(1, 1, message(2, "Count me")).await;
    fixture.save(1, 10, message(9, "Elsewhere")).await;
    let counts = || {
        fixture.store.read(|tx| {
            let real = |folder: i64| -> Result<u32> {
                Ok(tx.query_row(
                    "SELECT count(*) FROM placements WHERE folder_id = ?1",
                    [folder],
                    |row| row.get(0),
                )?)
            };
            Ok([
                (
                    messages::count(tx, 1, Section::Everything, Rows::Messages)?,
                    real(1)?,
                ),
                (
                    messages::count(tx, 10, Section::Everything, Rows::Messages)?,
                    real(10)?,
                ),
            ])
        })
    };
    assert_eq!(counts().await.unwrap(), [(5, 5), (1, 1)]);

    fixture
        .write(|tx| messages::remove(tx, 1, &[1, 3, 42]))
        .await;
    assert_eq!(counts().await.unwrap(), [(3, 3), (1, 1)]);

    fixture.write(|tx| folders::reset(tx, 10)).await;
    assert_eq!(counts().await.unwrap(), [(3, 3), (0, 0)]);

    fixture.write(|tx| folders::remove(tx, 1)).await;
    assert_eq!(counts().await.unwrap(), [(0, 0), (0, 0)]);
}

/// Whatever is pasted into the search box must not cause an error.
#[tokio::test]
async fn huge_queries_work() {
    let fixture = fixture().await;
    let text = SENTENCE.repeat(1000);
    fixture.save(1, 1, message(1, &text)).await;
    fixture.assert_finds(1, &[&text]).await;
    let parts = "负责 会议 ".repeat(5000);
    fixture.assert_finds_nothing(&[&parts]).await;
    fixture.assert_finds(1, &[&"负责 ".repeat(5000)]).await;
    fixture.find(&"a1 ".repeat(50_000)).await;
    fixture.find(&"长".repeat(200_000)).await;
}

/// The interface is tested with the same file.
struct Sample {
    why: String,
    query: String,
    text: String,
    marks: Vec<[u32; 2]>,
    marked: Vec<String>,
}

fn samples() -> Vec<Sample> {
    let samples: Vec<Value> = serde_json::from_str(include_str!("search-marks.json")).unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let number = |value: &Value| u32::try_from(value.as_u64().unwrap()).unwrap();
    let sample = |sample: &Value| Sample {
        why: text(&sample["why"]),
        query: text(&sample["query"]),
        text: text(&sample["text"]),
        marks: (sample["marks"].as_array().unwrap().iter())
            .map(|mark| [number(&mark[0]), number(&mark[1])])
            .collect(),
        marked: (sample["marked"].as_array().unwrap().iter())
            .map(text)
            .collect(),
    };
    samples.iter().map(sample).collect()
}

fn marks(query: &str, text: &str) -> Vec<[u32; 2]> {
    utf16_places(text, &Terms::new(query).find(text))
}

#[test]
fn places_of_what_was_found() {
    for Sample {
        why,
        query,
        text,
        marks: expected,
        marked,
    } in samples()
    {
        assert_eq!(
            marks(&query, &text),
            expected,
            "{why}: {query:?} in {text:?}"
        );
        let units: Vec<_> = text.encode_utf16().collect();
        let found = expected
            .iter()
            .map(|&[from, to]| String::from_utf16(&units[from as usize..to as usize]).unwrap());
        assert_eq!(found.collect::<Vec<_>>(), marked, "{why}");
    }
}

/// Every query with every text: there are marks where the index finds something, and nowhere else.
#[tokio::test]
async fn places_are_where_the_index_finds_something() {
    let fixture = fixture().await;
    let samples = samples();
    for (sample, uid) in samples.iter().zip(1..) {
        fixture.save(1, 1, message(uid, &sample.text)).await;
    }
    for query in samples.iter().map(|sample| &sample.query) {
        let mut found = fixture.find(query).await;
        found.sort_unstable();
        let has_all_parts = |text: &str| {
            let mut parts = query
                .split_whitespace()
                .filter(|part| !marks(part, part).is_empty());
            !marks(query, text).is_empty() && parts.all(|part| !marks(part, text).is_empty())
        };
        let expected = samples.iter().zip(1..);
        let expected = expected.filter(|(sample, _)| has_all_parts(&sample.text));
        let expected: Vec<i64> = expected.map(|(_, id)| id).collect();
        assert_eq!(found, expected, "{query:?}");
    }
}
