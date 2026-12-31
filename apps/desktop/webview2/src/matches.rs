//! Marks text in the frames that [`crate::keys::watch_frames`] watches, without changing their
//! pages. Everything here must be called in the thread of the windows, except [`texts`].
//!
//! The texts are content of messages. Never log them.

use serde::Deserialize;
use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_11;

use crate::keys::call;

pub type Result = windows::core::Result<()>;

/// The object that only the script has.
const NAME: &str = "colimailMatches";
const SCRIPT: &str = include_str!("frame-matches.js");

/// The page that is in a frame now. For any later page of the frame, it does nothing.
#[derive(Clone)]
pub struct Frame {
    pub(crate) webview: ICoreWebView2_11,
    pub(crate) session: String,
    /// The world of the script in this page.
    pub(crate) context: i64,
}

impl Frame {
    /// `expression` must never be made of what a message says.
    fn evaluate(&self, expression: &str, done: impl FnOnce(String) + 'static) -> Result {
        let parameters = json!({
            "expression": expression,
            "contextId": self.context,
            "returnByValue": true,
        });
        let done = |answer: windows::core::Result<String>| {
            // Otherwise the page is gone already.
            if let Ok(answer) = answer {
                done(answer);
            }
        };
        call(
            &self.webview,
            &self.session,
            "Runtime.evaluate",
            &parameters,
            done,
        )
    }
}

pub(crate) fn script(origin: &str) -> String {
    // It ends like a statement.
    let function = SCRIPT.trim_end().trim_end_matches(';');
    format!("({function}\n)({}, {})", json!(NAME), json!(origin))
}

/// Asks for the texts of a page, which [`texts`] takes out of the answer.
pub fn read_texts(frame: &Frame, done: impl FnOnce(String) + 'static) -> Result {
    frame.evaluate(&format!("{NAME}.texts()"), done)
}

/// Takes a while for long pages.
pub fn texts(answer: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct Answer {
        result: Outcome,
    }
    #[derive(Deserialize)]
    struct Outcome {
        value: Vec<String>,
    }
    serde_json::from_str(answer).map_or_else(|_| Vec::new(), |it: Answer| it.result.value)
}

/// Marks these places and nothing else, each with the number of its text, its start and its end.
pub fn mark(frame: &Frame, places: &[[u32; 3]]) -> Result {
    let places = Value::from_iter(places.iter().map(|place| place.to_vec()));
    frame.evaluate(&format!("{NAME}.mark({places})"), |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_come_out_of_an_answer() {
        let answer = r#"{"result":{"type":"object","value":["a \"b\"","港口 😀"]}}"#;
        assert_eq!(texts(answer), ["a \"b\"", "港口 😀"]);
        for bad in [
            "",
            r#"{"result":{"type":"object","subtype":"error"},"exceptionDetails":{}}"#,
            r#"{"result":{"value":[1]}}"#,
        ] {
            assert!(texts(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn the_script_gets_everything_as_values() {
        let script = script("http://a.example/\"");
        let call = "\n)(\"colimailMatches\", \"http://a.example/\\\"\")";
        assert!(script.ends_with(call), "{script}");
    }
}
