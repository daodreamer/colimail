use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    iter,
    pin::pin,
};

use async_imap::{
    Session,
    imap_proto::{
        self, AttributeValue, BodyParams, BodyStructure, Capability, MailboxDatum, MessageSection,
        NameAttribute, Outcome, RequestId, Response, ResponseCode, SectionPath, Status,
        rfc4315::UidSetMember,
    },
};
use chrono::DateTime;

use super::{
    Capabilities, Copied, Flag, Flags, Folder, FolderRole, ImapError, ImapSession, Item, Message,
    Refusal, Result, Selected, UidSet, connector::Stream, patience::Patience,
};

/// A connection that is logged in.
pub struct Connection {
    session: Session<Stream>,
    capabilities: Capabilities,
    patience: Patience,
    /// False while a command runs, and for good if it does not end properly.
    usable: bool,
}

impl Connection {
    pub(super) async fn new(session: Session<Stream>, patience: Patience) -> Result<Self> {
        let mut connection = Self {
            session,
            capabilities: Capabilities::default(),
            patience,
            usable: true,
        };
        // Servers offer more after the login.
        let mut names = Vec::new();
        let collect = |response: &Response<'_>, _: Raw<'_>| {
            if let Response::Capabilities(capabilities) = response {
                names.extend(capability_names(capabilities));
            }
        };
        connection.run("CAPABILITY", collect).await?;
        connection.capabilities = names.into_iter().collect();
        Ok(connection)
    }

    /// Adds a message to a folder, which must exist. Its lines have to end with CRLF. `received_at`
    /// is its [`Item::ReceivedAt`] in Unix seconds, by default the current time. Returns the
    /// UIDVALIDITY of the folder and the new UID, if the server tells them.
    ///
    /// If this fails for another reason than a refusal, the message may have been added anyway.
    pub async fn append(
        &mut self,
        folder: &str,
        flags: Flags,
        received_at: Option<i64>,
        message: &str,
    ) -> Result<Option<(u32, u32)>> {
        let date = received_at.and_then(|time| DateTime::from_timestamp(time, 0));
        let date = date.map(|date| date.format(" \"%d-%b-%Y %H:%M:%S +0000\""));
        let command = format!(
            "APPEND {} ({}){} {{{}}}",
            quote(folder)?,
            flag_names(flags),
            date.map(|date| date.to_string()).unwrap_or_default(),
            message.len()
        );
        let id = self.start(&command).await?;
        let mut farewell = None;
        let mut is_sent = false;
        loop {
            let read = self.read(&mut farewell, |response, _| {
                let is_ready = matches!(response, Response::Continue { .. });
                let result = end_of(&id, response);
                (
                    is_ready,
                    result.map(|result| result.map(|()| appended(response))),
                )
            });
            match read.await? {
                Some((_, Some(result))) => {
                    self.usable = farewell.is_none();
                    return result;
                }
                Some((true, None)) if !is_sent => {
                    is_sent = true;
                    // The line break that this adds is the end of the command.
                    let sent = self.session.run_command_untagged(message).await;
                    sent.map_err(|error| ImapError::from_send(&error))?;
                }
                _ => {}
            }
        }
    }

    /// Runs a FETCH command and returns what it says about the messages in `uids`.
    async fn run_fetch(&mut self, command: &str, uids: &UidSet) -> Result<Vec<Message>> {
        let mut messages = BTreeMap::new();
        self.run(command, |response, raw| {
            if let Response::Fetch(_, attributes) = response {
                merge(&mut messages, uids, attributes, raw);
            }
        })
        .await?;
        Ok(messages.into_values().collect())
    }

