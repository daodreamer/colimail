//! Texts that the user puts into messages. All accounts share them.

use mail_render::with_real_links;
use mail_store::templates::{self, Template};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Error, Result, api::Api};

/// As for signatures. Names are much shorter, but there is no need for another limit.
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TemplateView {
    pub id: i64,
    /// Never empty. Several can have the same.
    pub name: String,
    /// The text from the editor, or nothing if there is none.
    pub html: String,
}

/// The name as it is saved, in one line.
fn check(name: &str, html: &str) -> Result<String> {
    if name.len() + html.len() > MAX_BYTES {
        return Err(Error::TemplateTooLong);
    }
    let words: Vec<_> = name.split_whitespace().collect();
    if words.is_empty() {
        return Err(Error::TemplateUnnamed);
    }
    Ok(words.join(" "))
}

impl Api {
    /// The oldest one comes first.
    pub async fn query_templates(&self) -> Result<Vec<TemplateView>> {
        let all = self.store().read(templates::list).await?;
        let view = |Template { id, name, html }| TemplateView {
            id,
            name,
            html: with_real_links(&html).into_owned(),
        };
        Ok(all.into_iter().map(view).collect())
    }

    /// Returns the ID. The editor cleans the text whenever it reads it, as that of a message.
    pub async fn action_add_template(&self, name: &str, html: String) -> Result<i64> {
        let name = check(name, &html)?;
        let now = self.now();
        let add = self
            .store()
            .write(move |tx| templates::add(tx, &name, &html, now));
        Ok(add.await?)
    }

    /// Fails if it was deleted, which must not bring it back.
    pub async fn action_change_template(&self, template: TemplateView) -> Result<()> {
        let template = Template {
            id: template.id,
            name: check(&template.name, &template.html)?,
            html: template.html,
        };
        let now = self.now();
        let change = self
            .store()
            .write(move |tx| templates::change(tx, &template, now));
        if change.await? {
            Ok(())
        } else {
            Err(Error::TemplateGone)
        }
    }

    pub async fn action_delete_template(&self, id: i64) -> Result<()> {
        let delete = self.store().write(move |tx| templates::delete(tx, id));
        Ok(delete.await?)
    }
}
