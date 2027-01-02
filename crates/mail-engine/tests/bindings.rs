//! The TypeScript types of the interface must match the Rust ones. To update them, run
//! `COLIMAIL_UPDATE_BINDINGS=1 cargo test -p mail-engine --test bindings`. Different line breaks do
//! not count.

use std::{env, fs, path::Path};

use mail_engine::{
    IncomingFile,
    answer::{AnswerKind, OriginView},
    api::{
        AccountStatus, AccountView, ApiError, AttachmentView, BlockReason, Deleted, Emptying,
        Event, FailedChange, FailureView, FolderChoice, FolderDeletion, FolderDestinations,
        FolderView, Found, LinkView, Mailbox, Mark, MessageFate, MessageRow, MessageSlice, Opened,
        Person, PersonMatches, ReadAll, RecipientsView, RemotePictures, Role, RowMatches,
        SyncState, Targets, UndoneView,
    },
    arrivals::MailTarget,
    compose::{
        ComposeStart, DraftAttachment, DraftState, PictureView, QuoteView, SignatureView,
        StrayDraft, Upload,
    },
    drafts::{DraftContent, Recipient, Recipients},
    gate::{Protection, StartProblem},
    outbox::{OutboxEntry, OutboxState, RejectedRecipient},
    preferences::{FontKind, FontView, MailSound, Preferences},
    saves::{SaveResult, SaveView, UnsavedFile},
    setup::{
        AccountSettings, AccountSetup, Encryption, OAuthProvider, PasswordChange, PasswordInput,
        ServerSettings,
    },
    sorting::{PromotionReason, PromotionReasonView, PromotionsView, SortingView},
    templates::TemplateView,
    undo::{UndoKind, Undoable},
    unsubscribe::{UnsubscribeState, UnsubscribeView, UnsubscribeWay},
    updates::{UpdateState, UpdateStep},
    version_one::OldDraftsView,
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
    check::<RecipientsView>(&directory, &mut outdated);
    check::<SaveResult>(&directory, &mut outdated);
    check::<SaveView>(&directory, &mut outdated);
    check::<UnsavedFile>(&directory, &mut outdated);
    check::<SignatureView>(&directory, &mut outdated);
    check::<TemplateView>(&directory, &mut outdated);
    check::<StrayDraft>(&directory, &mut outdated);
    check::<Upload>(&directory, &mut outdated);
    check::<Encryption>(&directory, &mut outdated);
    check::<Event>(&directory, &mut outdated);
    check::<Deleted>(&directory, &mut outdated);
    check::<FailedChange>(&directory, &mut outdated);
    check::<FailureView>(&directory, &mut outdated);
    check::<FolderChoice>(&directory, &mut outdated);
    check::<FolderDeletion>(&directory, &mut outdated);
    check::<FolderDestinations>(&directory, &mut outdated);
    check::<MessageFate>(&directory, &mut outdated);
    check::<FolderView>(&directory, &mut outdated);
    check::<Found>(&directory, &mut outdated);
    check::<LinkView>(&directory, &mut outdated);
    check::<Mailbox>(&directory, &mut outdated);
    check::<MailTarget>(&directory, &mut outdated);
    check::<PromotionsView>(&directory, &mut outdated);
    check::<PromotionReason>(&directory, &mut outdated);
    check::<PromotionReasonView>(&directory, &mut outdated);
    check::<SortingView>(&directory, &mut outdated);
    check::<Protection>(&directory, &mut outdated);
    check::<StartProblem>(&directory, &mut outdated);
    check::<Preferences>(&directory, &mut outdated);
    check::<Emptying>(&directory, &mut outdated);
    check::<ReadAll>(&directory, &mut outdated);
    check::<MailSound>(&directory, &mut outdated);
    check::<FontKind>(&directory, &mut outdated);
    check::<FontView>(&directory, &mut outdated);
    check::<Mark>(&directory, &mut outdated);
    check::<MessageSlice>(&directory, &mut outdated);
    check::<MessageRow>(&directory, &mut outdated);
    check::<PersonMatches>(&directory, &mut outdated);
    check::<RowMatches>(&directory, &mut outdated);
    check::<OAuthProvider>(&directory, &mut outdated);
    check::<OldDraftsView>(&directory, &mut outdated);
    check::<Opened>(&directory, &mut outdated);
    check::<OutboxEntry>(&directory, &mut outdated);
    check::<OutboxState>(&directory, &mut outdated);
    check::<RejectedRecipient>(&directory, &mut outdated);
    check::<PasswordChange>(&directory, &mut outdated);
    check::<PasswordInput>(&directory, &mut outdated);
    check::<Person>(&directory, &mut outdated);
    check::<Role>(&directory, &mut outdated);
    check::<BlockReason>(&directory, &mut outdated);
    check::<RemotePictures>(&directory, &mut outdated);
    check::<ServerSettings>(&directory, &mut outdated);
    check::<SyncState>(&directory, &mut outdated);
    check::<Targets>(&directory, &mut outdated);
    check::<UndoKind>(&directory, &mut outdated);
    check::<Undoable>(&directory, &mut outdated);
    check::<UndoneView>(&directory, &mut outdated);
    check::<UnsubscribeState>(&directory, &mut outdated);
    check::<UnsubscribeView>(&directory, &mut outdated);
    check::<UnsubscribeWay>(&directory, &mut outdated);
    check::<UpdateState>(&directory, &mut outdated);
    check::<UpdateStep>(&directory, &mut outdated);
    assert!(
        outdated.is_empty(),
        "outdated, see the comment at the top of this file: {outdated:#?}"
    );
}

/// What the interface does not know, it cannot show, mix up or give away.
#[test]
fn the_interface_gets_no_secrets_and_no_numbers_of_the_server() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/src/bindings");
    // What the user enters. These only go to Rust.
    let inputs = ["PasswordChange.ts", "PasswordInput.ts"];
    let mut count = 0;
    for file in fs::read_dir(directory).unwrap() {
        let file = file.unwrap();
        let (name, text) = (
            file.file_name().into_string().unwrap(),
            fs::read_to_string(file.path()).unwrap(),
        );
        // Names of fields end with a colon. Comments may mention anything.
        let words = text.split(|c: char| c.is_whitespace() || "{,".contains(c));
        for field in words.filter_map(|word| word.split_once(':').map(|(field, _)| field)) {
            count += 1;
            let field = field.trim_end_matches('?').to_ascii_lowercase();
            assert!(!field.starts_with("uid"), "{name}: {field}");
            assert!(!field.contains("sequence"), "{name}: {field}");
            let is_secret = ["password", "token", "secret"].contains(&&*field);
            assert!(!is_secret || inputs.contains(&&*name), "{name}: {field}");
        }
    }
    assert!(count > 100, "{count}");
}
