//! The windows for writing messages. Each has one draft, which is saved in the database.
//!
//! The HTML of the text refers to pictures as `cid:<id>`, and the ID becomes the Content-ID. Their
//! files are written once and never change.

use std::{
    collections::HashMap,
    fmt::Write,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use mail_render::{
    Pictures, is_often_refused, is_viewable, mailable, parse_mailto, picture_type, plain_text,
    with_real_links,
};
use mail_store::{
    Store, Transaction, accounts,
    drafts::{self as stored, Content, Draft, File, FileKind, Import, Whole},
    folders,
    outbox::{self, NewEntry},
    signatures::{self, Signature},
};
use serde::{Deserialize, Serialize};
use tracing::warn;
use ts_rs::TS;

use crate::{
    Error, Result, Status, View,
    answer::{self, AnswerKind, OriginView, Question},
    api::{Api, Person, RecipientsView},
    bodies::blocking,
    drafts::{
        DraftContent, Recipients, build_outgoing, is_forwarded, is_surely_above, max_size,
        message_size, new_message_id, quotation, read_draft,
    },
    files::Incoming,
    preferences::Preferences,
    view,
};

/// Longer signatures would make every message large.
const MAX_SIGNATURE_BYTES: usize = 64 * 1024;

/// What the user writes below the messages of an account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SignatureView {
    pub account_id: i64,
    /// The text from the editor, or nothing if there is none.
    pub html: String,
    /// Whether new messages start with it, and whether answers and forwarded messages do.
    pub in_new: bool,
    pub in_answers: bool,
}

/// The largest picture that can be put into the text (`compose/images.ts` has the same limit).
pub const MAX_PICTURE_BYTES: usize = 10 * 1024 * 1024;

/// What a compose window starts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComposeStart {
    #[serde(rename_all = "camelCase")]
    New {
        /// The account that was in use, if any.
        account_id: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Draft {
        content: Box<DraftContent>,
        /// The pictures that the text can refer to.
        pictures: Vec<PictureView>,
        attachments: Vec<DraftAttachment>,
        /// The message that follows the text.
        quote: Option<QuoteView>,
        /// Nothing is saved yet, because the user has not written anything. If this answers a
        /// message, `origin` is that one, and the interface adds the introduction
        /// ([`DraftContent::quote_intro`]).
        is_new: bool,
        origin: Option<OriginView>,
        /// The HTML comes from somebody else and must be cleaned before it is used.
        is_raw: bool,
        /// Another program wrote it. When it is replaced, that version goes to the trash.
        is_foreign: bool,
    },
    /// An event reports when the message has changed, or that it cannot be downloaded.
    #[serde(rename_all = "camelCase")]
    Downloading { message_id: i64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct PictureView {
    pub id: String,
    pub size: i64,
}

/// A quoted message, which has a page of its own ([`Api::view`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuoteView {
    pub id: i64,
    /// Whether the draft answers it. Otherwise it is forwarded.
    pub is_answered: bool,
    /// It has remote pictures. They are not shown here, but the recipients can load them.
    pub has_remote_pictures: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DraftAttachment {
    pub id: String,
    pub name: Option<String>,
    pub size: i64,
    pub mime_type: String,
    /// Whether it can be opened without saving it.
    pub is_viewable: bool,
    /// Whether many servers do not take messages with such a file.
    pub is_often_refused: bool,
}

impl DraftAttachment {
    pub(crate) fn of(file: &File) -> Self {
        let is = |check: fn(&str) -> bool| file.filename.as_deref().is_some_and(check);
        Self {
            id: file.id.clone(),
            name: file.filename.clone(),
            size: file.size,
            mime_type: file.mime_type.clone(),
            is_viewable: is(is_viewable),
            is_often_refused: is(is_often_refused),
        }
    }
}

/// Where the latest version of a draft is, apart from this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DraftState {
    /// The message that shows it in lists. `None` until something was saved.
    pub message_id: Option<i64>,
    pub upload: Upload,
    /// Why the server has refused it.
    pub code: Option<String>,
    /// Somebody else has changed or deleted it on the server. This one is uploaded as another draft
    /// if it changes.
    pub is_detached: bool,
    /// The approximate size of the whole message in bytes, and the limit.
    pub size: u64,
    pub max_size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Upload {
    Waiting,
    /// It is large, so it is only uploaded after its window was closed.
    AfterClosing,
    Done,
    Refused,
    /// The account has none for drafts.
    NoFolder,
}

/// A draft that is in no folder, because its account has none for drafts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StrayDraft {
    pub message_id: i64,
    pub account_id: i64,
    pub subject: String,
}

#[derive(Clone, Default)]
struct Composition {
    account_id: Option<i64>,
    /// The message that it was opened from.
    message_id: Option<i64>,
    /// The message that it answers.
    question: Option<(i64, AnswerKind)>,
    origin: Option<OriginView>,
    /// `None` until there is something to keep.
    draft_id: Option<i64>,
    /// Only one thing at a time may check for a draft and add it.
    turn: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Default)]
