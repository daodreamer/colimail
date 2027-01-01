//! Suggesting people to write to.

use mail_store::{
    MemorySecretStore, Result, Store, Transaction, addresses,
    drafts::{self, Content, Summary},
    messages::{self, Flags, NewMessage},
    outbox::{self, Begin, NewEntry},
};

const DRAFTS: i64 = 1;
const SENT: i64 = 2;
const INBOX: i64 = 3;
const JUNK: i64 = 4;
const PROJECT: i64 = 5;
const OTHER_INBOX: i64 = 6;
/// Later than all messages.
const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;

/// Runs a whole test on a database with two accounts, of which the second has only an inbox.
async fn run(test: impl FnOnce(&Transaction<'_>) -> Result<()> + Send + 'static) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    let work = store.write(|tx| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port,
                 imap_tls, smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'Me@example.com', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls',
                     'active', 0),
                    (2, 'other@example.com', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls',
                     'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name, role)
             VALUES (1, 1, 'Drafts', 'Drafts', 'drafts'), (2, 1, 'Sent', 'Sent', 'sent'),
                    (3, 1, 'INBOX', 'Inbox', 'inbox'), (4, 1, 'Junk', 'Junk', 'junk'),
                    (5, 1, 'Project', 'Project', NULL), (6, 2, 'INBOX', 'Inbox', 'inbox');",
        )?;
        test(tx)
    });
    work.await.unwrap();
}

/// People as `Name <address>`, or only the address.
fn list(people: &[&str]) -> Option<String> {
    let people = people.iter().map(|person| {
        let (name, email) = person
            .strip_suffix('>')
            .and_then(|person| person.split_once(" <"))
            .map_or((None, *person), |(name, email)| (Some(name), email));
        serde_json::json!({ "name": name, "email": email })
    });
    Some(serde_json::Value::from_iter(people).to_string())
}

struct Mail<'a> {
    folder: i64,
    from: &'a str,
    to: &'a [&'a str],
    days_ago: i64,
}

fn save(tx: &Transaction<'_>, uid: u32, mail: &Mail<'_>) -> Result<()> {
    let message = NewMessage {
        uid,
        message_id_header: Some(format!("{uid}@x")),
        from_json: list(&[mail.from]),
        to_json: list(mail.to),
        received_at: NOW - mail.days_ago * DAY,
        size: 1,
        ..NewMessage::default()
    };
    let account = if mail.folder == OTHER_INBOX { 2 } else { 1 };
    messages::save(tx, account, mail.folder, &message)
}

/// Somebody who has written `count` messages to the first account.
fn received(tx: &Transaction<'_>, first_uid: u32, from: &str, count: u32) -> Result<()> {
    for uid in first_uid..first_uid + count {
        let to = &["me@example.com"];
        let mail = Mail {
            folder: INBOX,
            from,
            to,
            days_ago: 1,
        };
        save(tx, uid, &mail)?;
    }
    Ok(())
}

fn find(tx: &Transaction<'_>, text: &str) -> Vec<String> {
    let found = addresses::find(tx, text, 1, &[], NOW, 8).unwrap();
    let shown = found.into_iter().map(|contact| match contact.name {
        Some(name) => format!("{name} <{}>", contact.address),
        None => contact.address,
    });
    shown.collect()
}

