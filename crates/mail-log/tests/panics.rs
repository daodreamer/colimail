//! Panics must not quote anything. This is a test binary of its own, because the hook and the log
//! are those of the whole process. It starts itself again to read the standard error output.

use std::{env, fs, panic, process::Command, thread, time::Duration};

use mail_log::{Logger, replace_panic_hook};

const DIRECTORY: &str = "COLIMAIL_TEST_LOGS";

#[test]
fn panics_are_reported_without_values() {
    if let Some(directory) = env::var_os(DIRECTORY) {
        replace_panic_hook();
        let logger = Logger::start(directory.as_ref()).unwrap();
        logger.install();
        let secret = env::args().count().to_string() + "-marker";
        for work in [
            (|_| panic!("fixed text")) as fn(&str),
            |secret| panic!("the server sent {secret}"),
            |secret| assert_eq!(secret.parse::<u32>().unwrap(), 0),
            |secret| panic::panic_any(secret.to_owned()),
        ] {
            let secret = secret.clone();
            thread::spawn(move || work(&secret)).join().unwrap_err();
        }
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .env(DIRECTORY, dir.path())
        .arg("--nocapture")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = fs::read_to_string(dir.path().join("colimail-000001.log")).unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    for text in [log, errors] {
        assert_eq!(text.matches("panicked at ").count(), 4, "{text}");
        assert!(text.contains("tests/panics.rs:"), "{text}");
        assert!(text.contains(": fixed text\n"), "{text}");
        assert!(!text.contains("marker"), "{text}");
    }
    // Without a logger that is installed, there is nothing to wait for.
    assert!(mail_log::flush(Duration::ZERO));
}