    /// Sends a command and passes everything the server sends, including the end, to `handle`.
    /// Succeeds only if the server confirms the command.
    async fn run(
        &mut self,
        command: &str,
        mut handle: impl FnMut(&Response<'_>, Raw<'_>) + Send,
    ) -> Result<()> {
        let id = self.start(command).await?;
        let mut farewell = None;
        loop {
            let end = self.read(&mut farewell, |response, raw| {
                handle(response, raw);
                end_of(&id, response)
            });
            if let Some(Some(result)) = end.await? {
                self.usable = farewell.is_none();
                return result;
            }
        }
    }

    /// Runs a command that adds messages to a folder and returns what the server says about them.
    async fn run_copy(
        &mut self,
        command: &str,
        uids: &UidSet,
        folder: &str,
    ) -> Result<Option<Copied>> {
        let mut copied: Option<Copied> = None;
        let command = format!("{command} {uids} {}", quote(folder)?);
        self.run(&command, |response, _| {
            // A move reports it before it deletes the messages, and a copy at its end.
            let (Response::Data { outcome, .. } | Response::Done { outcome, .. }) = response else {
                return;
            };
            let Some(ResponseCode::CopyUid(uid_validity, old, new)) = &outcome.code else {
                return;
            };
            let Some(pairs) = pairs(old, new) else {
                return;
            };
            let all = copied.get_or_insert_with(|| Copied {
                uid_validity: *uid_validity,
                uids: Vec::new(),
            });
            if all.uid_validity == *uid_validity {
                all.uids.extend(pairs);
            }
        })
        .await?;
        Ok(copied)
    }

    /// Returns which messages in the open folder are marked as deleted.
    async fn marked_deleted(&mut self) -> Result<Vec<u32>> {
        let mut found = Vec::new();
        self.run("UID SEARCH DELETED", |response, _| {
            if let Response::MailboxData(MailboxDatum::Search(list)) = response {
                found.extend(list.iter().copied());
            }
        })
        .await?;
        Ok(found)
    }

    async fn mark_deleted(&mut self, uids: &UidSet, value: bool) -> Result<()> {
        let sign = if value { '+' } else { '-' };
        let command = format!(r"UID STORE {uids} {sign}FLAGS.SILENT (\Deleted)");
        self.run(&command, |_, _| {}).await
    }

    /// If the server refused to delete messages, they should not stay marked, because other mail
    /// programs hide or delete them then.
    async fn unless_kept(&mut self, uids: &UidSet, result: Result<()>) -> Result<()> {
        if result.is_err() && self.usable {
            self.mark_deleted(uids, false).await?;
        }
        result
    }

    /// Sends a command and returns its tag.
    async fn start(&mut self, command: &str) -> Result<RequestId> {
        if !self.usable {
            return Err(ImapError::ConnectionLost);
        }
        // Only the end of the command makes the connection usable again. If the future is dropped
        // before that, the rest of the answer would be taken for that of the next command.
        self.usable = false;
        let id = self.session.run_command(command).await;
        id.map_err(|error| ImapError::from_send(&error))
    }

    /// Waits for a response and passes it to `handle`. Returns `None` if it was a farewell.
    /// Dropping the future loses nothing.
    async fn read<T>(
        &mut self,
        farewell: &mut Option<Refusal>,
        handle: impl FnOnce(&Response<'_>, Raw<'_>) -> T,
    ) -> Result<Option<T>> {
        let response = match self.session.read_response().await {
            Ok(Some(response)) => response,
            // The reason is more useful than the fact that the connection is gone.
            Ok(None) => {
                let farewell = farewell.take();
                return Err(farewell.map_or(ImapError::ConnectionLost, ImapError::Closed));
            }
            Err(error) => {
                let error = ImapError::from_io(&error);
                return Err(match (error, farewell.take()) {
                    (ImapError::ConnectionLost, Some(farewell)) => ImapError::Closed(farewell),
                    (error, _) => error,
                });
            }
        };
        if let Response::Data {
            status: Status::Bye,
            outcome,
        } = response.parsed()
        {
            *farewell = Some(refusal(outcome));
            return Ok(None);
        }
        let raw = Raw(response.borrow_owner());
        Ok(Some(handle(response.parsed(), raw)))
    }
}

