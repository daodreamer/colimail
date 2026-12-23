//! Turns events into lines, without anything that does not look like it was made for them.

use std::{
    fmt::{self, Write},
    sync::Arc,
};

use chrono::{SecondsFormat, Utc};
use tracing::{
    Event, Level, Metadata, Subscriber,
    field::{Field, Visit},
    level_filters::LevelFilter,
};
use tracing_subscriber::{Layer, layer::Context};

use crate::queue::Queue;

/// The crates of this repository. Libraries are not trusted with the log.
const SOURCES: [&str; 6] = [
    "colimail_desktop",
    "mail_engine",
    "mail_log",
    "mail_proto",
    "mail_render",
    "mail_store",
];
const LONGEST_TEXT: usize = 300;
const REMOVED: &str = "(removed)";

/// Whether a text can go into the log. Descriptions of errors only have such characters, but
/// addresses, paths, quotations and texts in most languages have others.
pub fn is_plain(text: &str) -> bool {
    let is_expected = |c: char| c.is_ascii_alphanumeric() || " _-.,:;()'".contains(c);
    text.len() <= LONGEST_TEXT && text.chars().all(is_expected)
}

/// Starts a line for something that happens now.
pub fn start(level: Level, source: &str) -> String {
    let time = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    format!("{time} {level:<5} {source}: ")
}

/// Writes what this application logs into the queue.
pub struct Lines(pub Arc<Queue>);

impl<S: Subscriber> Layer<S> for Lines {
    fn enabled(&self, metadata: &Metadata<'_>, _: Context<'_, S>) -> bool {
        let source = metadata.target().split("::").next().unwrap_or_default();
        metadata.is_event() && *metadata.level() <= Level::INFO && SOURCES.contains(&source)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::INFO)
    }

    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let metadata = event.metadata();
        let mut values = Values::default();
        event.record(&mut values);
        let start = start(*metadata.level(), metadata.target());
        let Values { message, others } = values;
        self.0.add(format!("{start}{message}{others}\n"));
    }
}

#[derive(Default)]
struct Values {
    message: String,
    others: String,
}

impl Values {
    fn add(&mut self, field: &Field, value: impl fmt::Display) {
        // Writing to a string cannot fail.
        let _ = write!(self.others, " {}={value}", field.name());
    }
}

impl Visit for Values {
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.add(field, value);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.add(field, value);
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.add(field, value);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        let value = if is_plain(value) { value } else { REMOVED };
        if field.name() == "message" {
            value.clone_into(&mut self.message);
        } else {
            self.add(field, format_args!("\"{value}\""));
        }
    }

    /// Also gets the message, and values that are logged with `%`.
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.record_str(field, &format!("{value:?}"));
    }
}

#[cfg(test)]
mod tests {
    use tracing::{debug, info, warn};
    use tracing_subscriber::{Registry, layer::SubscriberExt};

    use super::*;

    fn logged(work: impl FnOnce()) -> Vec<String> {
        let queue = Arc::new(Queue::default());
        let subscriber = Registry::default().with(Lines(Arc::clone(&queue)));
        tracing::subscriber::with_default(subscriber, work);
        // There has to be one to wait for.
        queue.add(String::new());
        let mut lines = Vec::new();
        queue.write_next(|line| {
            lines.push(line.to_owned());
            Ok(())
        });
        lines.pop();
        lines
    }

    #[test]
    fn lines_say_when_what_happened_where() {
        let error = "the server cannot be reached: timed out";
        let lines = logged(|| {
            warn!(target: "mail_engine::tasks", account = 3, code = "x_y", ok = true, %error, "sync failed");
        });
        let (time, rest) = lines[0].split_once(' ').unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(time).is_ok(), "{time}");
        let expected = format!(
            "WARN  mail_engine::tasks: sync failed account=3 code=\"x_y\" ok=true error=\"{error}\"\n"
        );
        assert_eq!(rest, expected);
    }

    #[test]
    fn only_this_application_is_logged() {
        let lines = logged(|| {
            info!(target: "async_imap", "a001 LOGIN user secret");
            info!(target: "mail_parser", "secret");
            info!(target: "mail_engine_x", "secret");
            debug!(target: "mail_engine", "details");
            info!(target: "mail_engine", "this one");
        });
        assert_eq!(lines.len(), 1);
        assert!(lines[0].ends_with(" INFO  mail_engine: this one\n"));
    }

    #[test]
    fn what_looks_private_is_left_out() {
        for text in [
            "user@example.com",
            r"C:\Users\somebody\mail.db",
            "/home/somebody/mail.db",
            "near \"word\"",
            "发票",
            "a\nb",
            "https://example.com/x",
            &"x".repeat(301),
        ] {
            let lines = logged(|| {
                info!(target: "mail_store", text, shown = %text, debug = ?text, "message");
                info!(target: "mail_store", "{text}");
            });
            let removed = "message text=\"(removed)\" shown=\"(removed)\" debug=\"(removed)\"\n";
            assert!(lines[0].ends_with(removed), "{lines:?}");
            assert!(lines[1].ends_with("mail_store: (removed)\n"), "{lines:?}");
        }
    }
}
