//! Signing in and out at the real services of Supabase, which run in containers, with the SQL and the
//! templates from the directory `supabase`.

use std::{
    env, fs,
    io::Write,
    net::IpAddr,
    path::Path,
    process::{self, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use mail_store::{MemorySecretStore, SecretStore, USER_SESSION};
use reqwest::{Client, Method};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use sha2::Sha256;
use user_session::{Error, Server, Status, UserSession};

const ADDRESS_VARIABLE: &str = "COLIMAIL_TEST_SUPABASE";
const HELP: &str = "set COLIMAIL_TEST_SUPABASE=127.0.0.1 after starting the services with \
                    `docker compose -f tests/supabase/compose.yaml up --detach --wait`";
/// What is in `tests/supabase/compose.yaml`.
const KEY: &str = "sb_publishable_test";
const SECRET: &str = "only-for-tests-only-for-tests-only-for-tests";
const DATABASE: &str = "colimail-supabase-database";

const DELETE: &str = "/rest/v1/rpc/delete_my_account";
/// Only how long a test that fails can take.
const PATIENCE: Duration = Duration::from_secs(60);

fn host() -> String {
    let host = env::var(ADDRESS_VARIABLE).unwrap_or_else(|_| panic!("{HELP}"));
    let address: IpAddr = host.parse().unwrap_or_else(|_| panic!("{HELP}"));
    assert!(address.is_loopback(), "{HELP}");
    host
}

fn url() -> String {
    format!("http://{}:31080", host())
}

/// An address that nobody has used.
fn new_address(name: &str) -> String {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    format!(
        "{name}-{}-{}-{number}@example.com",
        now.as_nanos(),
        process::id()
    )
}

/// Executes it with the rights that the owner of a project has on the website of Supabase.
fn sql(commands: &str) -> String {
    let mut process = Command::new("docker")
        .args(["exec", "--interactive", DATABASE, "psql"])
        .args(["--host=localhost", "--username=postgres", "--no-psqlrc"])
        .args(["--quiet", "--tuples-only", "--no-align"])
        .arg("--set=ON_ERROR_STOP=1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = process.stdin.take().unwrap();
    input.write_all(commands.as_bytes()).unwrap();
    drop(input);
    let output = process.wait_with_output().unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Returns the status and the answer.
async fn request(method: Method, path: &str, token: Option<&str>, body: &Value) -> (u16, Value) {
    let mut request = Client::new()
        .request(method, format!("{}{path}", url()))
        .header("apikey", KEY)
        .header("x-supabase-api-version", "2024-01-01")
        .header("content-type", "application/json")
        .body(body.to_string());
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let body = response.bytes().await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

/// A token like those of the server.
fn token(secret: &str, role: &str, user: &str, seconds: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let claims = json!({
        "sub": user,
        "role": role,
        "aud": "authenticated",
        "exp": now.as_secs() as i64 + seconds,
    });
    let encode = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
    let header = encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let content = format!("{header}.{}", encode(claims.to_string().as_bytes()));
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(content.as_bytes());
    format!("{content}.{}", encode(&mac.finalize().into_bytes()))
}

struct Message {
    subject: String,
    html: String,
    /// As it was transferred.
    source: String,
}

impl Message {
    /// The only digits in the subject.
    fn code(&self) -> SecretString {
        let digits = self.subject.chars().filter(char::is_ascii_digit);
        digits.collect::<String>().into()
    }

    fn is_chinese(&self) -> bool {
        let is_chinese = self.html.contains("lang=\"zh\"");
        assert_ne!(is_chinese, self.html.contains("lang=\"en\""));
        assert_eq!(is_chinese, self.html.contains("验证码"));
        assert_eq!(is_chinese, self.subject.contains("验证码"));
        is_chinese
    }
}

/// The newest message to the address. The server answers after it has sent it.
async fn message(email: &str) -> Message {
    let server = format!("http://{}:31025/api/v1", host());
    let get = async |path: String| {
        let response = Client::new().get(format!("{server}{path}")).send().await;
        response.unwrap().bytes().await.unwrap()
    };
    let json = async |path| serde_json::from_slice::<Value>(&get(path).await).unwrap();
    let found = json(format!("/search?query=to:{email}")).await;
    let id = found["messages"][0]["ID"].as_str().unwrap().to_owned();
    let content = json(format!("/message/{id}")).await;
    let text = |field: &str| content[field].as_str().unwrap().to_owned();
    Message {
        subject: text("Subject"),
        html: text("HTML"),
        source: String::from_utf8(get(format!("/message/{id}/raw")).await.to_vec()).unwrap(),
    }
}

/// A computer on which somebody uses the application.
struct Computer {
    secrets: Arc<MemorySecretStore>,
    session: UserSession,
}

impl Computer {
    fn new() -> Self {
        let secrets = Arc::<MemorySecretStore>::default();
        let server = Server::new(&url(), KEY);
        Self {
            session: UserSession::new(server, Arc::clone(&secrets) as Arc<dyn SecretStore>),
            secrets,
        }
    }

    /// Returns the message with the code.
    async fn sign_in(&self, email: &str, language: &str) -> Message {
        pass_minutes(email, 2);
        self.session.request_code(email, language).await.unwrap();
        let message = message(email).await;
        let code = message.code();
        let signed_in = self.session.sign_in_with_code(email, &code, language);
        signed_in.await.unwrap();
        self.check_signed_in(email).await;
        message
    }

    async fn check_signed_in(&self, email: &str) {
        let email = email.to_owned();
        let status = self.session.status().await.unwrap();
        assert_eq!(status, Status::SignedIn { email });
    }

    fn saved(&self) -> Value {
        let secret = self.secrets.get(USER_SESSION).unwrap().unwrap();
        serde_json::from_slice(secret.expose()).unwrap()
    }

    fn saved_text(&self, field: &str) -> String {
        self.saved()[field].as_str().unwrap().to_owned()
    }

    fn change(&self, field: &str, value: Value) {
        let mut saved = self.saved();
        saved[field] = value;
        let saved = saved.to_string();
        self.secrets.set(USER_SESSION, saved.as_bytes()).unwrap();
    }

    /// As if the time of the access token was over, and returns its successor.
    async fn refresh(&self) -> Result<String, Error> {
        self.change("expires_at", json!(0));
        let token = self.session.access_token().await?;
        Ok(token.expose_secret().to_owned())
    }
}

/// Moves the messages to the address into the past.
fn pass_minutes(email: &str, minutes: u32) {
    sql(&format!(
        "update auth.users set
            confirmation_sent_at = confirmation_sent_at - interval '{minutes} minutes',
            recovery_sent_at = recovery_sent_at - interval '{minutes} minutes'
        where email = '{email}'"
    ));
}

fn session_count(email: &str) -> String {
    sql(&format!(
        "select count(*) from auth.sessions join auth.users on users.id = user_id
        where email = '{email}'"
    ))
}

fn language(email: &str) -> String {
    sql(&format!(
        "select raw_user_meta_data ->> 'lang' from auth.users where email = '{email}'"
    ))
}

async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let waiting = async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let result = tokio::time::timeout(PATIENCE, waiting).await;
    result.unwrap_or_else(|_| panic!("never: {what}"));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_code_signs_in_and_signing_out_ends_the_session() {
    let email = new_address("user");
    let computer = Computer::new();
    let session = &computer.session;
    session.request_code(&email, "en").await.unwrap();
    let again = session.request_code(&email, "en").await;
    assert!(matches!(again, Err(Error::TooManyRequests)), "{again:?}");

    let code = message(&email).await.code();
    assert_eq!(code.expose_secret().len(), 6);
    let wrong = match code.expose_secret() {
        "000000" => "000001",
        _ => "000000",
    };
    for (address, code) in [
        (&email, &SecretString::from(wrong)),
        (&email, &"x".into()),
        (&new_address("other"), &code),
    ] {
        let result = session.sign_in_with_code(address, code, "en").await;
        assert!(matches!(result, Err(Error::CodeRejected)), "{result:?}");
    }
    session
        .sign_in_with_code(&email, &code, "en")
        .await
        .unwrap();
    computer.check_signed_in(&email).await;
    let again = session.sign_in_with_code(&email, &code, "en").await;
    assert!(matches!(again, Err(Error::CodeRejected)), "{again:?}");

    let count = async || {
        let token = session.access_token().await.unwrap();
        let token = Some(token.expose_secret());
        let (status, user) = request(Method::GET, "/auth/v1/user", token, &json!({})).await;
        assert_eq!((status, &user["email"]), (200, &json!(email)));
        session_count(&email)
    };
    assert_eq!(count().await, "1");
    let old = computer.saved_text("refresh_token");
    computer.refresh().await.unwrap();
    let new = computer.saved_text("refresh_token");
    assert_ne!(old, new);
    // The answer to the last refresh was lost.
    computer.change("refresh_token", json!(old));
    computer.refresh().await.unwrap();
    assert_eq!(computer.saved_text("refresh_token"), new);
    assert_eq!(count().await, "1");

    session.sign_out().await.unwrap();
    assert_eq!(session.status().await.unwrap(), Status::SignedOut);
    until("the session has ended", || session_count(&email) == "0").await;
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn the_server_says_why_there_is_no_code() {
    let session = Computer::new().session;
    for address in ["user@exa_mple.com", "user@example..com", "ü@example.com"] {
        let result = session.request_code(address, "en").await;
        assert!(matches!(result, Err(Error::InvalidAddress)), "{address}");
    }
    let email = new_address("late");
    session.request_code(&email, "en").await.unwrap();
    let code = message(&email).await.code();
    pass_minutes(&email, 61);
    let result = session.sign_in_with_code(&email, &code, "en").await;
    assert!(matches!(result, Err(Error::CodeRejected)), "{result:?}");
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn messages_have_a_code_and_no_link_in_both_languages() {
    for language in ["zh", "en"] {
        let email = new_address(language);
        let computer = Computer::new();
        // The server has one template for the first message, and another for all later ones.
        for _ in 0..2 {
            let message = computer.sign_in(&email, language).await;
            assert_eq!(message.is_chinese(), language == "zh");
            let code = message.code();
            assert!(message.html.contains(code.expose_secret()));
            assert!(!message.source.contains("multipart/"));
            let all = format!("{}{}", message.subject, message.html);
            for forbidden in ["http", "://", "www.", "href", "src=", "<a", "{{"] {
                assert!(!all.contains(forbidden), "{forbidden}: {all}");
            }
        }
    }
}

#[test]
#[ignore = "needs Docker"]
fn the_subject_is_the_one_from_the_file() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |path| fs::read_to_string(root.join(path)).unwrap();
    let subject = read("supabase/templates/code-subject.txt");
    assert!(read("tests/supabase/compose.yaml").contains(subject.trim()));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn somebody_from_version_1_gets_the_right_language_after_the_next_sign_in() {
    let email = new_address("v1");
    let admin = token(SECRET, "service_role", "", 600);
    let user = json!({
        "email": email,
        "password": "a password of version 1",
        "email_confirm": true,
        "user_metadata": {"subscription_tier": "free"},
    });
    let path = "/auth/v1/admin/users";
    let (status, user) = request(Method::POST, path, Some(&admin), &user).await;
    assert_eq!(status, 200);

    let computer = Computer::new();
    assert!(!computer.sign_in(&email, "zh").await.is_chinese());
    assert_eq!(json!(computer.saved_text("user_id")), user["id"]);
    until("the language is known", || language(&email) == "zh").await;
    // The server itself does not take the new language.
    assert!(computer.sign_in(&email, "en").await.is_chinese());
    until("the language has changed", || language(&email) == "en").await;
    assert!(!computer.sign_in(&email, "en").await.is_chinese());
    let others = sql(&format!(
        "select raw_user_meta_data ->> 'subscription_tier' from auth.users where email = '{email}'"
    ));
    assert_eq!(others, "free");

    // Users can write anything there, and still get their code.
    for strange in ["5", "[\"zh\"]", "null", "{}", "\"<b>\""] {
        sql(&format!(
            "update auth.users set raw_user_meta_data = '{{\"lang\": {strange}}}'
            where email = '{email}'"
        ));
        assert!(!computer.sign_in(&email, "en").await.is_chinese());
        until("the language is usable", || language(&email) == "en").await;
    }
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn deleting_the_account_removes_the_user_and_nobody_else() {
    let (email, other) = (new_address("deleted"), new_address("kept"));
    let (computer, second) = (Computer::new(), Computer::new());
    let kept = Computer::new();
    computer.sign_in(&email, "en").await;
    second.sign_in(&email, "en").await;
    kept.sign_in(&other, "en").await;
    let user = computer.saved_text("user_id");
    let access = computer.saved_text("access_token");

    // The server refuses this one, so it takes a new one.
    computer.change("access_token", json!("invalid"));
    computer.session.delete_user().await.unwrap();
    let status = computer.session.status().await.unwrap();
    assert_eq!(status, Status::SignedOut);

    // In every table of the service, as text.
    let traces = |text: &str| {
        sql(&format!(
            "select coalesce(string_agg(table_name, ' ' order by table_name), '')
            from information_schema.tables
            where table_schema = 'auth' and table_type = 'BASE TABLE'
                and has_table_privilege(format('auth.%I', table_name), 'select')
                and (xpath('/row/n/text()', query_to_xml(format(
                    'select count(*) as n from auth.%I as t where t::text like ''%%%s%%''',
                    table_name, '{text}'
                ), false, true, '')))[1]::text <> '0'"
        ))
    };
    assert_eq!(traces(&email), "");
    assert_eq!(traces(&user), "");
    for table in ["audit_log_entries", "identities", "sessions", "users"] {
        let found = traces(&kept.saved_text("user_id"));
        assert!(found.contains(table), "{table} is not in {found}");
    }
    kept.refresh().await.unwrap();
    kept.check_signed_in(&other).await;

    // A token is valid until it expires, but there is nothing left to delete.
    let (status, _) = request(Method::POST, DELETE, Some(&access), &json!({})).await;
    assert_eq!(status, 204);
    let refused = second.refresh().await;
    assert!(matches!(refused, Err(Error::SignedOut)), "{refused:?}");
    assert_eq!(session_count(&other), "1");

    // The address can be used for a new account.
    computer.sign_in(&email, "en").await;
    assert_ne!(computer.saved_text("user_id"), user);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn nobody_can_delete_an_account_without_its_token() {
    let (email, other) = (new_address("victim"), new_address("attacker"));
    let (victim, attacker) = (Computer::new(), Computer::new());
    victim.sign_in(&email, "en").await;
    attacker.sign_in(&other, "en").await;
    let user = victim.saved_text("user_id");
    let users = || {
        let query = "select count(*) from auth.users where email in";
        sql(&format!("{query} ('{email}', '{other}')"))
    };

    for (who, token, expected, code) in [
        ("nobody", None, 401, "42501"),
        ("nonsense", Some("x".to_owned()), 401, "PGRST301"),
        (
            "another server",
            Some(token(
                "another-secret-another-secret-another",
                "authenticated",
                &user,
                600,
            )),
            401,
            "PGRST301",
        ),
        (
            "an old token",
            Some(token(SECRET, "authenticated", &user, -600)),
            401,
            "PGRST303",
        ),
        (
            "the public key",
            Some(token(SECRET, "anon", &user, 600)),
            401,
            "42501",
        ),
        (
            "the key of the owner",
            Some(token(SECRET, "service_role", &user, 600)),
            403,
            "42501",
        ),
    ] {
        // Naming the user does not help either.
        let (status, answer) = request(Method::POST, DELETE, token.as_deref(), &json!({})).await;
        assert_eq!((status, &answer["code"]), (expected, &json!(code)), "{who}");
        assert_eq!(users(), "2", "{who}");
    }
    let own = attacker.saved_text("access_token");
    let body = json!({"id": user, "user_id": user});
    let (status, _) = request(Method::POST, DELETE, Some(&own), &body).await;
    assert_eq!(status, 404);
    assert_eq!(users(), "2");
    attacker.session.delete_user().await.unwrap();
    assert_eq!(users(), "1");
    victim.refresh().await.unwrap();
    victim.check_signed_in(&email).await;
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_session_that_was_ended_elsewhere_is_over() {
    let email = new_address("banned");
    let computer = Computer::new();
    for command in [
        format!(
            "update auth.users set banned_until = now() + interval '1 day' where email = '{email}'"
        ),
        format!(
            "delete from auth.sessions
            where user_id = (select id from auth.users where email = '{email}')"
        ),
    ] {
        computer.sign_in(&email, "en").await;
        sql(&command);
        let refused = computer.refresh().await;
        assert!(matches!(refused, Err(Error::SignedOut)), "{refused:?}");
        let status = computer.session.status().await.unwrap();
        assert_eq!(status, Status::SignedOut);
        sql(&format!(
            "update auth.users set banned_until = null where email = '{email}'"
        ));
    }
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn the_database_can_be_asked_without_a_user() {
    let (status, answer) = request(Method::POST, "/rest/v1/rpc/ping", None, &json!({})).await;
    assert_eq!((status, answer), (200, json!(1)));
}

/// Everything that changes the functions is here, because other tests use them at the same time.
#[tokio::test]
#[ignore = "needs Docker"]
async fn the_functions_cannot_be_misused() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../supabase/functions.sql");
    let functions = fs::read_to_string(path).unwrap();
    // It starts a transaction too, and the first one includes it.
    sql(&format!(
        "begin; grant execute on function public.delete_my_account() to public, anon;{functions}"
    ));
    sql(&functions);
    let rights = sql(
        "select role from unnest(array['anon', 'authenticated', 'service_role']) role
        where has_function_privilege(role, 'public.delete_my_account()', 'execute')",
    );
    assert_eq!(rights, "authenticated");

    let (email, other) = (new_address("first"), new_address("second"));
    let (computer, second) = (Computer::new(), Computer::new());
    computer.sign_in(&email, "en").await;
    second.sign_in(&other, "en").await;
    let user = computer.saved_text("user_id");
    // With an operator that finds everything equal, and a table in the place of that of the users.
    let count = format!("select count(*) from auth.users where email in ('{email}', '{other}');");
    let result = sql(&format!(
        "begin;
        create schema evil;
        grant usage on schema evil to authenticated;
        create function evil.always(uuid, uuid) returns boolean language sql as 'select true';
        create function evil.always(text, text) returns boolean language sql as 'select true';
        create operator evil.= (leftarg = uuid, rightarg = uuid, function = evil.always);
        create operator evil.= (leftarg = text, rightarg = text, function = evil.always);
        set local search_path = evil, pg_catalog;
        select count(*) > 1 from auth.users where id = '{user}'::uuid;
        set local role authenticated;
        create temporary table users (id uuid);
        create temporary table audit_log_entries (payload json);
        set local search_path = pg_temp, evil, pg_catalog;
        select set_config('request.jwt.claims', '{{\"sub\": \"{user}\"}}', true) <> '';
        select public.delete_my_account();
        reset role;
        set local search_path = pg_catalog;
        {count}
        select count(*) from auth.users where id = '{user}'::uuid;
        rollback;
        {count}"
    ));
    let lines: Vec<_> = result.lines().filter(|line| !line.is_empty()).collect();
    // The attack works where the search path counts, and not in the function.
    assert_eq!(lines, ["t", "t", "1", "0", "2"]);
}