/// Returns the result of the command `id` if this is its end.
fn end_of(id: &RequestId, response: &Response<'_>) -> Option<Result<()>> {
    match response {
        Response::Done {
            tag,
            status,
            outcome,
        } if tag == id => Some(match status {
            Status::Ok => Ok(()),
            _ => Err(ImapError::Refused(refusal(outcome))),
        }),
        _ => None,
    }
}

impl ImapSession for Connection {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn is_usable(&self) -> bool {
        self.usable
    }

    async fn list_folders(&mut self) -> Result<Vec<Folder>> {
        // Servers with both extensions may leave the roles out unless they are asked for.
        let extended =
            self.capabilities.has("LIST-EXTENDED") && self.capabilities.has("SPECIAL-USE");
        let command = if extended {
            r#"LIST "" "*" RETURN (SPECIAL-USE)"#
        } else {
            r#"LIST "" "*""#
        };
        let mut folders: Vec<Folder> = Vec::new();
        self.run(command, |response, raw| {
            if let Response::MailboxData(MailboxDatum::List(data)) = response {
                folders.push(folder(data, raw));
            }
        })
        .await?;
        Ok(folders)
    }

    async fn select(&mut self, folder: &str) -> Result<Selected> {
        let mut command = format!("SELECT {}", quote(folder)?);
        let condstore = self.capabilities.has("CONDSTORE");
        if condstore {
            command += " (CONDSTORE)";
        }
        let mut uid_validity = None;
        let mut selected = Selected {
            uid_validity: 0,
            uid_next: None,
            exists: 0,
            highest_modseq: None,
            permanent_flags: None,
        };
        self.run(&command, |response, _| match response {
            Response::MailboxData(MailboxDatum::Exists(count)) => selected.exists = *count,
            Response::Data { outcome, .. } => match &outcome.code {
                Some(ResponseCode::UidValidity(value)) => uid_validity = Some(*value),
                Some(ResponseCode::UidNext(value)) => selected.uid_next = Some(*value),
                // 0 is not valid, but some servers mean by it that they do not count.
                Some(ResponseCode::HighestModSeq(value)) if condstore && *value > 0 => {
                    selected.highest_modseq = Some(*value);
                }
                Some(ResponseCode::PermanentFlags(flags)) => {
                    selected.permanent_flags =
                        Some(flags.iter().map(ToString::to_string).collect());
                }
                _ => {}
            },
            _ => {}
        })
        .await?;
        // Without it, UIDs could mean other messages tomorrow.
        selected.uid_validity = uid_validity.ok_or(ImapError::Unsupported("permanent UIDs"))?;
        Ok(selected)
    }

    async fn fetch(&mut self, uids: &UidSet, items: &[Item]) -> Result<Vec<Message>> {
        let names: Vec<_> = items.iter().map(|item| item_name(*item)).collect();
        let command = format!("UID FETCH {uids} (UID {})", names.join(" "));
        self.run_fetch(&command, uids).await
    }

    async fn changed_flags(&mut self, uids: &UidSet, since: u64) -> Result<Vec<Message>> {
        if !self.capabilities.has("CONDSTORE") {
            return Err(ImapError::Unsupported("CONDSTORE"));
        }
        let command = format!("UID FETCH {uids} (UID FLAGS) (CHANGEDSINCE {since})");
        self.run_fetch(&command, uids).await
    }

    async fn existing_uids(&mut self, uids: &UidSet) -> Result<Vec<u32>> {
        let mut found = BTreeSet::new();
        self.run(&format!("UID SEARCH UID {uids}"), |response, _| {
            if let Response::MailboxData(MailboxDatum::Search(list)) = response {
                found.extend(list.iter().copied().filter(|&uid| uids.contains(uid)));
            }
        })
        .await?;
        Ok(found.into_iter().collect())
    }

