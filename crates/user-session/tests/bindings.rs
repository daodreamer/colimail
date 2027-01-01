//! The TypeScript types of the interface must match the Rust ones. To update them, run
//! `COLIMAIL_UPDATE_BINDINGS=1 cargo test -p user-session --test bindings`. Different line breaks do
//! not count.

use std::{env, fs, path::Path};

use ts_rs::{Config, TS};
use user_session::Status;

#[test]
fn typescript_types_are_current() {
    let config = Config::new().with_large_int("number");
    let code = Status::export_to_string(&config).unwrap();
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/src/bindings");
    let path = directory.join(format!("{}.ts", Status::ident(&config)));
    if env::var_os("COLIMAIL_UPDATE_BINDINGS").is_some() {
        fs::write(&path, code).unwrap();
        return;
    }
    let file = fs::read_to_string(&path).unwrap_or_default();
    let hint = "outdated, see the comment at the top of this file";
    assert_eq!(file.replace("\r\n", "\n"), code, "{hint}");
}