struct State {
    last_id: u32,
    all: HashMap<u32, Composition>,
    /// Files that are still being added, by their IDs, with their windows.
    incoming: HashMap<String, (u32, Incoming)>,
}

impl State {
    fn add(&mut self, composition: Composition) -> u32 {
        self.last_id += 1;
        self.all.insert(self.last_id, composition);
        self.last_id
    }

    fn remove(&mut self, id: u32) -> Option<Composition> {
        self.incoming.retain(|_, (window, _)| *window != id);
        self.all.remove(&id)
    }
}

#[derive(Default)]
pub(crate) struct Compositions(Mutex<State>);

impl Compositions {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Only one thing at a time may change what a window has.
    pub(crate) fn turn(&self, id: u32) -> Result<Arc<tokio::sync::Mutex<()>>> {
        Ok(self.get(id)?.turn)
    }

    pub(crate) fn draft_id(&self, id: u32) -> Result<Option<i64>> {
        Ok(self.get(id)?.draft_id)
    }

    fn get(&self, id: u32) -> Result<Composition> {
        let composition = self.state().all.get(&id).cloned();
        composition.ok_or(Error::MessageNotFound)
    }

    fn change(&self, id: u32, change: impl FnOnce(&mut Composition)) -> Result<()> {
        let mut state = self.state();
        change(state.all.get_mut(&id).ok_or(Error::MessageNotFound)?);
        Ok(())
    }

    /// Adds a file that is to be read. Returns its ID.
    pub(crate) fn expect_file(&self, id: u32, file: Incoming) -> Result<String> {
        let mut state = self.state();
        if !state.all.contains_key(&id) {
            return Err(Error::MessageNotFound);
        }
        let file_id = random_id();
        state.incoming.insert(file_id.clone(), (id, file));
        Ok(file_id)
    }

    /// Does something with a file that is still being added to the message of this window. Fails if
    /// that was cancelled.
    pub(crate) fn with_file<T>(
        &self,
        id: u32,
        file_id: &str,
        work: impl FnOnce(&mut Incoming) -> T,
    ) -> Result<T> {
        let mut state = self.state();
        let file = state.incoming.get_mut(file_id);
        let file = file.filter(|(window, _)| *window == id);
        file.map(|(_, file)| work(file)).ok_or(Error::Cancelled)
    }

    /// Forgets a file that is not being added.
    pub(crate) fn forget_file(&self, id: u32, file_id: &str) {
        let mut state = self.state();
        if state
            .incoming
            .get(file_id)
            .is_some_and(|(window, _)| *window == id)
        {
            state.incoming.remove(file_id);
        }
    }

    fn set_draft(&self, id: u32, draft_id: i64) -> Result<()> {
        self.change(id, |composition| composition.draft_id = Some(draft_id))
    }
}

