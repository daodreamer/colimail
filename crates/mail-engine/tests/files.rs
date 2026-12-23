//! Attachments, from the window to the recipients.

#[path = "support/outbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod support;

use std::{fs, path::PathBuf, time::Duration};

use mail_engine::{
    Error, MAX_FILE_BYTES,
    api::Role,
    compose::{ComposeStart, DraftAttachment, Upload},
    drafts::DraftContent,
    outbox::OutboxState,
};
use mail_render::{attachment_data, parse_content};
use mail_test_server::{Fault, SmtpStep};
use tokio::time::sleep;

use support::*;

impl Fixture {
    /// Adds a file as the page does with one that was dropped there.
    async fn drop_file(&self, window: u32, name: &str, data: &[u8]) -> DraftAttachment {
        let api = self.api();
        let id = api.start_file(window, name, data.len() as u64).unwrap();
        for (index, part) in data.chunks(1000).enumerate() {
            let offset = index as u64 * 1000;
            api.add_file_part(window, &id, offset, part).unwrap();
        }
        api.finish_file(window, &id).await.unwrap()
    }

    /// The encrypted files, whether something refers to them or not.
    fn blobs(&self) -> usize {
        let directories = fs::read_dir(self._dir.path().join("blobs")).unwrap();
        let files = |entry: std::io::Result<fs::DirEntry>| fs::read_dir(entry.unwrap().path());
        directories.map(|entry| files(entry).unwrap().count()).sum()
    }

    /// Writes a file outside of the application.
    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let directory = self._dir.path().join("elsewhere");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(name);
        fs::write(&path, data).unwrap();
        path
    }

    async fn attachments(&self, window: u32) -> Vec<DraftAttachment> {
        match self.api().query_composition(window).await.unwrap() {
            ComposeStart::Draft { attachments, .. } => attachments,
            other => panic!("{other:?}"),
        }
    }
}

/// The names and contents of the attachments in a message.
fn attached(raw: &[u8]) -> Vec<(String, Vec<u8>)> {
    let read = parse_content(raw).attachments.into_iter();
    let file = |file: mail_render::Attachment| {
        let data = attachment_data(raw, &file.path).unwrap();
        (file.filename.unwrap_or_default(), data)
    };
    read.map(file).collect()
}

#[tokio::test]
async fn files_arrive_as_they_were() {
    let mut fixture = Fixture::new().await;
    fixture.quiet = Duration::ZERO;
    fixture.restart();
    let api = fixture.api();
    let window = api.open_composition(Some(fixture.account));
    let data: Vec<u8> = (0..=255).cycle().take(10_500).collect();
    let dropped = fixture
        .drop_file(window, "../季度\r\n报告.pdf", &data)
        .await;
    assert_eq!(dropped.name.as_deref(), Some("季度报告.pdf"));
    assert_eq!(dropped.size, 10_500);
    assert!(dropped.is_viewable && !dropped.is_often_refused);
    let program = fixture.drop_file(window, "setup.exe", b"").await;
    assert!(program.is_often_refused && !program.is_viewable);

    let paths = vec![
        fixture.file("Größe 1.txt", b"a\nb"),
        fixture._dir.path().join("elsewhere"),
        fixture._dir.path().join("gone.txt"),
        fixture.file("leer.bin", b""),
    ];
    let offered = api.offer_files(window, paths).await.unwrap();
    let codes: Vec<_> = offered.iter().map(|file| file.code.as_deref()).collect();
    let expected = [None, Some("file_is_folder"), Some("file_unreadable"), None];
    assert_eq!(codes, expected);
    for file in offered.iter().filter_map(|file| file.id.as_deref()) {
        api.finish_file(window, file).await.unwrap();
        let again = api.finish_file(window, file).await.unwrap_err();
        assert!(matches!(again, Error::Cancelled));
    }

    let expected = vec![
        ("季度报告.pdf".to_owned(), data),
        ("setup.exe".to_owned(), Vec::new()),
        ("Größe 1.txt".to_owned(), b"a\nb".to_vec()),
        ("leer.bin".to_owned(), Vec::new()),
    ];
    let content = fixture.content("files");
    let state = api.save_draft(window, content.clone()).await.unwrap();
    assert!(state.size > 14_000 && state.size < 30_000, "{}", state.size);
    fixture
        .until("upload", async || fixture.subjects("Drafts") == ["files"])
        .await;
    {
        let folders = fixture.folders.all();
        let mail = folders["Drafts"].mails.values().next().unwrap();
        let raw = format!("{}{}", mail.headers, mail.body);
        assert_eq!(attached(raw.as_bytes()), expected);
    }
    let kept = api.draft_file(window, dropped.id).await.unwrap();
    assert_eq!(kept.data, expected[0].1);

    api.send_composition(window, content).await.unwrap();
    fixture.is_done().await;
    let accepted = fixture.smtp.accepted();
    assert_eq!(accepted.len(), 1);
    assert_eq!(attached(&accepted[0].message), expected);
    // Closing any window deletes the files that nothing needs anymore.
    let window = api.open_composition(Some(fixture.account));
    let content = fixture.content("other");
    api.save_draft(window, content).await.unwrap();
    api.discard_composition(window).await.unwrap();
    assert_eq!(fixture.blobs(), 0);
}