    async fn set_flag(&mut self, uids: &UidSet, flag: Flag, value: bool) -> Result<()> {
        let sign = if value { '+' } else { '-' };
        let name = flag.name();
        // The new flags are known, so the server does not have to send them.
        self.run(
            &format!("UID STORE {uids} {sign}FLAGS.SILENT ({name})"),
            |_, _| {},
        )
        .await
    }

    async fn move_to(&mut self, uids: &UidSet, folder: &str) -> Result<Option<Copied>> {
        if !self.capabilities.has("MOVE") {
            return Err(ImapError::Unsupported("MOVE"));
        }
        self.run_copy("UID MOVE", uids, folder).await
    }

    async fn copy_to(&mut self, uids: &UidSet, folder: &str) -> Result<Option<Copied>> {
        self.run_copy("UID COPY", uids, folder).await
    }

    async fn delete(&mut self, uids: &UidSet) -> Result<()> {
        if self.capabilities.has("UIDPLUS") {
            self.mark_deleted(uids, true).await?;
            let result = self.run(&format!("UID EXPUNGE {uids}"), |_, _| {}).await;
            return self.unless_kept(uids, result).await;
        }
        // EXPUNGE deletes everything that is marked, so nothing else may be at that moment. If this
        // ends halfway, the others have only lost their mark.
        let mut others = self.marked_deleted().await?;
        others.retain(|&uid| !uids.contains(uid));
        let others = UidSet::from_uids(others);
        if let Some(others) = &others {
            self.mark_deleted(others, false).await?;
        }
        self.mark_deleted(uids, true).await?;
        let result = self.run("EXPUNGE", |_, _| {}).await;
        if let Some(others) = &others
            && self.usable
        {
            self.mark_deleted(others, true).await?;
        }
        self.unless_kept(uids, result).await
    }

    async fn create_folder(&mut self, name: &str) -> Result<()> {
        self.run(&format!("CREATE {}", quote(name)?), |_, _| {})
            .await
    }

    async fn rename_folder(&mut self, name: &str, new: &str) -> Result<()> {
        let command = format!("RENAME {} {}", quote(name)?, quote(new)?);
        self.run(&command, |_, _| {}).await
    }

    async fn delete_folder(&mut self, name: &str) -> Result<()> {
        self.run(&format!("DELETE {}", quote(name)?), |_, _| {})
            .await
    }

    async fn subscribe(&mut self, name: &str, value: bool) -> Result<()> {
        let command = if value { "SUBSCRIBE" } else { "UNSUBSCRIBE" };
        self.run(&format!("{command} {}", quote(name)?), |_, _| {})
            .await
    }

    async fn idle(&mut self, stop: impl Future<Output = ()> + Send) -> Result<bool> {
        enum Event {
            /// The server has started to wait for changes.
            Ready,
            Changed,
            Nothing,
            End(Result<()>),
        }

        if !self.capabilities.has("IDLE") {
            return Err(ImapError::Unsupported("IDLE"));
        }
        let id = self.start("IDLE").await?;
        let mut stop = pin!(stop);
        let mut farewell = None;
        let (mut is_ready, mut is_ending) = (false, false);
        let (mut has_changed, mut is_stopped) = (false, false);
        loop {
            if is_ready && !is_ending && (has_changed || is_stopped) {
                is_ending = true;
                self.patience.set_unlimited(false);
                let done = self.session.run_command_untagged("DONE").await;
                done.map_err(|error| ImapError::from_send(&error))?;
            }
            let read = self.read(&mut farewell, |response, _| match response {
                Response::Continue { .. } => Event::Ready,
                // The numbers are not UIDs. They only show that there is something to look for.
                Response::MailboxData(MailboxDatum::Exists(_))
                | Response::Expunge(_)
                | Response::Vanished { .. }
                | Response::Fetch(..) => Event::Changed,
                other => end_of(&id, other).map_or(Event::Nothing, Event::End),
            });
            let event = tokio::select! {
                biased;
                event = read => event?,
                () = &mut stop, if !is_stopped => {
                    is_stopped = true;
                    continue;
                }
            };
            match event {
                Some(Event::Ready) if !is_ready => {
                    is_ready = true;
                    self.patience.set_unlimited(true);
                }
                Some(Event::Changed) => has_changed = true,
                Some(Event::End(result)) => {
                    self.patience.set_unlimited(false);
                    self.usable = farewell.is_none();
                    result?;
                    // A server that does not wait would be asked again and again.
                    return if is_ending {
                        Ok(has_changed)
                    } else {
                        Err(ImapError::InvalidResponse)
                    };
                }
                // After a farewell, nothing but the end of the connection follows.
                None => self.patience.set_unlimited(false),
                _ => {}
            }
        }
    }