/// Unique among all messages of everybody, as a Content-ID has to be.
pub(crate) fn random_id() -> String {
    (0..4).fold(String::new(), |mut id, _| {
        write!(id, "{:08x}", fastrand::u32(..)).expect("a string takes everything");
        id
    })
}

/// Closes the drafts whose windows are gone because the application has ended. Call this at the
/// start, before any window can be opened.
pub async fn recover(store: &Store) -> Result<()> {
    Ok(store.write(stored::close_all).await?)
}

/// Starts a draft in the database. Without an existing account, the first one is used. `fill` makes
/// the draft from the account and its Message-ID.
async fn create(
    store: &Store,
    account_id: Option<i64>,
    now: i64,
    fill: impl FnOnce(i64, String) -> Import + Send + 'static,
) -> Result<i64> {
    let create = store.write(move |tx| {
        let accounts = accounts::list(tx)?;
        let wanted = accounts.iter().find(|a| Some(a.id) == account_id);
        let Some(account) = wanted.or(accounts.first()) else {
            return Ok(None);
        };
        stored::answer(tx, &fill(account.id, new_message_id(account)), now)
    });
    create.await?.ok_or(Error::AccountNotFound)
}

impl Api {
    /// Starts a new message and returns the ID that the other functions take.
    pub fn open_composition(&self, account_id: Option<i64>) -> u32 {
        let composition = Composition {
            account_id,
            ..Composition::default()
        };
        self.compositions().state().add(composition)
    }

    /// Those of all accounts that have one.
    pub async fn query_signatures(&self) -> Result<Vec<SignatureView>> {
        let all = self.store().read(signatures::list).await?;
        let view = |signature: Signature| SignatureView {
            account_id: signature.account_id,
            // Older drafts can contain unclean pasted HTML.
            html: with_real_links(&signature.html).into_owned(),
            in_new: signature.in_new,
            in_answers: signature.in_answers,
        };
        Ok(all.into_iter().map(view).collect())
    }

    /// The editor cleans the text whenever it reads it, as that of a message.
    pub async fn action_set_signature(&self, signature: SignatureView) -> Result<()> {
        if signature.html.len() > MAX_SIGNATURE_BYTES {
            return Err(Error::SignatureTooLong);
        }
        let signature = Signature {
            account_id: signature.account_id,
            html: signature.html,
            in_new: signature.in_new,
            in_answers: signature.in_answers,
        };
        let set = move |tx: &Transaction<'_>| signatures::set(tx, &signature);
        Ok(self.store().write(set).await?)
    }

    /// Starts a message from a `mailto:` link, and returns the ID as above. The link can come from
    /// anybody, so this only fills in what the user sees in the window.
    pub async fn open_link(&self, link: &str, account_id: Option<i64>) -> Result<u32> {
        let mail = parse_mailto(link).ok_or(Error::UnsafeLink)?;
        let html = mail.html();
        let line = |people| Recipients::from(people).to_json();
        let (to, cc, bcc) = (line(mail.to), line(mail.cc), line(mail.bcc));
        let fill = move |account_id, message_id_header| Import {
            content: Content {
                account_id,
                subject: mail.subject,
                to_json: to,
                cc_json: cc,
                bcc_json: bcc,
                body_html: html,
                ..Content::default()
            },
            message_id_header,
            ..Import::default()
        };
        let draft_id = create(self.store(), account_id, self.now(), fill).await?;
        let composition = Composition {
            draft_id: Some(draft_id),
            ..Composition::default()
        };
        Ok(self.compositions().state().add(composition))
    }

    /// Starts to answer or forward a message, and returns the ID as above.
    pub async fn open_answer(&self, message_id: i64, kind: AnswerKind) -> Result<u32> {
        // Nobody has sent these yet.
        let find = self.store().read(move |tx| {
            Ok(stored::of_message(tx, message_id)?.is_some()
                || stored::is_importable(tx, message_id)?)
        });
        if find.await? {
            return Err(Error::DraftUnavailable);
        }
        let account_id = self.bodies().source(message_id).await?.account_id;
        let composition = Composition {
            account_id: Some(account_id),
            question: Some((message_id, kind)),
            ..Composition::default()
        };
        Ok(self.compositions().state().add(composition))
    }

