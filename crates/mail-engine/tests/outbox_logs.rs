//! Logs must not say anything about messages that are sent. This is a test binary of its own
//! because it records everything that the process logs.

#[path = "support/outbox.rs"]
#[allow(dead_code, reason = "shared with other tests")]
mod support;

use std::sync::Arc;

use mail_engine::outbox::OutboxState;
use mail_test_server::{Fault, SmtpStep, Step};

use support::*;

#[derive(Clone, Default)]
struct Recorder(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Recorder {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Servers like to repeat addresses and parts of the message when they refuse it.
#[tokio::test]
async fn logs_say_nothing_about_messages() {
    let recorder = Recorder::default();
    let writer = recorder.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let fixture = Fixture::new().await;
    for step in [
        SmtpStep::Mail,
        SmtpStep::Rcpt,
        SmtpStep::Data,
        SmtpStep::End,
    ] {
        for code in [451, 550] {
            let reply = format!("{code} private a@example.com");
            fixture.smtp.fail(step, Fault::Reply(reply), 1);
        }
        fixture.send(fixture.content("private")).await;
        let entry = fixture.is(OutboxState::Failed).await;
        fixture.api().action_retry_sending(entry.id).await.unwrap();
        fixture.is_done().await;
    }
    fixture
        .server
        .always("APPEND", [Step::finish("NO private a@example.com")]);
    fixture
        .smtp
        .fail(SmtpStep::End, Fault::AcceptWith("private".to_owned()), 1);
    fixture.send(fixture.content("private")).await;
    let entry = fixture.is(OutboxState::Unknown).await;
    fixture.api().action_confirm_sent(entry.id).await.unwrap();
    fixture.is(OutboxState::Uncopied).await;

    let log = String::from_utf8(recorder.0.lock().unwrap().clone()).unwrap();
    for expected in ["message sent", "was not sent", "has no copy"] {
        assert!(log.contains(expected), "{expected:?} is not in\n{log}");
    }
    for private in ["private", "@example.com", "secret"] {
        let line = log.lines().find(|line| line.contains(private));
        assert!(line.is_none(), "{line:?}");
    }
}