#[tokio::test]
async fn nothing_is_left_of_files_that_were_not_added() {
    let fixture = Fixture::new().await;
    let api = fixture.api();
    let window = api.open_composition(Some(fixture.account));
    let error = api.start_file(window, "a", MAX_FILE_BYTES + 1).unwrap_err();
    assert_eq!(error.code(), "file_too_large");

    // Parts that do not fit together, and too few of them.
    let start = || api.start_file(window, "a", 10).unwrap();
    let id = start();
    api.add_file_part(window, &id, 0, b"12345").unwrap();
    for (offset, part) in [(0, &b"1"[..]), (6, b"1"), (5, b"123456")] {
        let error = api.add_file_part(window, &id, offset, part).unwrap_err();
        assert_eq!(error.code(), "file_unreadable");
    }
    // Another window has nothing to do with it.
    let other = api.open_composition(Some(fixture.account));
    assert!(api.add_file_part(other, &id, 5, b"1").is_err());
    api.cancel_file(other, &id);
    let content = fixture.content("early");
    let error = api.send_composition(window, content.clone()).await;
    assert!(matches!(error, Err(Error::FilesPending)));
    let error = api.finish_file(window, &id).await.unwrap_err();
    assert_eq!(error.code(), "file_unreadable");

    // Cancelled.
    let id = start();
    api.cancel_file(window, &id);
    assert!(matches!(
        api.add_file_part(window, &id, 0, b"1"),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        api.finish_file(window, &id).await,
        Err(Error::Cancelled)
    ));

    // It disappears after it was chosen, or was replaced by a folder.
    let path = fixture.file("a.txt", b"1");
    let offered = api.offer_files(window, vec![path.clone()]).await.unwrap();
    fs::remove_file(&path).unwrap();
    let id = offered[0].id.clone().unwrap();
    let error = api.finish_file(window, &id).await.unwrap_err();
    assert_eq!(error.code(), "file_unreadable");
    assert_eq!(fixture.blobs(), 0);
    assert!(fixture.attachments(window).await.is_empty());

    // The window is closed meanwhile.
    let id = start();
    api.close_composition(window).await.unwrap();
    assert!(api.add_file_part(window, &id, 0, b"1").is_err());
    assert!(api.finish_file(window, &id).await.is_err());
    assert!(fixture.smtp.accepted().is_empty());
}

#[cfg(windows)]
#[tokio::test]
async fn files_that_others_do_not_share_are_reported() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new().await;
    let window = fixture.api().open_composition(None);
    let path = fixture.file("a.txt", b"1");
    let mut options = fs::File::options();
    let in_use = options.read(true).share_mode(0).open(&path).unwrap();
    let offered = fixture.api().offer_files(window, vec![path.clone()]).await;
    let offered = offered.unwrap();
    if let Some(id) = &offered[0].id {
        let error = fixture.api().finish_file(window, id).await.unwrap_err();
        assert_eq!(error.code(), "file_unreadable");
    }
    drop(in_use);
    let offered = fixture.api().offer_files(window, vec![path]).await.unwrap();
    let id = offered[0].id.clone().unwrap();
    fixture.api().finish_file(window, &id).await.unwrap();
}

#[tokio::test]
async fn attachments_survive_the_end_of_the_process() {
    let mut fixture = Fixture::new().await;
    let window = fixture.api().open_composition(Some(fixture.account));
    let save = fixture.api().save_draft(window, fixture.content("kept"));
    save.await.unwrap();
    fixture
        .drop_file(window, "a.txt", b"added after that")
        .await;
    let id = fixture.api().start_file(window, "half.txt", 10).unwrap();
    fixture
        .api()
        .add_file_part(window, &id, 0, b"12345")
        .unwrap();
    fixture.kill();
    mail_engine::compose::recover(&fixture.store).await.unwrap();
    fixture.start();
    fixture
        .until("upload", async || fixture.subjects("Drafts") == ["kept"])
        .await;
    fixture.is_synced().await;
    let row = fixture.listed(Role::Drafts).await[0].clone();
    assert_eq!(row.has_attachments, Some(true));
    let (window, _) = fixture.api().open_draft(row.id).await.unwrap();
    let [file] = &fixture.attachments(window).await[..] else {
        panic!("one file");
    };
    let data = fixture.api().draft_file(window, file.id.clone()).await;
    assert_eq!(data.unwrap().data, b"added after that");
    assert_eq!(fixture.blobs(), 1);

    // Removing it is an ordinary change.
    let content = DraftContent {
        removed_files: vec![file.id.clone()],
        ..fixture.content("kept")
    };
    fixture.api().save_draft(window, content).await.unwrap();
    assert!(fixture.attachments(window).await.is_empty());
}