    /// Creates the draft for an answer, or returns `None` if the message is not here yet.
    async fn answer(&self, id: u32, message_id: i64, kind: AnswerKind) -> Result<Option<i64>> {
        let source = self.bodies().source(message_id).await?;
        let accounts = self.accounts().list().await?;
        let account = accounts.iter().find(|a| a.id == source.account_id);
        let question = Question {
            kind,
            message_id,
            received_at: source.received_at,
            account: account.cloned().ok_or(Error::AccountNotFound)?,
            own: accounts
                .iter()
                .flat_map(|account| [&*account.email, account.login_name()])
                .map(answer::key)
                .collect(),
        };
        let blobs = self.store().blobs().clone();
        let read = self.bodies().parse(message_id, move |raw| {
            answer::prepare(&raw, &question, &blobs)
        });
        let Some(prepared) = read.await? else {
            return Ok(None);
        };
        let (start, origin) = prepared?;
        let now = self.now();
        let create = self
            .store()
            .write(move |tx| stored::answer(tx, &start, now));
        let draft_id = create.await?.ok_or(Error::AccountNotFound)?;
        self.compositions().change(id, |composition| {
            composition.draft_id = Some(draft_id);
            composition.origin = Some(origin);
        })?;
        Ok(Some(draft_id))
    }

    /// Continues the draft in a message. Returns the ID as above, and whether a window has to be
    /// opened.
    pub async fn open_draft(&self, message_id: i64) -> Result<(u32, bool)> {
        let find = self.store().read(move |tx| {
            let draft = stored::of_message(tx, message_id)?.map(|draft| draft.id);
            let entry = draft
                .map(|id| outbox::of_draft(tx, id))
                .transpose()?
                .flatten();
            let is_sending = entry.is_some_and(|entry| entry.is_locked());
            let is_importable = stored::is_importable(tx, message_id)?;
            Ok((draft, is_importable, is_sending))
        });
        let (draft_id, is_importable, is_sending) = find.await?;
        if is_sending {
            return Err(Error::DraftSending);
        }
        if draft_id.is_none() && !is_importable {
            return Err(Error::DraftUnavailable);
        }
        let id = {
            let mut state = self.compositions().state();
            let known = state.all.iter().find(|(_, other)| {
                other.message_id == Some(message_id)
                    || (draft_id.is_some() && other.draft_id == draft_id)
            });
            if let Some((&id, _)) = known {
                return Ok((id, false));
            }
            state.add(Composition {
                message_id: Some(message_id),
                draft_id,
                ..Composition::default()
            })
        };
        if let Some(draft_id) = draft_id {
            let open = self.store().write(move |tx| stored::open(tx, draft_id));
            if !matches!(open.await, Ok(true)) {
                self.compositions().state().remove(id);
                return Err(Error::DraftUnavailable);
            }
        }
        Ok((id, true))
    }

