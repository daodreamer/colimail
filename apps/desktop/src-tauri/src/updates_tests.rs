use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
    thread,
};

use serde_json::json;
use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};

use super::*;

/// The content of the installer that was signed for the tests, and what `tauri signer` has made of
/// it with a key that was thrown away.
const INSTALLER: &[u8] = b"not really an installer\n";
const PUBLIC_KEY: &str = include_str!("../testdata/update.pub");
const OTHER_PUBLIC_KEY: &str = include_str!("../testdata/other.pub");
/// Signed for version 9.0.0.
const SIGNATURE: &str = include_str!("../testdata/update.sig");
/// Signed without a version, as the installers of v1 were.
const SIGNATURE_WITHOUT_VERSION: &str = include_str!("../testdata/update-no-version.sig");

/// Answers each request with what `respond` returns for its path: the status and the body, or
/// `None` to break off in the middle.
fn serve(respond: impl Fn(&str) -> (u16, Option<Vec<u8>>) + Send + 'static) -> String {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let first = lines.next().unwrap_or_default();
            // The end of the headers.
            lines.find(|line| line.is_empty());
            let path = first.split(' ').nth(1).unwrap_or_default();
            let (status, body) = respond(path);
            let length = body.as_ref().map_or(1000, Vec::len);
            let head = format!(
                "HTTP/1.1 {status} x\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body.unwrap_or_else(|| b"part".to_vec()));
        }
    });
    address
}

/// An application of version 2.0.0 that gets its updates from `address`.
fn application(address: &str, public_key: &str) -> tauri::App<MockRuntime> {
    let mut context = mock_context(noop_assets());
    let config = context.config_mut();
    config.version = Some("2.0.0".to_owned());
    let mut updater = release_configuration()["plugins"]["updater"].clone();
    updater["endpoints"] = json!([format!("{address}/latest.json")]);
    updater["pubkey"] = json!(public_key.trim());
    updater["dangerousInsecureTransportProtocol"] = json!(true);
    config.plugins.0.insert("updater".to_owned(), updater);
    context.package_info_mut().version = "2.0.0".parse().unwrap();
    mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap()
}

fn release_configuration() -> serde_json::Value {
    serde_json::from_str(include_str!("../tauri.release.conf.json")).unwrap()
}

/// What a server says that has `version` with this signature.
fn manifest(address: &str, version: &str, signature: &str) -> Vec<u8> {
    let file = json!({ "url": format!("{address}/installer"), "signature": signature.trim() });
    let mut platforms = serde_json::Map::new();
    for system in ["windows", "linux", "darwin"] {
        for processor in ["x86_64", "aarch64"] {
            platforms.insert(format!("{system}-{processor}"), file.clone());
        }
    }
    json!({ "version": version, "platforms": platforms })
        .to_string()
        .into_bytes()
}

/// Looks for an update and downloads it, from a server that offers `version` with `signature` and
/// has `body` as the installer.
async fn get(
    version: &str,
    signature: &'static str,
    public_key: &str,
    body: Option<&'static [u8]>,
) -> Result<Option<Vec<u8>>, &'static str> {
    // The server has to know its own address.
    let files = serve(move |_| (200, body.map(<[u8]>::to_vec)));
    let manifest = manifest(&files, version, signature);
    let address = serve(move |_| (200, Some(manifest.clone())));
    let app = application(&address, public_key);
    let Some(update) = find(app.handle()).await.map_err(|error| code(&error))? else {
        return Ok(None);
    };
    let file = fetch(&update, |_| {}).await;
    file.map(Some).map_err(|error| code(&error))
}

