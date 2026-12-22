//! Messages that are being written (DESIGN.md section 8). Every one has a window of its own, and
//! what must not depend on that window is kept here: the account it was started for and the
//! pictures in its text.
//!
//! Pictures never are in the HTML of the text, which refers to them as `cid:<id>`. The ID becomes
//! the Content-ID when the message is built. For now they stay in memory, as the text itself does
//! in its window. Saving drafts (P4-2) replaces that by encrypted files without changing the IDs.

use std::{
    collections::HashMap,
    fmt::Write,
    sync::{Mutex, MutexGuard, PoisonError},
};

use mail_render::picture_type;
use serde::Serialize;
use ts_rs::TS;

use crate::{Error, Result, View, api::Api};

/// The largest picture that can be put into the text. The interface also limits their sum
/// (`compose/images.ts`).
pub const MAX_PICTURE_BYTES: usize = 10 * 1024 * 1024;

/// What a compose window starts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ComposeStart {
    /// The account that was in use, if any.
    pub account_id: Option<i64>,
}

struct Picture {
    content_type: &'static str,
    data: Vec<u8>,
}

struct Message {
    start: ComposeStart,
    is_unfinished: bool,
    pictures: HashMap<String, Picture>,
}

#[derive(Default)]
struct State {
    last_id: u32,
    messages: HashMap<u32, Message>,
}

#[derive(Default)]
pub(crate) struct Compositions(Mutex<State>);

impl Compositions {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, account_id: Option<i64>) -> u32 {
        let mut state = self.state();
        state.last_id += 1;
        let id = state.last_id;
        let message = Message {
            start: ComposeStart { account_id },
            is_unfinished: false,
            pictures: HashMap::new(),
        };
        state.messages.insert(id, message);
        id
    }

    fn with<T>(&self, id: u32, work: impl FnOnce(&mut Message) -> T) -> Result<T> {
        let mut state = self.state();
        let message = state.messages.get_mut(&id);
        Ok(work(message.ok_or(Error::MessageNotFound)?))
    }

    fn add_picture(&self, id: u32, data: Vec<u8>) -> Result<String> {
        if data.len() > MAX_PICTURE_BYTES {
            return Err(Error::PictureTooLarge);
        }
        // By its content: the name and type of a file can claim anything.
        let content_type = picture_type(&data).ok_or(Error::NotAPicture)?;
        let picture = Picture { content_type, data };
        let picture_id = random_id();
        self.with(id, |message| {
            message.pictures.insert(picture_id.clone(), picture);
        })?;
        Ok(picture_id)
    }

    fn picture(&self, id: &str) -> Option<View> {
        let state = self.state();
        let mut messages = state.messages.values();
        let picture = messages.find_map(|message| message.pictures.get(id))?;
        Some(View {
            status: 200,
            content_type: picture.content_type,
            body: picture.data.clone(),
        })
    }
}

/// Unique among all messages of everybody, as a Content-ID has to be.
fn random_id() -> String {
    (0..4).fold(String::new(), |mut id, _| {
        write!(id, "{:08x}", fastrand::u32(..)).expect("a string takes everything");
        id
    })
}

impl Api {
    /// Starts a message and returns the ID that the other functions take.
    pub fn open_composition(&self, account_id: Option<i64>) -> u32 {
        self.compositions().open(account_id)
    }

    pub fn query_composition(&self, id: u32) -> Result<ComposeStart> {
        self.compositions()
            .with(id, |message| message.start.clone())
    }

    /// Whether something would be lost if the message was closed now.
    pub fn set_unfinished(&self, id: u32, value: bool) -> Result<()> {
        self.compositions()
            .with(id, |message| message.is_unfinished = value)
    }

    pub fn is_unfinished(&self, id: u32) -> bool {
        self.compositions()
            .with(id, |message| message.is_unfinished)
            .unwrap_or(false)
    }

    /// Forgets a message with its pictures.
    pub fn close_composition(&self, id: u32) {
        self.compositions().state().messages.remove(&id);
    }

    /// Keeps a picture for the text of a message and returns its ID. It stays until the message is
    /// closed, even if it is deleted from the text, because undoing that brings it back.
    pub fn add_picture(&self, id: u32, data: Vec<u8>) -> Result<String> {
        self.compositions().add_picture(id, data)
    }

    /// Answers a request for `/<id>`, a picture in a message that is being written.
    pub fn composed_picture(&self, path: &str) -> View {
        let picture = self.compositions().picture(path.trim_start_matches('/'));
        picture.unwrap_or_else(View::missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

    #[test]
    fn a_picture_lives_as_long_as_its_message() {
        let all = Compositions::default();
        let (first, second) = (all.open(Some(7)), all.open(None));
        assert_ne!(first, second);
        let picture = all.add_picture(first, PNG.to_vec()).unwrap();
        let again = all.add_picture(first, PNG.to_vec()).unwrap();
        assert_ne!(picture, again);
        let view = all.picture(&picture).unwrap();
        assert_eq!((view.content_type, &*view.body), ("image/png", PNG));
        all.state().messages.remove(&second);
        assert!(all.picture(&picture).is_some());
        all.state().messages.remove(&first);
        assert!(all.picture(&picture).is_none());
        assert!(matches!(
            all.add_picture(first, PNG.to_vec()),
            Err(Error::MessageNotFound)
        ));
    }

    #[test]
    fn only_bitmaps_of_a_reasonable_size_are_taken() {
        let all = Compositions::default();
        let id = all.open(None);
        for bad in ["<svg xmlns='http://www.w3.org/2000/svg'/>", "<html>", ""] {
            let result = all.add_picture(id, bad.as_bytes().to_vec());
            assert!(matches!(result, Err(Error::NotAPicture)), "{bad}");
        }
        let mut large = PNG.to_vec();
        large.resize(MAX_PICTURE_BYTES, 0);
        all.add_picture(id, large.clone()).unwrap();
        large.push(0);
        assert!(matches!(
            all.add_picture(id, large),
            Err(Error::PictureTooLarge)
        ));
    }
}