    /// What a window should show. Can be asked again at any time.
    pub async fn query_composition(&self, id: u32) -> Result<ComposeStart> {
        let turn = self.compositions().get(id)?.turn;
        let _turn = turn.lock().await;
        let composition = self.compositions().get(id)?;
        let draft_id = match (composition.draft_id, composition.message_id) {
            (Some(draft_id), _) => draft_id,
            (None, None) if let Some((message_id, kind)) = composition.question => {
                match self.answer(id, message_id, kind).await? {
                    Some(draft_id) => draft_id,
                    None => {
                        self.query_message(message_id).await?;
                        return Ok(ComposeStart::Downloading { message_id });
                    }
                }
            }
            (None, None) => {
                return Ok(ComposeStart::New {
                    account_id: composition.account_id,
                });
            }
            (None, Some(message_id)) => {
                let blobs = self.store().blobs().clone();
                let read = self
                    .bodies()
                    .parse(message_id, move |raw| read_draft(&raw, &blobs));
                let Some(import) = read.await? else {
                    // This starts the download. If the message has just arrived, asking again
                    // finds it.
                    self.query_message(message_id).await?;
                    return Ok(ComposeStart::Downloading { message_id });
                };
                let mut import = import?;
                let account = self.account_of(message_id).await?;
                if import.message_id_header.is_empty() {
                    import.message_id_header = new_message_id(&account);
                }
                let now = self.now();
                let import = self
                    .store()
                    .write(move |tx| stored::import(tx, message_id, &import, now));
                let draft_id = import.await?.ok_or(Error::DraftUnavailable)?;
                self.compositions().set_draft(id, draft_id)?;
                draft_id
            }
        };
        let read = self.store().read(move |tx| {
            Ok((
                stored::get(tx, draft_id)?,
                stored::files(tx, draft_id)?,
                stored::is_foreign(tx, draft_id)?,
                stored::quote_html(tx, draft_id)?,
            ))
        });
        let (draft, files, is_foreign, quote_html) = read.await?;
        let draft = draft.ok_or(Error::MessageNotFound)?;
        let quote = match quote_html {
            Some(html) => Some(QuoteView {
                id: draft_id,
                is_answered: !is_forwarded(&draft),
                has_remote_pictures: view::page(html, Pictures::default()).await?.has_remote,
            }),
            None => None,
        };
        let is_new = draft.version == 0;
        let origin = self.compositions().get(id)?.origin.filter(|_| is_new);
        let of_kind = |kind| files.iter().filter(move |file| file.kind == kind);
        Ok(ComposeStart::Draft {
            content: Box::new(DraftContent::of(&draft)),
            quote,
            is_new,
            origin,
            pictures: files
                .iter()
                .filter(|file| file.kind != FileKind::Attachment)
                .map(|file| PictureView {
                    id: file.id.clone(),
                    size: file.size,
                })
                .collect(),
            attachments: of_kind(FileKind::Attachment)
                .map(DraftAttachment::of)
                .collect(),
            is_raw: draft.is_raw,
            is_foreign,
        })
    }

    async fn account_of(&self, message_id: i64) -> Result<accounts::Account> {
        let account_id = self.bodies().source(message_id).await?.account_id;
        self.accounts().get(account_id).await
    }

    /// Returns the draft of a window, after adding one if there is none.
    pub(crate) async fn ensure_draft(&self, id: u32, account_id: Option<i64>) -> Result<i64> {
        let composition = self.compositions().get(id)?;
        if let Some(draft_id) = composition.draft_id {
            return Ok(draft_id);
        }
        let empty = |account_id, message_id_header| Import {
            content: Content {
                account_id,
                ..Content::default()
            },
            message_id_header,
            ..Import::default()
        };
        let account_id = account_id.or(composition.account_id);
        let draft_id = create(self.store(), account_id, self.now(), empty).await?;
        self.compositions().set_draft(id, draft_id)?;
        Ok(draft_id)
    }

    /// Saves everything that the user has written in a window. Only returns after it is on the
    /// disk.
    pub async fn save_draft(&self, id: u32, content: DraftContent) -> Result<DraftState> {
        let turn = self.compositions().get(id)?.turn;
        let _turn = turn.lock().await;
        self.save(id, content).await?;
        self.draft_state(id).await
    }

    /// Returns the draft.
    async fn save(&self, id: u32, content: DraftContent) -> Result<i64> {
        let account = self.accounts().get(content.account_id).await?;
        let draft_id = self.ensure_draft(id, Some(account.id)).await?;
        let prepared = blocking(move || {
            let summary = content.summary(&account);
            Ok((content.into_stored(), summary))
        });
        let (content, summary) = prepared.await?;
        let now = self.now();
        let save = self
            .store()
            .write(move |tx| stored::save(tx, draft_id, &content, &summary, now));
        let accounts = save.await?.ok_or(Error::MessageNotFound)?;
        self.engine().push(accounts);
        Ok(draft_id)
    }

