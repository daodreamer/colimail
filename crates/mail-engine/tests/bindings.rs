//! The TypeScript types of the interface must match the Rust ones. To update them, run
//! `COLIMAIL_UPDATE_BINDINGS=1 cargo test -p mail-engine --test bindings`. Git may change the line
//! breaks of the files, which does not count.

use std::{env, fs, path::Path};

use mail_engine::{
    IncomingFile,
    answer::{AnswerKind, OriginView},
    api::{
        AccountStatus, AccountView, ApiError, AttachmentView, Deleted, Event, FailedChange,
        FailureView, FolderChoice, FolderDeletion, FolderView, Found, LinkView, Mailbox, Mark,
        MessageFate, MessageRow, MessageSlice, Opened, Person, Role, SyncState, Targets,
    },
    arrivals::MailTarget,
    compose::{
        ComposeStart, DraftAttachment, DraftState, PictureView, QuoteView, StrayDraft, Upload,
    },
    drafts::{DraftContent, Recipient, Recipients},
    gate::{Protection, StartProblem},
    outbox::{OutboxEntry, OutboxState, RejectedRecipient},
    preferences::Preferences,
    setup::{
        AccountSettings, AccountSetup, Encryption, OAuthProvider, PasswordChange, PasswordInput,
        ServerSettings,
    },
    updates::{UpdateState, UpdateStep},
};
use ts_rs::{Config, TS};

fn check<T: TS + 'static>(directory: &Path, outdated: &mut Vec<String>) {
    let config = Config::new().with_large_int("number");
    let code = T::export_to_string(&config).unwrap();
    let path = directory.join(format!("{}.ts", T::ident(&config)));
    if env::var_os("COLIMAIL_UPDATE_BINDINGS").is_some() {
        fs::write(&path, code).unwrap();
    } else if fs::read_to_string(&path)
        .map(|file| file.replace("\r\n", "\n"))
        .ok()
        != Some(code)
    {
        outdated.push(path.display().to_string());
    }
}

#[test]
fn typescript_types_are_current() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/src/bindings");
    fs::create_dir_all(&directory).unwrap();
    let mut outdated = Vec::new();
    check::<AccountSettings>(&directory, &mut outdated);
    check::<AccountSetup>(&directory, &mut outdated);
    check::<AccountStatus>(&directory, &mut outdated);
    check::<AccountView>(&directory, &mut outdated);
    check::<ApiError>(&directory, &mut outdated);
    check::<AnswerKind>(&directory, &mut outdated);
    check::<OriginView>(&directory, &mut outdated);
    check::<QuoteView>(&directory, &mut outdated);
    check::<AttachmentView>(&directory, &mut outdated);
    check::<ComposeStart>(&directory, &mut outdated);
    check::<DraftAttachment>(&directory, &mut outdated);
    check::<DraftContent>(&directory, &mut outdated);
    check::<DraftState>(&directory, &mut outdated);
    check::<IncomingFile>(&directory, &mut outdated);
    check::<PictureView>(&directory, &mut outdated);
    check::<Recipient>(&directory, &mut outdated);
    check::<Recipients>(&directory, &mut outdated);
    check::<StrayDraft>(&directory, &mut outdated);
    check::<Upload>(&directory, &mut outdated);
    check::<Encryption>(&directory, &mut outdated);
    check::<Event>(&directory, &mut outdated);
    check::<Deleted>(&directory, &mut outdated);
    check::<FailedChange>(&directory, &mut outdated);
    check::<FailureView>(&directory, &mut outdated);
    check::<FolderChoice>(&directory, &mut outdated);
    check::<FolderDeletion>(&directory, &mut outdated);
    check::<MessageFate>(&directory, &mut outdated);
    check::<FolderView>(&directory, &mut outdated);
    check::<Found>(&directory, &mut outdated);
    check::<LinkView>(&directory, &mut outdated);
    check::<Mailbox>(&directory, &mut outdated);
    check::<MailTarget>(&directory, &mut outdated);
    check::<Protection>(&directory, &mut outdated);
    check::<StartProblem>(&directory, &mut outdated);
    check::<Preferences>(&directory, &mut outdated);
    check::<Mark>(&directory, &mut outdated);
    check::<MessageSlice>(&directory, &mut outdated);
    check::<MessageRow>(&directory, &mut outdated);
    check::<OAuthProvider>(&directory, &mut outdated);
    check::<Opened>(&directory, &mut outdated);
    check::<OutboxEntry>(&directory, &mut outdated);
    check::<OutboxState>(&directory, &mut outdated);
    check::<RejectedRecipient>(&directory, &mut outdated);
    check::<PasswordChange>(&directory, &mut outdated);
    check::<PasswordInput>(&directory, &mut outdated);
    check::<Person>(&directory, &mut outdated);
    check::<Role>(&directory, &mut outdated);
    check::<ServerSettings>(&directory, &mut outdated);
    check::<SyncState>(&directory, &mut outdated);
    check::<Targets>(&directory, &mut outdated);
    check::<UpdateState>(&directory, &mut outdated);
    check::<UpdateStep>(&directory, &mut outdated);
    assert!(
        outdated.is_empty(),
        "outdated, see the comment at the top of this file: {outdated:#?}"
    );
}
