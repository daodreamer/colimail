use std::{env, fs, path::PathBuf};

use serde_json::{Map, Value};

/// Names the file with the OAuth clients that go into the program, in the format of
/// `oauth2_credentials.json.example`.
const CREDENTIALS: &str = "COLIMAIL_BUNDLED_OAUTH_CREDENTIALS";

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets it"));
    let file = out.join("oauth2_credentials.json");
    fs::write(file, credentials().to_string()).expect("cannot write the OAuth credentials");
    if env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|it| it == "msvc") {
        // As much as the main thread has on macOS and Linux. Windows gives it 1 MB, and every command
        // of the interface starts there.
        println!("cargo:rustc-link-arg-bins=/STACK:{}", 8 * 1024 * 1024);
    }
    tauri_build::build();
}

/// Only what is needed, or an empty object without the file. Messages must not quote the file.
fn credentials() -> Value {
    println!("cargo:rerun-if-env-changed={CREDENTIALS}");
    let Some(path) = env::var_os(CREDENTIALS).filter(|path| !path.is_empty()) else {
        return Value::Object(Map::new());
    };
    println!("cargo:rerun-if-changed={}", path.display());
    let text = fs::read_to_string(&path);
    let text = text.unwrap_or_else(|error| panic!("cannot read {CREDENTIALS}: {}", error.kind()));
    let content: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{CREDENTIALS} is not JSON, line {}", error.line()));
    let mut clients = Map::new();
    for provider in ["google", "outlook"] {
        let mut client = Map::new();
        for field in ["client_id", "client_secret"] {
            let value = content[provider][field].as_str();
            // The example has placeholders like `YOUR_OUTLOOK_CLIENT_ID`.
            if let Some(value) = value.filter(|it| !it.is_empty() && !it.starts_with("YOUR_")) {
                client.insert(field.to_owned(), value.into());
            }
        }
        assert!(
            client.contains_key("client_id"),
            "{CREDENTIALS} has no client_id for {provider}"
        );
        clients.insert(provider.to_owned(), client.into());
    }
    clients.into()
}