#[tokio::test]
async fn only_newer_versions_with_the_right_signature_are_accepted() {
    let file = Some(INSTALLER);
    let good = get("9.0.0", SIGNATURE, PUBLIC_KEY, file).await;
    assert_eq!(good, Ok(Some(INSTALLER.to_vec())));
    for old in ["2.0.0", "1.0.2"] {
        assert_eq!(get(old, SIGNATURE, PUBLIC_KEY, file).await, Ok(None));
    }

    let untrusted = Err("update_untrusted");
    // Somebody else has signed it, or it was changed.
    let other = get("9.0.0", SIGNATURE, OTHER_PUBLIC_KEY, file).await;
    assert_eq!(other, untrusted);
    let changed = get("9.0.0", SIGNATURE, PUBLIC_KEY, Some(b"something else")).await;
    assert_eq!(changed, untrusted);
    assert_eq!(get("9.0.0", "", PUBLIC_KEY, file).await, untrusted);
    // An old version, offered as a new one so that its known holes come back.
    let renamed = get("9.0.1", SIGNATURE, PUBLIC_KEY, file).await;
    assert_eq!(renamed, untrusted);
    let without = get("9.0.0", SIGNATURE_WITHOUT_VERSION, PUBLIC_KEY, file).await;
    assert_eq!(without, untrusted);
}

#[tokio::test]
async fn problems_with_the_server_are_told_apart() {
    let interrupted = get("9.0.0", SIGNATURE, PUBLIC_KEY, None).await;
    assert_eq!(interrupted, Err("update_unreachable"));

    let look = async |address: &str| {
        let app = application(address, PUBLIC_KEY);
        let result = find(app.handle()).await;
        result
            .map(|update| update.is_some())
            .map_err(|error| code(&error))
    };
    let missing = serve(|_| (404, Some(Vec::new())));
    assert_eq!(look(&missing).await, Err("update_unavailable"));
    let nothing_here = br#"{"version": "9.0.0", "platforms": {}}"#;
    let other_systems = serve(move |_| (200, Some(nothing_here.to_vec())));
    assert_eq!(look(&other_systems).await, Err("update_unavailable"));
    // Nobody listens there anymore.
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let gone = format!("http://{}", port.local_addr().unwrap());
    drop(port);
    assert_eq!(look(&gone).await, Err("update_unreachable"));
}

#[test]
fn the_next_start_knows_what_has_come_of_the_installation() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    assert_eq!(Notes::read(&file), Notes::default());
    let started = |code: Option<&str>, running| {
        let notes = Notes {
            installing: Some("2.1.0".to_owned()),
            code: code.map(str::to_owned),
            notified: Some("2.1.0".to_owned()),
        };
        notes.write(&file);
        let mut notes = Notes::read(&file);
        let outcome = outcome(&mut notes, running);
        // It is only said once, and the user is not told about the version again.
        assert_eq!((&notes.installing, &notes.code), (&None, &None));
        assert_eq!(notes.notified.as_deref(), Some("2.1.0"));
        outcome
    };
    assert_eq!(started(None, "2.1.0"), Outcome::Installed);
    let failed = |code: &str| Outcome::Failed {
        version: "2.1.0".to_owned(),
        code: code.to_owned(),
    };
    assert_eq!(started(None, "2.0.0"), failed("update_not_installed"));
    let code = "update_untrusted";
    assert_eq!(started(Some(code), "2.0.0"), failed(code));
    assert_eq!(outcome(&mut Notes::default(), "2.0.0"), Outcome::None);
}

#[test]
fn only_the_release_configuration_makes_a_release() {
    let usual: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let release = release_configuration();
    let edition =
        |config: &serde_json::Value| Edition::of_identifier(config["identifier"].as_str().unwrap());
    let identifier = |edition: Edition| json!(edition.identifier());
    assert_eq!(usual["identifier"], identifier(Edition::Development));
    assert_eq!(release["identifier"], identifier(Edition::Release));
    assert_eq!(edition(&release), Edition::Release);
    // The entry for starting with the computer has the name of the product.
    assert_ne!(usual["productName"], release["productName"]);
    assert!(usual["plugins"].is_null());
    // The one place for the version is the workspace.
    assert!(usual["version"].is_null() && release["version"].is_null());
    assert!(env!("CARGO_PKG_VERSION_MAJOR").parse::<u32>().unwrap() >= 2);
}