    async fn noop(&mut self) -> Result<()> {
        self.run("NOOP", |_, _| {}).await
    }

    async fn logout(mut self) -> Result<()> {
        match self.run("LOGOUT", |_, _| {}).await {
            // The server may close the connection before it confirms.
            Err(ImapError::Closed(_)) => Ok(()),
            other => other,
        }
    }
}

/// The bytes that a response was parsed from. The parser returns quoted strings with their escape
/// characters and does not say which strings were quoted. In a literal the same characters belong
/// to the text.
#[derive(Clone, Copy)]
struct Raw<'a>(&'a [u8]);

impl Raw<'_> {
    /// Returns the meaning of a string that the parser took from these bytes.
    fn bytes(self, parsed: &[u8]) -> Vec<u8> {
        // The address shows where the string was. One that the parser had to change is elsewhere.
        let offset = (parsed.as_ptr() as usize).checked_sub(self.0.as_ptr() as usize);
        let before = offset.and_then(|offset| self.0.get(offset.checked_sub(1)?));
        if before != Some(&b'"') {
            return parsed.to_vec();
        }
        let mut bytes = parsed.iter().copied();
        let unescaped = iter::from_fn(|| match bytes.next()? {
            b'\\' => bytes.next(),
            byte => Some(byte),
        });
        unescaped.collect()
    }

    fn text(self, parsed: &str) -> String {
        String::from_utf8_lossy(&self.bytes(parsed.as_bytes())).into_owned()
    }
}

pub(super) fn capability_names<'a>(
    capabilities: &'a [Capability<'_>],
) -> impl Iterator<Item = String> + 'a {
    capabilities.iter().map(|capability| match capability {
        Capability::Imap4rev1 => "IMAP4REV1".to_owned(),
        Capability::Auth(name) => format!("AUTH={name}"),
        Capability::Atom(name) => name.to_string(),
    })
}

pub(super) fn refusal(outcome: &Outcome<'_>) -> Refusal {
    let code = match &outcome.code {
        Some(ResponseCode::Alert) => Some("ALERT"),
        Some(ResponseCode::TryCreate) => Some("TRYCREATE"),
        // The others do not occur when something fails.
        Some(_) => Some("OTHER"),
        None => None,
    };
    Refusal::new(code, outcome.information.as_deref().unwrap_or_default())
}

/// Where the message is that an APPEND command has added.
fn appended(response: &Response<'_>) -> Option<(u32, u32)> {
    let Response::Done { outcome, .. } = response else {
        return None;
    };
    match &outcome.code {
        Some(ResponseCode::AppendUid(uid_validity, uids)) => match uids[..] {
            [UidSetMember::Uid(uid)] => Some((*uid_validity, uid)),
            _ => None,
        },
        _ => None,
    }
}

