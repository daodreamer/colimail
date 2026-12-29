//! Writes report what they changed, so that the interface can read it again.

use std::time::Duration;

use mail_store::{
    Changes, MemorySecretStore, Result, Store, Transaction,
    bodies::{self, NewBody},
    messages::{self, Flags, NewMessage},
};
use tokio::time::timeout;

fn ids<const N: usize>(ids: [i64; N]) -> std::collections::BTreeSet<i64> {
    ids.into()
}

async fn write(store: &Store, work: impl FnOnce(&Transaction<'_>) -> Result<()> + Send + 'static) {
    store.write(work).await.unwrap();
}

fn message(uid: u32) -> NewMessage {
    NewMessage {
        uid,
        subject: Some("x".to_owned()),
        ..NewMessage::default()
    }
}

#[tokio::test]
async fn committed_changes_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), &MemorySecretStore::default()).unwrap();
    let changes = store.subscribe();
    let next = async || {
        timeout(Duration::from_secs(5), changes.next())
            .await
            .unwrap()
    };
    write(&store, |tx| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0);
             INSERT INTO folders (id, account_id, remote_name, display_name)
             VALUES (10, 1, 'INBOX', 'Inbox'), (11, 1, 'Other', 'Other');",
        )?;
        Ok(())
    })
    .await;
    let expected = Changes {
        accounts: ids([1]),
        folders: ids([10, 11]),
        ..Changes::default()
    };
    assert_eq!(next().await, expected);

    // Several writes before anybody looks.
    write(&store, |tx| messages::save(tx, 1, 10, &message(1))).await;
    write(&store, |tx| messages::save(tx, 1, 11, &message(2))).await;
    let expected = Changes {
        folders: ids([10, 11]),
        messages: ids([1, 2]),
        ..Changes::default()
    };
    assert_eq!(next().await, expected);

    // Nothing that is shown.
    write(&store, |tx| {
        mail_store::folders::extend_up(tx, 10, 5)?;
        bodies::touch(tx, 1, 9)
    })
    .await;
    // Rolled back.
    let failed = store.write(|tx| {
        messages::set_flags(
            tx,
            10,
            1,
            Flags {
                seen: true,
                ..Flags::default()
            },
        )?;
        Err::<(), _>(mail_store::Error::Closed)
    });
    failed.await.unwrap_err();
    assert!(
        timeout(Duration::from_millis(100), changes.next())
            .await
            .is_err()
    );

    // The folder is complete, so it is known which messages it does not have. That is said once.
    for _ in 0..2 {
        write(&store, |tx| mail_store::folders::extend_down(tx, 11, 1)).await;
    }
    let expected = Changes {
        folders: ids([11]),
        ..Changes::default()
    };
    assert_eq!(next().await, expected);
    write(&store, |tx| mail_store::folders::extend_down(tx, 11, 1)).await;

    let read = Flags {
        seen: true,
        ..Flags::default()
    };
    write(&store, move |tx| messages::set_flags(tx, 10, 1, read)).await;
    let expected = Changes {
        folders: ids([10]),
        messages: ids([1]),
        ..Changes::default()
    };
    assert_eq!(next().await, expected);

    // Downloaded: the lists of its folders show the preview.
    write(&store, |tx| {
        bodies::save(tx, 1, &NewBody::default(), 0)?;
        Ok(())
    })
    .await;
    assert_eq!(next().await, expected);

    write(&store, |tx| {
        tx.execute("DELETE FROM accounts WHERE id = 1", [])?;
        Ok(())
    })
    .await;
    let expected = Changes {
        accounts: ids([1]),
        folders: ids([10, 11]),
        messages: ids([1, 2]),
    };
    assert_eq!(next().await, expected);
}