#[tokio::test]
async fn people_are_found_by_the_start_of_any_word() {
    run(|tx| {
        received(tx, 1, "Zoë van Dijk <zoe.dijk@mail.example>", 1)?;
        received(tx, 2, "李小伟 <xw_li@work.example>", 1)?;
        received(tx, 3, "plain@mail.example", 1)?;
        let zoe = ["Zoë van Dijk <zoe.dijk@mail.example>"];
        for text in [
            "zo",
            "ZOË",
            "dijk",
            "van d",
            "dijk zoe",
            "zoe.d",
            "zoe.dijk@mail.ex",
            " dij ",
        ] {
            assert_eq!(find(tx, text), zoe, "{text}");
        }
        for text in ["李", "小伟", "伟", "li", "xw_l", "李小伟 work"] {
            assert_eq!(find(tx, text), ["李小伟 <xw_li@work.example>"], "{text}");
        }
        for text in [
            "",
            " ",
            "@",
            "@@",
            "oe",
            "李伟",
            "ijk",
            "nobody",
            "%",
            "zoe dijk x",
        ] {
            assert!(find(tx, text).is_empty(), "{text}");
        }
        // The provider alone finds people too.
        assert_eq!(find(tx, "@mail"), ["plain@mail.example", zoe[0]]);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn those_that_the_user_has_written_to_come_first() {
    run(|tx| {
        received(tx, 1, "Anna Often <anna.often@x.example>", 9)?;
        received(tx, 10, "Anna Once <anna.once@x.example>", 1)?;
        let together = ["Anna Cc <anna.cc@x.example>", "me@example.com"];
        save(
            tx,
            20,
            &Mail {
                folder: INBOX,
                from: "b@x.example",
                to: &together,
                days_ago: 0,
            },
        )?;
        // A long time ago, and rarely.
        let sent = |uid, to, days_ago| {
            let to = &[to];
            save(
                tx,
                uid,
                &Mail {
                    folder: SENT,
                    from: "me@example.com",
                    to,
                    days_ago,
                },
            )
        };
        sent(30, "Anna Old <anna.old@x.example>", 900)?;
        sent(31, "Anna New <anna.new@x.example>", 3)?;
        let expected = [
            "Anna New <anna.new@x.example>",
            "Anna Old <anna.old@x.example>",
            "Anna Often <anna.often@x.example>",
            "Anna Once <anna.once@x.example>",
            "Anna Cc <anna.cc@x.example>",
        ];
        assert_eq!(find(tx, "anna"), expected);
        // Only the name of the provider matches.
        received(tx, 40, "Bob <bob@anna.example>", 20)?;
        sent(60, "Bob <bob@anna.example>", 0)?;
        assert_eq!(find(tx, "anna").last().unwrap(), "Bob <bob@anna.example>");
        let excluded = ["ANNA.new@x.example".to_owned()];
        let left = addresses::find(tx, "anna", 1, &excluded, NOW, 2)?;
        let left: Vec<_> = left.iter().map(|contact| &*contact.address).collect();
        assert_eq!(left, ["anna.old@x.example", "anna.often@x.example"]);
        Ok(())
    })
    .await;
}

/// Mail in another account finds the same people, but the account in use counts more.
#[tokio::test]
async fn accounts_are_searched_together() {
    run(|tx| {
        let to = &["other@example.com"];
        for (uid, from) in [
            (1, "Carl A <a@carl.example>"),
            (2, "Carl B <b@carl.example>"),
        ] {
            save(
                tx,
                uid,
                &Mail {
                    folder: OTHER_INBOX,
                    from,
                    to,
                    days_ago: 1,
                },
            )?;
        }
        received(tx, 3, "carl b <B@carl.example>", 1)?;
        assert_eq!(
            find(tx, "carl"),
            ["carl b <B@carl.example>", "Carl A <a@carl.example>"]
        );
        tx.execute("DELETE FROM accounts WHERE id = 2", [])?;
        assert_eq!(find(tx, "carl"), ["carl b <B@carl.example>"]);
        tx.execute("DELETE FROM accounts WHERE id = 1", [])?;
        let left = "SELECT count(*) FROM addresses";
        assert_eq!(tx.query_row(left, [], |row| row.get::<_, i64>(0))?, 0);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn some_are_never_suggested() {
    run(|tx| {
        received(tx, 1, "No Reply <no-reply@shop.example>", 1)?;
        received(tx, 2, "Shop <shop.noreply@shop.example>", 1)?;
        received(tx, 3, "Mailer <MAILER-DAEMON@shop.example>", 1)?;
        received(
            tx,
            4,
            "Shop <reply+0123456789012345678901234567890123456789012345@shop.example>",
            1,
        )?;
        received(tx, 5, "Shop <not an address>", 1)?;
        // The user, and what only looks as if they had written it.
        received(tx, 6, "Shop <me@example.com>", 1)?;
        save(
            tx,
            7,
            &Mail {
                folder: JUNK,
                from: "Shop <junk@shop.example>",
                to: &[],
                days_ago: 1,
            },
        )?;
        let drafts = Mail {
            folder: DRAFTS,
            from: "me@example.com",
            to: &["shop@draft"],
            days_ago: 1,
        };
        save(tx, 8, &drafts)?;
        assert!(find(tx, "shop").is_empty());
        // A folder of the user can have messages that they have written.
        let to = &["Shop <no-reply@shop.example>"];
        save(
            tx,
            9,
            &Mail {
                folder: PROJECT,
                from: "ME@example.com",
                to,
                days_ago: 1,
            },
        )?;
        assert_eq!(
            find(tx, "shop"),
            ["Shop <no-reply@shop.example>"],
            "the user has written there"
        );
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn names_are_what_people_call_themselves() {
    run(|tx| {
        let to = &["Danny (work) <dan@x.example>"];
        save(
            tx,
            1,
            &Mail {
                folder: SENT,
                from: "me@example.com",
                to,
                days_ago: 5,
            },
        )?;
        assert_eq!(find(tx, "dan"), ["Danny (work) <dan@x.example>"]);
        received(tx, 2, "Dan\u{202e} \u{7}Brown <dan@x.example>", 1)?;
        assert_eq!(find(tx, "dan"), ["Dan Brown <dan@x.example>"]);
        save(
            tx,
            3,
            &Mail {
                folder: SENT,
                from: "me@example.com",
                to,
                days_ago: 0,
            },
        )?;
        assert_eq!(find(tx, "dan"), ["Dan Brown <dan@x.example>"]);
        assert!(
            find(tx, "work").is_empty(),
            "what is searched has changed as well"
        );
        // Names that pretend to be somebody else are left out.
        received(tx, 4, "boss@bank.example <evil@y.example>", 1)?;
        assert_eq!(find(tx, "evil"), ["evil@y.example"]);
        assert!(find(tx, "boss").is_empty());
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn long_lists_count_only_in_part() {
    run(|tx| {
        let all: Vec<_> = (0..80).map(|n| format!("member{n}@list.example")).collect();
        let to: Vec<_> = all.iter().map(|address| &**address).collect();
        save(
            tx,
            1,
            &Mail {
                folder: INBOX,
                from: "a@x.example",
                to: &to,
                days_ago: 1,
            },
        )?;
        let count = "SELECT count(*) FROM addresses WHERE address LIKE 'member%'";
        assert_eq!(tx.query_row(count, [], |row| row.get::<_, i64>(0))?, 50);
        Ok(())
    })
    .await;
}

/// Sends a message with the outbox.
fn send(tx: &Transaction<'_>, to: &[&str]) -> Result<()> {
    let id = drafts::create(tx, 1, &format!("{}@x", to[0]), 0)?.unwrap();
    let people = to.iter().map(|person| {
        let (name, address) = person.split_once('/').unwrap();
        serde_json::json!({ "name": name, "address": address, "is_valid": true })
    });
    let line = serde_json::json!({ "list": people.collect::<Vec<_>>(), "text": "" });
    let content = Content {
        account_id: 1,
        bcc_json: Some(line.to_string()),
        ..Content::default()
    };
    drafts::save(tx, id, &content, &Summary::default(), 0)?.unwrap();
    let recipients: Vec<_> = to
        .iter()
        .map(|person| person.split_once('/').unwrap().1.to_owned())
        .collect();
    let entry = NewEntry {
        draft_id: id,
        version: drafts::get(tx, id)?.unwrap().version,
        blob_key: to[0].to_owned(),
        sender: "me@example.com".to_owned(),
        bcc: recipients.clone(),
        recipients,
        send_at: None,
    };
    let entry = outbox::add(tx, &entry, NOW)?.unwrap();
    assert!(find(tx, "secret").is_empty(), "it is not sent yet");
    assert_eq!(outbox::begin(tx, entry, NOW)?, Begin::Go);
    outbox::sent(tx, entry, NOW)?.unwrap();
    Ok(())
}

/// The copy of a message does not have those in Bcc.
#[tokio::test]
async fn everybody_that_was_written_to_is_known_at_once() {
    run(|tx| {
        send(tx, &["Eve Secret/eve@x.example"])?;
        assert_eq!(find(tx, "secret"), ["Eve Secret <eve@x.example>"]);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn an_address_can_be_hidden_until_it_is_used_again() {
    run(|tx| {
        received(tx, 1, "Eve Secret <eve@x.example>", 1)?;
        let to = &["other@example.com"];
        let from = "Eve Secret <Eve@x.example>";
        save(
            tx,
            2,
            &Mail {
                folder: OTHER_INBOX,
                from,
                to,
                days_ago: 1,
            },
        )?;
        addresses::hide(tx, "EVE@x.example")?;
        assert!(find(tx, "eve").is_empty());
        received(tx, 3, "Eve Secret <eve@x.example>", 1)?;
        assert!(
            find(tx, "eve").is_empty(),
            "hearing from them is not enough"
        );
        send(tx, &["Eve/eve@x.example"])?;
        assert_eq!(find(tx, "eve").len(), 1);
        Ok(())
    })
    .await;
}

/// The messages from before the update are counted later, in parts.
#[tokio::test]
async fn older_messages_are_counted_step_by_step() {
    run(|tx| {
        for uid in 0..25 {
            received(
                tx,
                1 + uid,
                &format!("Old Friend{uid} <f{uid}@x.example>"),
                1,
            )?;
        }
        save(
            tx,
            90,
            &Mail {
                folder: JUNK,
                from: "Old Junk <j@x.example>",
                to: &[],
                days_ago: 1,
            },
        )?;
        let to = &["Old Buddy <buddy@x.example>"];
        save(
            tx,
            91,
            &Mail {
                folder: SENT,
                from: "me@example.com",
                to,
                days_ago: 1,
            },
        )?;
        let all = "SELECT group_concat(line, '/') FROM (SELECT address || ifnull(name, '') || words
                 || written || received || together AS line FROM addresses ORDER BY address)";
        let all = || tx.query_row(all, [], |row| row.get::<_, Option<String>>(0));
        let expected = all()?;
        tx.execute_batch(
            "DELETE FROM addresses;
             INSERT INTO address_progress SELECT max(id) + 1 FROM messages;",
        )?;
        assert!(addresses::catch_up(tx, 10)?);
        assert_eq!(find(tx, "buddy").len(), 1, "the newest ones come first");
        // New mail is not counted twice.
        received(tx, 100, "New Friend <new@x.example>", 1)?;
        tx.execute(
            "DELETE FROM messages WHERE id = (SELECT max(id) FROM messages)",
            [],
        )?;
        while addresses::catch_up(tx, 10)? {}
        tx.execute("DELETE FROM addresses WHERE address = 'new@x.example'", [])?;
        assert_eq!(all()?, expected);
        assert!(!addresses::catch_up(tx, 10)?);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_message_counts_once_in_all_its_folders() {
    run(|tx| {
        let message = |uid| NewMessage {
            uid,
            gm_msgid: Some(7),
            from_json: list(&["Fay <fay@x.example>"]),
            received_at: NOW,
            size: 1,
            ..NewMessage::default()
        };
        messages::save(tx, 1, INBOX, &message(1))?;
        messages::save(tx, 1, PROJECT, &message(2))?;
        // Changing flags or saving it again is nothing new.
        let flags = Flags {
            seen: true,
            ..Flags::default()
        };
        messages::save(
            tx,
            1,
            INBOX,
            &NewMessage {
                flags,
                ..message(1)
            },
        )?;
        let count = "SELECT received FROM addresses WHERE address = 'fay@x.example'";
        assert_eq!(tx.query_row(count, [], |row| row.get::<_, i64>(0))?, 1);
        Ok(())
    })
    .await;
}