/// Combines the UIDs of two sets in their order. Returns `None` if they do not match.
fn pairs(old: &[UidSetMember], new: &[UidSetMember]) -> Option<Vec<(u32, u32)>> {
    /// More than one command ever moves. Ranges can claim to have billions.
    const MAX: usize = 100_000;
    let all = |set: &[UidSetMember]| -> Vec<u32> {
        let uids = set.iter().flat_map(|member| match member {
            UidSetMember::Uid(uid) => *uid..=*uid,
            UidSetMember::UidRange(range) => {
                // The order of the bounds has no meaning.
                *range.start().min(range.end())..=*range.start().max(range.end())
            }
        });
        uids.take(MAX + 1).collect()
    };
    let (old, new) = (all(old), all(new));
    (old.len() == new.len() && old.len() <= MAX).then(|| old.into_iter().zip(new).collect())
}

fn quote(text: &str) -> Result<String> {
    if text.contains(['\0', '\r', '\n']) {
        return Err(ImapError::InvalidInput);
    }
    let escaped = text.replace('\\', r"\\").replace('"', "\\\"");
    Ok(format!("\"{escaped}\""))
}

fn folder(data: &imap_proto::MailboxListData<'_>, raw: Raw<'_>) -> Folder {
    let mut role = (data.name == "INBOX").then_some(FolderRole::Inbox);
    let mut selectable = true;
    for attribute in &data.name_attributes {
        let found = match attribute {
            NameAttribute::All => FolderRole::All,
            NameAttribute::Archive => FolderRole::Archive,
            NameAttribute::Drafts => FolderRole::Drafts,
            NameAttribute::Flagged => FolderRole::Flagged,
            NameAttribute::Junk => FolderRole::Junk,
            NameAttribute::Sent => FolderRole::Sent,
            NameAttribute::Trash => FolderRole::Trash,
            NameAttribute::NoSelect => {
                selectable = false;
                continue;
            }
            NameAttribute::Extension(name) => {
                selectable &= !name.eq_ignore_ascii_case(r"\NonExistent");
                continue;
            }
            _ => continue,
        };
        role.get_or_insert(found);
    }
    Folder {
        name: raw.text(&data.name),
        delimiter: data.delimiter.as_ref().map(|text| raw.text(text)),
        role,
        selectable,
    }
}

/// See [`Item::Headers`].
const HEADERS: &[&str] = &[
    "SUBJECT",
    "FROM",
    "TO",
    "CC",
    "MESSAGE-ID",
    "IN-REPLY-TO",
    "REFERENCES",
    "X-COLIMAIL-DRAFT",
    "X-MICROSOFT-ORIGINAL-MESSAGE-ID",
];

fn item_name(item: Item) -> Cow<'static, str> {
    let name = match item {
        Item::Flags => "FLAGS",
        Item::ModSeq => "MODSEQ",
        Item::ReceivedAt => "INTERNALDATE",
        Item::Size => "RFC822.SIZE",
        Item::Headers(others) => {
            let names = [HEADERS, others].concat().join(" ").to_ascii_uppercase();
            return format!("BODY.PEEK[HEADER.FIELDS ({names})]").into();
        }
        Item::Attachments => "BODYSTRUCTURE",
        Item::GmailMessageId => "X-GM-MSGID",
        // PEEK keeps the message unread.
        Item::Body => "BODY.PEEK[]",
    };
    name.into()
}

