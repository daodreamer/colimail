//! What the protocol for messages serves (DESIGN.md section 7): the sanitized page of a message,
//! and its pictures. The shell adds the headers that isolate it.

use std::collections::HashMap;

use mail_render::{
    Heading, Page, Pictures, picture_type, print_html, print_text, remote_address, sanitize_html,
};
use mail_store::bodies::Attachment;
use tracing::debug;

use mail_proto::pictures::PictureError;

use crate::{
    Error, Result,
    api::{Api, Event},
    bodies::blocking,
};

const PAGE: &str = "text/html; charset=utf-8";

/// The answer to a request, as in HTTP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl View {
    /// There is nothing at this address.
    pub fn missing() -> Self {
        Self {
            status: 404,
            content_type: "text/plain",
            body: Vec::new(),
        }
    }

    pub(crate) fn page(html: String) -> Self {
        Self {
            status: 200,
            content_type: PAGE,
            body: html.into_bytes(),
        }
    }

    pub(crate) fn picture(data: Vec<u8>) -> Self {
        match picture_type(&data) {
            Some(content_type) => Self {
                status: 200,
                content_type,
                body: data,
            },
            None => Self::missing(),
        }
    }
}

/// Which attachments `cid:` addresses refer to. Pictures on other servers are only shown with the ID
/// of the message.
pub(crate) fn pictures(attachments: &[Attachment], remote: Option<i64>) -> Pictures {
    let attached: HashMap<_, _> = attachments
        .iter()
        .filter_map(|attachment| {
            let id = attachment.content_id.clone()?;
            Some((id, format!("/picture/{}", attachment.id)))
        })
        .collect();
    Pictures { remote, attached }
}

/// The same for the pictures of a draft.
pub(crate) fn draft_pictures(
    ids: impl IntoIterator<Item = String>,
    remote: Option<i64>,
) -> Pictures {
    let attached = ids.into_iter().map(|id| {
        let address = format!("/draft/{id}");
        (id, address)
    });
    Pictures {
        remote,
        attached: attached.collect(),
    }
}

/// Large messages take a while.
pub(crate) async fn page(html: String, pictures: Pictures) -> Result<Page> {
    blocking(move || Ok(sanitize_html(&html, pictures))).await
}

impl Api {
    /// Answers a request for `path?query`:
    /// - `/message/<id>`: the page of a message, with pictures from other servers if the query is
    ///   `remote`
    /// - `/picture/<attachment id>`: a picture in a message
    /// - `/draft/<id>`: a picture in a draft
    /// - `/quote/<draft id>`: the page of the message that a draft quotes
    /// - `/remote/<message id>?<encoded address>`: a picture of the message on another server
    pub async fn view(&self, path: &str, query: Option<&str>) -> View {
        let path = path.trim_start_matches('/');
        let (kind, id) = path.split_once('/').unwrap_or((path, ""));
        let result = match (kind, id.parse::<i64>()) {
            ("message", Ok(id)) => self.message_page(id, query == Some("remote")).await,
            ("picture", Ok(id)) => self.attached_picture(id).await,
            ("draft", _) => Ok(self.composed_picture(id).await),
            ("quote", Ok(id)) => self.quote_page(id).await,
            ("remote", Ok(id)) => self.remote_picture(id, query.unwrap_or_default()).await,
            _ => Err(Error::MessageNotFound),
        };
        result.unwrap_or_else(|error| {
            debug!(%error, "cannot show a part of a message");
            View::missing()
        })
    }

    async fn message_page(&self, id: i64, remote: bool) -> Result<View> {
        if let Some(draft) = self.unsent_draft(id).await? {
            let page = page(
                draft.html,
                draft_pictures(draft.pictures, remote.then_some(id)),
            )
            .await?;
            return Ok(View::page(page.html));
        }
        let body = self.bodies().open(id).await?;
        let body = body.ok_or(Error::NotDownloaded)?;
        let html = body.html.ok_or(Error::MessageNotFound)?;
        let page = page(html, pictures(&body.attachments, remote.then_some(id))).await?;
        Ok(View::page(page.html))
    }

    /// The page of a message for printing it, with what is said about it above. `is_plain` leaves its
    /// formats out, and `remote` is as in [`Self::view`]. Only what the user sees at the moment may
    /// be printed, because loading a picture tells the sender about it.
    pub async fn print_page(
        &self,
        id: i64,
        is_plain: bool,
        remote: bool,
        heading: Heading,
    ) -> Result<View> {
        let (html, text, pictures) = if let Some(draft) = self.unsent_draft(id).await? {
            let pictures = draft_pictures(draft.pictures, remote.then_some(id));
            (Some(draft.html), draft.text, pictures)
        } else {
            let body = self.bodies().open(id).await?;
            let body = body.ok_or(Error::NotDownloaded)?;
            (
                body.html,
                body.text,
                pictures(&body.attachments, remote.then_some(id)),
            )
        };
        let print = move || {
            Ok(match html.filter(|_| !is_plain) {
                Some(html) => print_html(&html, pictures, &heading),
                None => print_text(&text, &heading),
            })
        };
        Ok(View::page(blocking(print).await?))
    }

    async fn attached_picture(&self, id: i64) -> Result<View> {
        let file = self.bodies().attachment(id).await?;
        Ok(View::picture(file.ok_or(Error::NotDownloaded)?.data))
    }

    async fn remote_picture(&self, message_id: i64, query: &str) -> Result<View> {
        let address = remote_address(query).ok_or(Error::MessageNotFound)?;
        match self.pictures().fetch(address).await {
            Ok(data) => Ok(View::picture(data)),
            Err(error) => {
                debug!(%error, "cannot load a picture");
                let error = match error {
                    PictureError::ProxyUnknown => Error::ProxyUnknown,
                    PictureError::ProxyUnreachable => Error::ProxyUnreachable,
                    _ => return Ok(View::missing()),
                };
                let error = error.into();
                self.report(Event::PicturesFailed { message_id, error });
                Ok(View::missing())
            }
        }
    }
}