    /// Puts the message of a window into the outbox and ends the window. After an error, the window
    /// goes on, and its content is saved.
    pub async fn send_composition(&self, id: u32, content: DraftContent) -> Result<()> {
        self.add_to_outbox(id, content, None).await
    }

    /// Like [`Self::send_composition`], but the message is sent at this time, in Unix seconds. What
    /// would keep it from being sent is an error now, as far as it can be known.
    pub async fn schedule_composition(
        &self,
        id: u32,
        content: DraftContent,
        send_at: i64,
    ) -> Result<()> {
        self.add_to_outbox(id, content, Some(send_at)).await
    }

    async fn add_to_outbox(
        &self,
        id: u32,
        content: DraftContent,
        send_at: Option<i64>,
    ) -> Result<()> {
        let turn = self.compositions().get(id)?.turn;
        let _turn = turn.lock().await;
        let account_id = content.account_id;
        let envelope = content.envelope();
        let draft_id = self.save(id, content).await?;
        let envelope = envelope?;
        let account = self.accounts().get(account_id).await?;
        let sender = mailable(&account.email).ok_or(Error::InvalidAddress)?;
        if let Some(send_at) = send_at {
            self.can_schedule(&account, send_at)?;
        }
        if self
            .compositions()
            .state()
            .incoming
            .values()
            .any(|(window, _)| *window == id)
        {
            return Err(Error::FilesPending);
        }
        let read = self.store().read(move |tx| {
            let font = Preferences::read(tx)?.font();
            Ok((
                stored::whole(tx, draft_id)?,
                stored::sizes(tx, draft_id)?,
                font,
            ))
        });
        let (whole, sizes, font) = read.await?;
        let whole = whole.ok_or(Error::MessageNotFound)?;
        let max_size = max_size(&account);
        if is_surely_above(message_size(&sizes), max_size) {
            return Err(Error::MessageTooLarge);
        }
        let version = whole.draft.version;
        let blobs = self.store().blobs().clone();
        let now = self.now();
        let build = blocking(move || {
            let raw = build_outgoing(whole, &account, &blobs, font, now)?;
            if raw.len() as u64 > max_size {
                return Err(Error::MessageTooLarge);
            }
            Ok(blobs.write(raw.as_bytes())?)
        });
        let new = NewEntry {
            draft_id,
            version,
            blob_key: build.await?,
            sender,
            recipients: envelope.recipients,
            bcc: envelope.bcc,
            send_at,
        };
        let add = self.store().write(move |tx| outbox::add(tx, &new, now));
        add.await?.ok_or(Error::DraftUnavailable)?;
        self.compositions().state().remove(id);
        self.engine().send(account_id);
        if let Err(error) = self.bodies().clean().await {
            warn!(%error, "cannot delete the files of a draft yet");
        }
        Ok(())
    }

    pub async fn draft_state(&self, id: u32) -> Result<DraftState> {
        let draft_id = self.compositions().get(id)?.draft_id;
        let read = self.store().read(move |tx| {
            let Some(draft_id) = draft_id else {
                return Ok(None);
            };
            let Some(draft) = stored::get(tx, draft_id)? else {
                return Ok(None);
            };
            let is_placed = match draft.message_id {
                Some(id) => !mail_store::messages::rows(tx, &[id])?.is_empty(),
                None => true,
            };
            // Before the first sync, nobody knows whether there is a folder.
            let account_id = draft.content.account_id;
            let is_placed = is_placed || folders::list(tx, account_id)?.is_empty();
            let account = accounts::get(tx, account_id)?;
            let sizes = stored::sizes(tx, draft_id)?;
            Ok(Some((draft, is_placed, sizes, account)))
        });
        let Some((draft, is_placed, sizes, account)) = read.await? else {
            return Ok(DraftState {
                message_id: None,
                upload: Upload::Waiting,
                code: None,
                is_detached: false,
                size: 0,
                max_size: 0,
            });
        };
        let is_large = self.engine().is_large_draft(&sizes);
        Ok(DraftState {
            size: message_size(&sizes),
            max_size: account.as_ref().map_or(0, max_size),
            ..state(draft, is_placed, is_large)
        })
    }

