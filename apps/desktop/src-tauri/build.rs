use std::{env, fs, path::PathBuf};

use serde_json::{Map, Value};

/// Names the file with the registrations with Google and Microsoft that go into the program. Its
/// format is that of `oauth2_credentials.json.example`.
const CREDENTIALS: &str = "COLIMAIL_BUNDLED_OAUTH_CREDENTIALS";

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets it"));
    let file = out.join("oauth2_credentials.json");
    fs::write(file, credentials().to_string()).expect("cannot write the OAuth credentials");
    tauri_build::build();
}

/// Only what is needed. Without the file, an empty object: users can then only add accounts that
/// have a password. Messages must not quote the file.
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
