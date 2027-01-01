//! What is left if the application is killed while the session is refreshed. This is a test binary
//! of its own, because it starts itself again as the process that is killed.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    thread,
};

use mail_store::{Secret, SecretError, SecretStore, USER_SESSION};
use mail_test_server::{FakeSupabase, UserFault};
use secrecy::ExposeSecret;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};
use user_session::{Server, Status, UserSession};

const EMAIL: &str = "user@example.com";
const DIRECTORY: &str = "COLIMAIL_TEST_SECRETS";
const SERVER: &str = "COLIMAIL_TEST_SERVER";
const STOPS: &str = "COLIMAIL_TEST_STOPS";
const SAVING: &str = "about to save";
const SAVED: &str = "has saved";

/// A keyring that outlives the process. Like that of the system, it replaces entries at once.
struct Files {
    directory: PathBuf,
    /// At which message to stop forever.
    stops: Option<String>,
}

impl Files {
    fn new(directory: &Path) -> Self {
        Self {
            directory: directory.to_owned(),
            stops: env::var(STOPS).ok(),
        }
    }

    fn reach(&self, place: &str) {
        if self.stops.as_deref() == Some(place) {
            eprintln!("{place}");
            loop {
                thread::park();
            }
        }
    }
}

fn failed(error: io::Error) -> SecretError {
    SecretError::Failed(error.to_string())
}

impl SecretStore for Files {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        match fs::read(self.directory.join(name)) {
            Ok(value) => Ok(Some(Secret::new(value))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        self.reach(SAVING);
        let new = self.directory.join("new");
        fs::write(&new, value).map_err(failed)?;
        fs::rename(new, self.directory.join(name)).map_err(failed)?;
        self.reach(SAVED);
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        fs::remove_file(self.directory.join(name)).map_err(failed)
    }
}

fn open(url: &str, directory: &Path) -> UserSession {
    let server = Server::new(url, FakeSupabase::KEY);
    UserSession::new(server, Arc::new(Files::new(directory)))
}

fn start_process(server: &FakeSupabase, directory: &Path, stops: &str) -> Child {
    Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "a_killed_process_does_not_sign_out",
            "--nocapture",
        ])
        .env(DIRECTORY, directory)
        .env(SERVER, server.url())
        .env(STOPS, stops)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

#[tokio::test]
async fn a_killed_process_does_not_sign_out() {
    if let Some(directory) = env::var_os(DIRECTORY) {
        let session = open(&env::var(SERVER).unwrap(), directory.as_ref());
        let _ = session.access_token().await;
        return;
    }

    // While the server answers, just before the new token is saved, and right afterwards.
    for stops in ["", SAVING, SAVED] {
        let server = FakeSupabase::start().await;
        let directory = tempfile::tempdir().unwrap();
        let entry = || fs::read(directory.path().join(USER_SESSION)).unwrap();
        let session = open(&server.url(), directory.path());
        server.set_lifetime(60);
        session.request_code(EMAIL, "en").await.unwrap();
        let code = server.code(EMAIL).unwrap().into();
        session.sign_in_with_code(EMAIL, &code, "en").await.unwrap();
        server.set_lifetime(3600);
        let before = entry();

        // Twice, so that the old token is used again and again if it has to be.
        for _ in 0..2 {
            if stops == SAVED && entry() != before {
                break;
            }
            let count = server.requests().len();
            if stops.is_empty() {
                server.fail(UserFault::Hold);
            }
            let mut process = start_process(&server, directory.path(), stops);
            // The server has replaced the refresh token by then.
            server.received(count + 1).await;
            if !stops.is_empty() {
                let output = BufReader::new(process.stderr.take().unwrap());
                let mut lines = output.lines();
                while lines.next_line().await.unwrap().expect("it goes on") != stops {}
            }
            process.kill().await.unwrap();
            assert_eq!(entry() == before, stops != SAVED, "{stops}");
        }

        let session = open(&server.url(), directory.path());
        let email = EMAIL.to_owned();
        assert_eq!(session.status().await.unwrap(), Status::SignedIn { email });
        let token = session.access_token().await.unwrap();
        assert!(server.accepts(token.expose_secret()), "{stops}");
        assert_eq!(server.session_count(), 1);
    }
}