    /// Keeps the draft of a window that is gone. Closing a window twice does nothing.
    pub async fn close_composition(&self, id: u32) -> Result<()> {
        self.finish(id, stored::close).await
    }

    /// Deletes the draft of a window for good, here and on the server.
    pub async fn discard_composition(&self, id: u32) -> Result<()> {
        self.finish(id, stored::discard).await
    }

    async fn finish(
        &self,
        id: u32,
        work: fn(&mail_store::Transaction<'_>, i64) -> mail_store::Result<Vec<i64>>,
    ) -> Result<()> {
        let Ok(Composition { turn, .. }) = self.compositions().get(id) else {
            return Ok(());
        };
        // What is just being saved comes first.
        let _turn = turn.lock().await;
        let Some(composition) = self.compositions().state().remove(id) else {
            return Ok(());
        };
        if let Some(draft_id) = composition.draft_id {
            let accounts = self.store().write(move |tx| work(tx, draft_id)).await?;
            self.engine().push(accounts);
            if let Err(error) = self.bodies().clean().await {
                warn!(%error, "cannot delete the files of a draft yet");
            }
        }
        Ok(())
    }

    /// Keeps a picture for the text of a message and returns its ID. It stays until the window is
    /// closed, because undo can bring it back.
    pub async fn add_picture(&self, id: u32, data: Vec<u8>) -> Result<String> {
        if data.len() > MAX_PICTURE_BYTES {
            return Err(Error::PictureTooLarge);
        }
        // By its content: the name and type of a file can claim anything.
        let mime_type = picture_type(&data).ok_or(Error::NotAPicture)?;
        let turn = self.compositions().get(id)?.turn;
        let _turn = turn.lock().await;
        let draft_id = self.ensure_draft(id, None).await?;
        let blobs = self.store().blobs().clone();
        let size = i64::try_from(data.len()).unwrap_or(i64::MAX);
        let blob_key = blocking(move || Ok(blobs.write(&data)?)).await?;
        let picture_id = random_id();
        let file = File {
            id: picture_id.clone(),
            kind: FileKind::Picture,
            blob_key,
            filename: None,
            mime_type: mime_type.to_owned(),
            size,
        };
        let add = self
            .store()
            .write(move |tx| stored::add_file(tx, draft_id, &file));
        if add.await? {
            Ok(picture_id)
        } else {
            Err(Error::MessageNotFound)
        }
    }

    /// The page of the message that a draft quotes, cleaned like an opened message. Links have no
    /// real addresses there, and remote pictures are never loaded.
    pub(crate) async fn quote_page(&self, draft_id: i64) -> Result<View> {
        let read = self.store().read(move |tx| {
            Ok((
                stored::quote_html(tx, draft_id)?,
                stored::files(tx, draft_id)?,
            ))
        });
        let (html, files) = read.await?;
        let pictures = files.into_iter().filter(|f| f.kind != FileKind::Attachment);
        let pictures = view::draft_pictures(pictures.map(|file| file.id), None);
        let page = view::page(html.ok_or(Error::MessageNotFound)?, pictures).await?;
        Ok(View::page(page.html))
    }

    /// The quoted message as cleaned HTML, for putting it into the text. It must not be shown as it
    /// is.
    pub async fn query_quote(&self, id: u32) -> Result<String> {
        let draft_id = self.compositions().get(id)?.draft_id;
        let draft_id = draft_id.ok_or(Error::MessageNotFound)?;
        let read = self
            .store()
            .read(move |tx| stored::quote_html(tx, draft_id));
        read.await?.ok_or(Error::MessageNotFound)
    }

    /// Answers a request for `/<id>`, a picture in a message that is being written.
    pub async fn composed_picture(&self, path: &str) -> View {
        let id = path.trim_start_matches('/').to_owned();
        let picture = async {
            let find = self.store().read(move |tx| stored::file(tx, &id));
            let file = find.await?.filter(|file| file.kind != FileKind::Attachment);
            let file = file.ok_or(Error::MessageNotFound)?;
            let blobs = self.store().blobs().clone();
            blocking(move || Ok(blobs.read(&file.blob_key)?)).await
        };
        match picture.await {
            Ok(data) => View::picture(data),
            Err(_) => View::missing(),
        }
    }

    /// Drafts that no folder shows.
    pub async fn query_stray_drafts(&self) -> Result<Vec<StrayDraft>> {
        let strays = self.store().read(stored::strays).await?;
        let stray = |(message_id, account_id, subject)| StrayDraft {
            message_id,
            account_id,
            subject,
        };
        Ok(strays.into_iter().map(stray).collect())
    }

    /// How many drafts without a window are about to be uploaded. Accounts that cannot reach their
    /// server and refused drafts do not count.
    pub async fn count_uploading(&self) -> Result<u32> {
        let statuses = self.engine().statuses().borrow().clone();
        let is_connected =
            |id| matches!(statuses.get(&id), Some(Status::Syncing | Status::UpToDate));
        let waiting = self.store().read(stored::waiting_for_upload).await?;
        let waiting = waiting.into_iter().filter(|(id, _)| is_connected(*id));
        Ok(waiting.map(|(_, count)| count).sum())
    }

    /// The text of a draft with changes that only this computer has: as plain text and as HTML,
    /// with its pictures.
    pub(crate) async fn unsent_draft(&self, message_id: i64) -> Result<Option<UnsentDraft>> {
        let read = self.store().read(move |tx| {
            let draft = stored::of_message(tx, message_id)?;
            match draft.filter(|draft| !draft.is_raw) {
                Some(draft) => stored::whole(tx, draft.id),
                None => Ok(None),
            }
        });
        let Some(Whole {
            draft,
            files,
            quote_html,
        }) = read.await?
        else {
            return Ok(None);
        };
        let pictures = files.into_iter().filter(|f| f.kind != FileKind::Attachment);
        let pictures = pictures.map(|file| file.id).collect();
        let quotation = quotation(&draft, quote_html);
        let content = DraftContent::of(&draft);
        let mut text = plain_text(&content.html);
        let people = |list: &Recipients| {
            let addresses = list.addresses().into_iter();
            addresses.map(Person::from).collect()
        };
        let recipients = RecipientsView {
            to: people(&content.to),
            cc: people(&content.cc),
            bcc: people(&content.bcc),
        };
        let mut html = content.html;
        if let Some(quotation) = quotation {
            text = format!("{text}\n\n{}", quotation.text());
            let (style, quoted) = quotation.html();
            html.push_str(style);
            html.push_str(&quoted);
        }
        Ok(Some(UnsentDraft {
            text,
            html,
            pictures,
            recipients,
        }))
    }
}

/// A draft as it can be read, while only this computer has it.
pub(crate) struct UnsentDraft {
    pub text: String,
    /// Not sanitized.
    pub html: String,
    /// The IDs of its pictures.
    pub pictures: Vec<String>,
    pub recipients: RecipientsView,
}

fn state(draft: Draft, is_placed: bool, is_large: bool) -> DraftState {
    let upload =
        if draft.version > 0 && draft.version == draft.uploaded_version && !draft.is_detached {
            Upload::Done
        } else if !is_placed {
            Upload::NoFolder
        } else if draft.last_error.is_some() {
            Upload::Refused
        } else if is_large {
            Upload::AfterClosing
        } else {
            Upload::Waiting
        };
    DraftState {
        message_id: draft.message_id.filter(|_| draft.version > 0),
        upload,
        code: draft.last_error,
        is_detached: draft.is_detached,
        size: 0,
        max_size: 0,
    }
}