/// Adds what one FETCH response says. Servers can send several for a message, and also for messages
/// that nobody asked about when their flags change.
fn merge(
    messages: &mut BTreeMap<u32, Message>,
    uids: &UidSet,
    attributes: &[AttributeValue<'_>],
    raw: Raw<'_>,
) {
    let uid = attributes.iter().find_map(|attribute| match attribute {
        AttributeValue::Uid(uid) => Some(*uid),
        _ => None,
    });
    let Some(uid) = uid.filter(|&uid| uids.contains(uid)) else {
        return;
    };
    let message = messages.entry(uid).or_insert_with(|| Message {
        uid,
        ..Message::default()
    });
    for attribute in attributes {
        match attribute {
            AttributeValue::Flags(names) => message.flags = Some(flags(names)),
            AttributeValue::ModSeq(value) => message.modseq = Some(*value),
            AttributeValue::InternalDate(text) => message.received_at = parse_date(text),
            AttributeValue::Rfc822Size(size) => message.size = Some(*size),
            AttributeValue::BodyStructure(value) => {
                message.has_attachments = Some(has_attachments(value));
            }
            AttributeValue::BodySection {
                section: Some(SectionPath::Full(MessageSection::Header)),
                data: Some(data),
                ..
            } => message.headers = Some(raw.bytes(data)),
            AttributeValue::GmailMsgId(id) => message.gmail_message_id = Some(*id),
            AttributeValue::BodySection {
                section: None,
                data: Some(data),
                ..
            } => message.body = Some(raw.bytes(data)),
            _ => {}
        }
    }
}

fn flags<S: AsRef<str>>(names: &[S]) -> Flags {
    let has = |flag: &str| {
        names
            .iter()
            .any(|name| name.as_ref().eq_ignore_ascii_case(flag))
    };
    Flags {
        seen: has(r"\Seen"),
        flagged: has(r"\Flagged"),
        answered: has(r"\Answered"),
        draft: has(r"\Draft"),
        deleted: has(r"\Deleted"),
    }
}

fn flag_names(flags: Flags) -> String {
    let names = [
        (flags.seen, r"\Seen"),
        (flags.flagged, r"\Flagged"),
        (flags.answered, r"\Answered"),
        (flags.draft, r"\Draft"),
        (flags.deleted, r"\Deleted"),
    ];
    let names: Vec<_> = names
        .into_iter()
        .filter_map(|(is_set, name)| is_set.then_some(name))
        .collect();
    names.join(" ")
}

/// Parses a date like ` 7-Feb-1994 22:43:04 +0100`.
fn parse_date(text: &str) -> Option<i64> {
    let date = DateTime::parse_from_str(text.trim(), "%d-%b-%Y %H:%M:%S %z").ok()?;
    Some(date.timestamp())
}

/// Whether a message has a part that a mail program would show as an attachment.
fn has_attachments(structure: &BodyStructure<'_>) -> bool {
    let (common, text, is_message) = match structure {
        BodyStructure::Multipart { bodies, .. } => return bodies.iter().any(has_attachments),
        BodyStructure::Text { common, .. } => (common, true, false),
        BodyStructure::Basic { common, .. } => (common, false, false),
        BodyStructure::Message { common, .. } => (common, false, true),
    };
    let disposition = common.disposition.as_ref();
    let is = |name: &str| disposition.is_some_and(|value| value.ty.eq_ignore_ascii_case(name));
    let named = |params: &BodyParams<'_>| {
        let names = params.iter().flatten().map(|(name, _)| name);
        names.into_iter().any(|name| {
            // With RFC 2231, the parameter can also be called `name*` or `name*0`.
            let name = name.split('*').next().unwrap_or_default();
            name.eq_ignore_ascii_case("name") || name.eq_ignore_ascii_case("filename")
        })
    };
    let has_name = named(&common.ty.params) || disposition.is_some_and(|d| named(&d.params));
    // Pictures in the text are inline, and usually have a name nevertheless.
    is("attachment") || is_message || (!is("inline") && (has_name || !text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_parsed() {
        for (text, expected) in [
            ("01-Jan-1970 00:00:10 +0000", Some(10)),
            (" 1-Jan-1970 01:00:00 +0100", Some(0)),
            ("17-Jul-1996 02:44:25 -0700", Some(837_596_665)),
            ("yesterday", None),
        ] {
            assert_eq!(parse_date(text), expected, "{text}");
        }
    }

    #[test]
    fn names_cannot_inject_commands() {
        assert_eq!(quote(r#"a "b" \c"#).unwrap(), r#""a \"b\" \\c""#);
        for name in ["a\r\nA1 LOGOUT", "a\n", "a\0"] {
            assert!(matches!(quote(name), Err(ImapError::InvalidInput)));
        }
    }
}