/// The pages show what others have written. If something in it could run, these are what is left
/// between it and the mail (DESIGN.md section 7).
#[test]
fn pages_have_no_more_rights_than_they_need() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = fs::read_dir(directory.join("capabilities")).unwrap();
    let files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let capability: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&files[0]).unwrap()).unwrap();
    let permissions = ["core:event:allow-listen", "core:event:allow-unlisten"];
    assert_eq!(capability["permissions"], json!(permissions));
    assert!(capability["remote"].is_null());

    let usual: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let security = &usual["app"]["security"];
    assert_eq!(security.as_object().unwrap().len(), 1, "only the CSP");
    let csp = security["csp"].as_object().unwrap();
    assert_eq!(csp["default-src"], "'none'");
    for (name, value) in csp {
        let value = value.as_str().unwrap();
        for source in value.split(' ') {
            let is_own = matches!(source, "'none'" | "'self'" | "draft:" | "mail:" | "ipc:")
                || source.starts_with("http://") && source.ends_with(".localhost");
            assert!(is_own, "{name} {value}");
        }
        // Messages must not become part of a page, and drafts only as pictures.
        assert_eq!(value.contains("mail"), name == "frame-src", "{name}");
        assert_eq!(value.contains("draft"), name == "img-src", "{name}");
    }
    assert_eq!(csp["script-src"], "'self'");
    assert!(release_configuration()["app"]["security"].is_null());
}

/// The engine has to work without the desktop application.
#[test]
fn the_engine_does_not_know_tauri() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates");
    let mut count = 0;
    for directory in fs::read_dir(crates).unwrap() {
        let file = directory.unwrap().path().join("Cargo.toml");
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("tauri"), "{}", file.display());
        count += 1;
    }
    assert!(count >= 7);
}

/// v1 only finds the program again after an update if these stay the same.
#[test]
fn the_release_replaces_v1() {
    let release = release_configuration();
    assert_eq!(release["productName"], "Colimail");
    assert_eq!(release["mainBinaryName"], "colimail");
    let bundle = &release["bundle"];
    assert_eq!(bundle["publisher"], "jiong");
    let code = &bundle["windows"]["wix"]["upgradeCode"];
    assert_eq!(code, "3cd47a71-53ae-5d2f-bd61-6d51a2752750");
    assert_eq!(bundle["windows"]["nsis"]["installMode"], "currentUser");
    assert_eq!(bundle["createUpdaterArtifacts"], true);
}

/// `installer.nsi` is a changed copy of the template of Tauri, and includes files that come with the
/// installed CLI. After an update of the CLI, somebody has to compare the two.
#[test]
fn the_installer_fits_the_installed_cli() {
    let lock: serde_json::Value =
        serde_json::from_str(include_str!("../../package-lock.json")).unwrap();
    let version = lock["packages"]["node_modules/@tauri-apps/cli"]["version"]
        .as_str()
        .unwrap();
    let template = include_str!("../installer/installer.nsi");
    assert!(
        template.contains(&format!("; Tauri CLI {version}. ")),
        "compare it with {version}"
    );
    assert!(template.contains(&format!("/tauri-cli-v{version}/")));
    let nsis = &release_configuration()["bundle"]["windows"]["nsis"];
    assert_eq!(nsis["template"], "installer/installer.nsi");
}

/// NSIS only warns about a text that is missing, and then shows nothing.
#[test]
fn the_installer_has_every_text_in_both_languages() {
    let texts = |language: &str| -> Vec<&str> {
        include_str!("../installer/strings.nsh")
            .lines()
            .filter(|line| line.contains(language))
            .map(|line| line.split(' ').nth(1).unwrap())
            .collect()
    };
    let english = texts("${LANG_ENGLISH}");
    assert!(!english.is_empty());
    assert_eq!(english, texts("${LANG_SIMPCHINESE}"));
    let window = include_str!("../installer/window.nsh");
    let template = include_str!("../installer/installer.nsi");
    for name in &english {
        let used = format!("$({name})");
        assert!(window.contains(&used) || template.contains(&used), "{name}");
    }
    let used = [window, template]
        .into_iter()
        .flat_map(|text| text.split("$(ui").skip(1));
    for name in used.map(|rest| format!("ui{}", rest.split(')').next().unwrap())) {
        assert!(english.contains(&name.as_str()), "{name}");
    }
}
