//! The mailing lists that the user has asked to leave.

use mail_store::{
    MemorySecretStore, Store, Transaction,
    unsubscriptions::{self, List, Request},
};

#[tokio::test]
async fn requests_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemorySecretStore::default();
    let store = Store::open(dir.path(), &secrets).unwrap();
    let list = |account_id, list: &str| List {
        account_id,
        address: "a@shop.example".to_owned(),
        list: list.to_owned(),
    };
    let write = move |tx: &Transaction<'_>| {
        tx.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, imap_host, imap_port, imap_tls,
                 smtp_host, smtp_port, smtp_tls, state, created_at)
             VALUES (1, 'a', 'other', 'password', 'h', 993, 'tls', 'h', 465, 'tls', 'active', 0)",
        )?;
        unsubscriptions::save(tx, &list(1, "news"), 100, 50)?;
        // The server has a clock of its own.
        unsubscriptions::save(tx, &list(1, "ahead"), 100, 150)?;
        // The last one counts.
        unsubscriptions::save(tx, &list(1, "twice"), 100, 50)?;
        unsubscriptions::save(tx, &list(1, "twice"), 200, 180)?;
        // The account can be removed while a request is on its way.
        unsubscriptions::save(tx, &list(2, "news"), 100, 50)
    };
    store.write(write).await.unwrap();
    store.close();
    drop(store);

    let store = Store::open(dir.path(), &secrets).unwrap();
    let find = |account, name| {
        let list = list(account, name);
        store.read(move |tx| unsubscriptions::find(tx, &list))
    };
    let request = |requested_at, covers_until| {
        Some(Request {
            requested_at,
            covers_until,
        })
    };
    assert_eq!(find(1, "news").await.unwrap(), request(100, 100));
    assert_eq!(find(1, "ahead").await.unwrap(), request(100, 150));
    assert_eq!(find(1, "twice").await.unwrap(), request(200, 200));
    assert_eq!(find(1, "").await.unwrap(), None);
    assert_eq!(find(2, "news").await.unwrap(), None);
}