#[tokio::test]
async fn messages_that_are_too_large_are_not_sent() {
    let mut fixture = Fixture::new().await;
    fixture.quiet = Duration::ZERO;
    fixture.restart();
    fixture.smtp.set_extensions(&["AUTH PLAIN", "SIZE 20000"]);
    let api = fixture.api();
    let window = api.open_composition(Some(fixture.account));
    let file = fixture.drop_file(window, "large.bin", &[7; 20_000]).await;
    // Nobody knows the limit yet. The server is asked before anything is sent.
    api.send_composition(window, fixture.content("one"))
        .await
        .unwrap();
    let entry = fixture.is(OutboxState::Failed).await;
    assert_eq!(entry.code.as_deref(), Some("message_too_large"));
    assert!(!entry.may_have_arrived);
    assert!(
        !fixture
            .smtp
            .commands()
            .iter()
            .any(|c| c.starts_with("MAIL"))
    );

    // From now on, the window knows it.
    let message = api.take_back(entry.id).await.unwrap();
    let (window, _) = api.open_draft(message).await.unwrap();
    let state = api
        .save_draft(window, fixture.content("two"))
        .await
        .unwrap();
    assert_eq!(state.max_size, 20_000);
    assert!(state.size > state.max_size);
    let error = api.send_composition(window, fixture.content("two")).await;
    assert!(matches!(error, Err(Error::MessageTooLarge)));
    assert!(fixture.outbox().await.is_empty());
    // The server for drafts did not say what it takes, so the same limit is used.
    fixture
        .until("refusal", async || {
            api.draft_state(window).await.unwrap().upload == Upload::Refused
        })
        .await;
    let state = api.draft_state(window).await.unwrap();
    assert_eq!(state.code.as_deref(), Some("too_large_for_folder"));
    let drafts = fixture.subjects("Drafts");
    assert!(!drafts.contains(&"two".to_owned()), "{drafts:?}");

    let content = DraftContent {
        removed_files: vec![file.id],
        ..fixture.content("two")
    };
    let state = api.save_draft(window, content.clone()).await.unwrap();
    assert!(state.size < state.max_size);
    // It decides itself in the end.
    let refusal = "552 5.3.4 Message size exceeds fixed limit";
    fixture
        .smtp
        .fail(SmtpStep::End, Fault::Reply(refusal.to_owned()), 1);
    api.send_composition(window, content).await.unwrap();
    let entry = fixture.is(OutboxState::Failed).await;
    assert_eq!(entry.code.as_deref(), Some("message_too_large"));
    api.action_retry_sending(entry.id).await.unwrap();
    fixture.is_done().await;
    assert_eq!(fixture.accepted(), ["two"]);
}

#[tokio::test]
async fn drafts_that_the_server_does_not_take_stay_here() {
    let mut fixture = Fixture::new().await;
    fixture.quiet = Duration::ZERO;
    let capabilities = "IMAP4rev1 MOVE UIDPLUS APPENDLIMIT=30000";
    fixture.server.set_capabilities(capabilities);
    fixture.restart();
    let api = fixture.api();
    let window = api.open_composition(Some(fixture.account));
    let file = fixture.drop_file(window, "a.bin", &[7; 40_000]).await;
    api.save_draft(window, fixture.content("one"))
        .await
        .unwrap();
    fixture
        .until("refusal", async || {
            api.draft_state(window).await.unwrap().upload == Upload::Refused
        })
        .await;
    sleep(Duration::from_millis(50)).await;
    let commands = fixture.server.commands();
    assert!(
        !commands.iter().any(|c| c.contains("APPEND ")),
        "{commands:?}"
    );
    assert_eq!(fixture.listed(Role::Drafts).await.len(), 1);

    let content = DraftContent {
        removed_files: vec![file.id],
        ..fixture.content("one")
    };
    api.save_draft(window, content).await.unwrap();
    fixture
        .until("upload", async || fixture.subjects("Drafts") == ["one"])
        .await;
}

#[tokio::test]
async fn large_drafts_are_uploaded_once() {
    let mut fixture = Fixture::new().await;
    fixture.quiet = Duration::ZERO;
    fixture.restart();
    let api = fixture.api();
    let window = api.open_composition(Some(fixture.account));
    let data = vec![7; 4 * 1024 * 1024];
    let id = api.start_file(window, "a.bin", data.len() as u64).unwrap();
    api.add_file_part(window, &id, 0, &data).unwrap();
    api.finish_file(window, &id).await.unwrap();
    for subject in ["one", "two", "three"] {
        let content = fixture.content(subject);
        let state = api.save_draft(window, content).await.unwrap();
        assert_eq!(state.upload, Upload::AfterClosing);
        sleep(Duration::from_millis(50)).await;
    }
    assert!(fixture.subjects("Drafts").is_empty());
    api.close_composition(window).await.unwrap();
    fixture
        .until("upload", async || fixture.subjects("Drafts") == ["three"])
        .await;
    let commands = fixture.server.commands();
    let uploads = commands.iter().filter(|c| c.contains("APPEND "));
    assert_eq!(uploads.count(), 1);
}
