//! IMAP connections against a real server.

use std::{future::ready, time::Duration};

use mail_proto::{
    ErrorKind,
    imap::{
        Connection, Connector, Flags, FolderRole, ImapError, ImapSession, Item, Login,
        ServerAddress, TlsMode, UidSet, decode_folder_name,
    },
    secrecy::SecretString,
};
use mail_test_server::Dovecot;
use tokio::time::sleep;

async fn connect_with(
    server: &Dovecot,
    tls: TlsMode,
    password: &str,
) -> Result<Connection, ImapError> {
    let address = ServerAddress {
        host: server.host.clone(),
        port: match tls {
            TlsMode::Implicit => server.tls_port,
            TlsMode::StartTls => server.starttls_port,
        },
        tls,
    };
    let login = Login::Password {
        user: server.user.clone(),
        password: SecretString::from(password),
    };
    let connector = Connector::trusting(&server.authority).unwrap();
    connector.connect(&address, &login).await
}

async fn connect(server: &Dovecot) -> Connection {
    let result = connect_with(server, TlsMode::Implicit, server.password).await;
    result.unwrap()
}

fn message(number: usize) -> String {
    format!(
        "From: \"Sender {number}\" <sender@example.com>\r\nTo: me@example.com\r\n\
         Subject: Message {number}\r\nMessage-ID: <{number}@example.com>\r\n\r\nText {number}\r\n"
    )
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn login_with_both_tls_modes() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        for tls in [TlsMode::Implicit, TlsMode::StartTls] {
            let mut connection = connect_with(&server, tls, server.password).await.unwrap();
            connection.noop().await.unwrap();
            connection.logout().await.unwrap();
        }
    }
    let server = Dovecot::full();
    let capabilities = connect(&server).await.capabilities().clone();
    assert!(capabilities.has("condstore") && capabilities.has("IMAP4rev1"));
    let server = Dovecot::limited();
    assert!(!connect(&server).await.capabilities().has("CONDSTORE"));
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn wrong_password_requires_a_new_login() {
    let server = Dovecot::full();
    let result = connect_with(&server, TlsMode::Implicit, "wrong").await;
    let Err(error) = result else {
        panic!("logged in with a wrong password");
    };
    let ImapError::LoginRefused(refusal) = &error else {
        panic!("{error}");
    };
    assert_eq!(refusal.code(), Some("AUTHENTICATIONFAILED"));
    assert_eq!(error.kind(), ErrorKind::LoginRequired);
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn folders_have_roles_and_unusual_names_work() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let mut other = server.raw_client().await;
        other.expect_ok("CREATE &ZeVnLIqe-/Sub").await;
        other.expect_ok(r#"CREATE "a \"b\" &- c""#).await;

        let mut connection = connect(&server).await;
        let folders = connection.list_folders().await.unwrap();
        let find = |role| folders.iter().find(|folder| folder.role == Some(role));
        for (role, name) in [
            (FolderRole::Inbox, "INBOX"),
            (FolderRole::Sent, "Sent"),
            (FolderRole::Trash, "Trash"),
            (FolderRole::Drafts, "Drafts"),
            (FolderRole::Junk, "Junk"),
        ] {
            assert_eq!(find(role).expect(name).name, name);
        }
        let names: Vec<_> = folders
            .iter()
            .map(|folder| decode_folder_name(&folder.name))
            .collect();
        assert!(names.contains(&"日本語/Sub".to_owned()), "{names:?}");
        for folder in folders.iter().filter(|folder| folder.selectable) {
            connection.select(&folder.name).await.unwrap();
        }
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn messages_can_be_fetched() {
    for (server, condstore) in [(Dovecot::full(), true), (Dovecot::limited(), false)] {
        let mut connection = connect(&server).await;
        let empty = connection.select("INBOX").await.unwrap();
        assert_eq!(empty.exists, 0);
        assert_eq!(empty.uid_next, Some(1));
        let all = UidSet::starting_at(1);
        assert!(connection.existing_uids(&all).await.unwrap().is_empty());
        assert!(
            connection
                .fetch(&all, &[Item::Flags])
                .await
                .unwrap()
                .is_empty()
        );

        let mut other = server.raw_client().await;
        for number in 1..=4 {
            let flags = if number == 2 { r"\Seen \Flagged" } else { "" };
            other.append("INBOX", flags, &message(number)).await;
        }
        other.expect_ok("SELECT INBOX").await;
        other.expect_ok(r"UID STORE 1 +FLAGS (\Deleted)").await;
        other.expect_ok("EXPUNGE").await;

        let selected = connection.select("INBOX").await.unwrap();
        assert_eq!(selected.exists, 3);
        assert_eq!(selected.uid_next, Some(5));
        assert_eq!(selected.uid_validity, empty.uid_validity);
        assert_eq!(selected.highest_modseq.is_some(), condstore);

        // UIDs and sequence numbers differ.
        assert_eq!(connection.existing_uids(&all).await.unwrap(), [2, 3, 4]);
        let after_last = UidSet::starting_at(5);
        assert!(
            connection
                .existing_uids(&after_last)
                .await
                .unwrap()
                .is_empty()
        );
        let nothing = connection.fetch(&after_last, &[Item::Flags]).await;
        assert!(nothing.unwrap().is_empty());

        let items = [
            Item::Flags,
            Item::ReceivedAt,
            Item::Size,
            Item::Headers(&[]),
            Item::Attachments,
        ];
        let messages = connection.fetch(&all, &items).await.unwrap();
        let found: Vec<_> = messages.iter().map(|message| message.uid).collect();
        assert_eq!(found, [2, 3, 4]);
        let second = &messages[0];
        let flags = second.flags.unwrap();
        assert!(flags.seen && flags.flagged && !flags.deleted);
        assert_eq!(second.size, Some(message(2).len() as u32));
        assert!(second.received_at.unwrap() > 1_700_000_000);
        let headers = String::from_utf8(second.headers.clone().unwrap()).unwrap();
        for line in [
            "From: \"Sender 2\" <sender@example.com>",
            "Subject: Message 2",
        ] {
            assert!(headers.contains(line), "{headers}");
        }
        assert!(headers.ends_with("\r\n\r\n") && !headers.contains("Text"));
        assert_eq!(second.has_attachments, Some(false));

        let third = UidSet::range(3..=3).unwrap();
        let body = connection.fetch(&third, &[Item::Body]).await.unwrap();
        assert_eq!(body[0].body.as_deref(), Some(message(3).as_bytes()));
        let flags = connection.fetch(&third, &[Item::Flags]).await.unwrap();
        assert!(
            !flags[0].flags.unwrap().seen,
            "fetching must not mark as read"
        );

        if condstore {
            let messages = connection.fetch(&all, &[Item::ModSeq]).await.unwrap();
            let highest = messages.iter().filter_map(|message| message.modseq).max();
            assert!(highest.is_some() && highest <= selected.highest_modseq);
        }
    }
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn changed_flags_can_be_fetched() {
    let server = Dovecot::full();
    let mut other = server.raw_client().await;
    for number in 1..=4 {
        other.append("INBOX", "", &message(number)).await;
    }
    other.expect_ok("SELECT INBOX").await;
    let mut connection = connect(&server).await;
    let before = connection.select("INBOX").await.unwrap();
    let before = before.highest_modseq.unwrap();
    let all = UidSet::starting_at(1);
    let nothing = connection.changed_flags(&all, before).await.unwrap();
    assert!(nothing.is_empty());

    for uid in [1, 3] {
        let store = format!(r"UID STORE {uid} +FLAGS (\Seen)");
        other.expect_ok(&store).await;
    }
    let after = connection.select("INBOX").await.unwrap();
    assert!(after.highest_modseq.unwrap() > before);
    let changed = connection.changed_flags(&all, before).await.unwrap();
    let changed: Vec<_> = changed
        .iter()
        .map(|m| (m.uid, m.flags.unwrap().seen))
        .collect();
    assert_eq!(changed, [(1, true), (3, true)]);
    let range = UidSet::range(2..=4).unwrap();
    let changed = connection.changed_flags(&range, before).await.unwrap();
    assert_eq!(changed.len(), 1);

    let mut connection = connect(&Dovecot::limited()).await;
    connection.select("INBOX").await.unwrap();
    let error = connection.changed_flags(&all, 1).await.unwrap_err();
    assert!(matches!(error, ImapError::Unsupported(_)), "{error}");
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn idle_reports_changes_by_others() {
    let server = Dovecot::full();
    let mut other = server.raw_client().await;
    let mut connection = connect(&server).await;
    connection.select("INBOX").await.unwrap();
    assert!(!connection.idle(ready(())).await.unwrap());

    // Between two IDLE commands.
    other.append("INBOX", "", &message(1)).await;
    let limit = Duration::from_secs(20);
    assert!(connection.idle(sleep(limit)).await.unwrap());

    other.expect_ok("SELECT INBOX").await;
    for command in [r"UID STORE 1 +FLAGS (\Seen \Deleted)", "EXPUNGE"] {
        let change = async {
            sleep(Duration::from_millis(200)).await;
            other.expect_ok(command).await;
        };
        let (has_changed, ()) = tokio::join!(connection.idle(sleep(limit)), change);
        assert!(has_changed.unwrap(), "{command}");
    }
    let all = UidSet::starting_at(1);
    assert!(connection.existing_uids(&all).await.unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn large_messages_arrive_completely() {
    let server = Dovecot::full();
    let text: String = (0..200_000)
        .map(|line| format!("Line {line}\r\n"))
        .collect();
    let large = message(1) + &text;
    server.raw_client().await.append("INBOX", "", &large).await;
    let mut connection = connect(&server).await;
    connection.select("INBOX").await.unwrap();
    let all = UidSet::starting_at(1);
    let messages = connection.fetch(&all, &[Item::Body]).await.unwrap();
    assert!(messages[0].body.as_deref() == Some(large.as_bytes()));
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn refused_command_does_not_end_the_session() {
    let server = Dovecot::full();
    let mut connection = connect(&server).await;
    let error = connection.select("No such folder").await.unwrap_err();
    assert!(matches!(error, ImapError::Refused(_)), "{error}");
    assert_eq!(error.kind(), ErrorKind::Permanent);
    connection.select("INBOX").await.unwrap();
}

#[tokio::test]
#[ignore = "needs the containers in tests/dovecot"]
async fn messages_are_appended() {
    for server in [Dovecot::full(), Dovecot::limited()] {
        let mut connection = connect(&server).await;
        let refused = connection
            .append("Missing", Flags::default(), None, &message(1))
            .await;
        assert!(matches!(refused, Err(ImapError::Refused(_))));

        let texts = [message(2), message(3).replace("Text", "Grüße 你好")];
        let mut places = Vec::new();
        for text in &texts {
            let flags = Flags {
                seen: true,
                draft: true,
                ..Flags::default()
            };
            let append = connection.append("INBOX", flags, Some(1_700_000_001), text);
            places.push(append.await.unwrap());
        }
        connection.select("INBOX").await.unwrap();
        if connection.capabilities().has("UIDPLUS") {
            // A new inbox can get another UIDVALIDITY after the first message.
            let uids: Vec<_> = places.iter().map(|place| place.unwrap().1).collect();
            assert_eq!(uids, [1, 2]);
        }
        let all = UidSet::starting_at(1);
        let items = [Item::Body, Item::Flags, Item::ReceivedAt];
        let found = connection.fetch(&all, &items).await.unwrap();
        for message in &found {
            assert_eq!(message.received_at, Some(1_700_000_001));
            let flags = message.flags.unwrap();
            assert!(flags.seen && flags.draft && !flags.flagged);
        }
        let bodies: Vec<_> = found.into_iter().map(|m| m.body.unwrap()).collect();
        assert_eq!(bodies, texts.map(String::into_bytes));
    }
}
