//! A fake authorization server, and a user with a browser that logs in to it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use mail_engine::{Accounts, MemorySecretStore, OAuthClients, Store, secrecy::SecretString};
use mail_proto::oauth::{OAuthClient, OAuthServer};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use url::Url;

pub const CLIENT_SECRET: &str = "client-secret-value";
const MAIL_SCOPE: &str = "https://mail.example.com/";

/// What the server does and what it has seen.
pub struct State {
    pub email: String,
    /// Seconds until new access tokens expire.
    pub lifetime: u64,
    /// The scopes that the user grants, if not all.
    pub granted_scopes: Option<String>,
    /// Sends this status and body instead of tokens.
    pub failure: Option<(u16, String)>,
    /// Sends a new refresh token with every refresh and invalidates the old one.
    pub rotate: bool,
    pub refreshes: usize,
    /// Every code, verifier and token that was sent in either direction.
    pub secrets: Vec<String>,
    /// Codes that were handed out, with their PKCE challenge and redirect address.
    codes: HashMap<String, (String, String)>,
    valid_refresh_token: String,
    issued: usize,
}

impl State {
    fn issue(&mut self, kind: &str) -> String {
        self.issued += 1;
        let secret = format!("{kind}-secret-{}", self.issued);
        self.secrets.push(secret.clone());
        secret
    }

    /// Answers a request to the token endpoint.
    fn token(&mut self, form: &HashMap<String, String>) -> (u16, String) {
        let invalid_grant = (400, r#"{"error":"invalid_grant"}"#.to_owned());
        let refresh_token = match form["grant_type"].as_str() {
            "authorization_code" => {
                let verifier = &form["code_verifier"];
                self.secrets.push(verifier.clone());
                let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
                let expected = (challenge, form["redirect_uri"].clone());
                if self.codes.remove(&form["code"]) != Some(expected) {
                    return invalid_grant;
                }
                self.valid_refresh_token = self.issue("refresh");
                Some(self.valid_refresh_token.clone())
            }
            "refresh_token" => {
                self.refreshes += 1;
                if form["refresh_token"] != self.valid_refresh_token {
                    return invalid_grant;
                }
                self.rotate.then(|| {
                    self.valid_refresh_token = self.issue("refresh");
                    self.valid_refresh_token.clone()
                })
            }
            other => panic!("unexpected grant type {other}"),
        };
        if let Some(failure) = &self.failure {
            return failure.clone();
        }
        let claims = format!(r#"{{"email":"{}"}}"#, self.email);
        let mut fields = vec![
            r#""token_type":"Bearer""#.to_owned(),
            format!(r#""access_token":"{}""#, self.issue("access")),
            format!(r#""expires_in":{}"#, self.lifetime),
            format!(r#""id_token":"e30.{}.s""#, URL_SAFE_NO_PAD.encode(claims)),
        ];
        if let Some(scopes) = &self.granted_scopes {
            fields.push(format!(r#""scope":"{scopes}""#));
        }
        if let Some(token) = refresh_token {
            fields.push(format!(r#""refresh_token":"{token}""#));
        }
        (200, format!("{{{}}}", fields.join(",")))
    }
}

#[derive(Clone)]
pub struct AuthServer {
    state: Arc<Mutex<State>>,
    port: u16,
}

impl AuthServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            port: listener.local_addr().unwrap().port(),
            state: Arc::new(Mutex::new(State {
                email: "user@example.com".to_owned(),
                lifetime: 3600,
                granted_scopes: None,
                failure: None,
                rotate: false,
                refreshes: 0,
                secrets: Vec::new(),
                codes: HashMap::new(),
                valid_refresh_token: String::new(),
                issued: 0,
            })),
        };
        let state = Arc::clone(&server.state);
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(serve(stream, Arc::clone(&state)));
            }
        });
        server
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn client(&self) -> OAuthClient {
        let server = OAuthServer {
            auth_url: format!("http://127.0.0.1:{}/authorize", self.port),
            token_url: format!("http://127.0.0.1:{}/token", self.port),
            scopes: vec!["openid".to_owned(), MAIL_SCOPE.to_owned()],
            mail_scope: Some(MAIL_SCOPE.to_owned()),
            extra_params: vec![("prompt".to_owned(), "consent".to_owned())],
        };
        let secret = SecretString::from(CLIENT_SECRET);
        OAuthClient::new(server, "client-id".to_owned(), Some(secret), 0).unwrap()
    }

    /// Does what the browser does after the user agreed, and returns the page they see.
    pub async fn approve(&self, login_url: &str) -> String {
        let url = Url::parse(login_url).unwrap();
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(query["response_type"], "code");
        assert_eq!(query["client_id"], "client-id");
        assert_eq!(query["scope"], format!("openid {MAIL_SCOPE}"));
        assert_eq!(query["prompt"], "consent");
        assert_eq!(query["code_challenge_method"], "S256");

        let code = {
            let mut state = self.state();
            let code = state.issue("code");
            let redirect = query["redirect_uri"].clone();
            let grant = (query["code_challenge"].clone(), redirect);
            state.codes.insert(code.clone(), grant);
            state.secrets.push(query["state"].clone());
            code
        };
        self.redirect(&query, &[("code", &code)]).await
    }

    /// Does what the browser does after the user cancelled.
    pub async fn refuse(&self, login_url: &str) -> String {
        let url = Url::parse(login_url).unwrap();
        let query = url.query_pairs().into_owned().collect();
        self.redirect(&query, &[("error", "access_denied")]).await
    }

    async fn redirect(&self, query: &HashMap<String, String>, result: &[(&str, &str)]) -> String {
        let mut url = Url::parse(&query["redirect_uri"]).unwrap();
        url.query_pairs_mut()
            .append_pair("state", &query["state"])
            .extend_pairs(result);
        // The callback only listens on IPv4, which browsers find out by themselves.
        url.set_host(Some("127.0.0.1")).unwrap();
        reqwest::get(url).await.unwrap().text().await.unwrap()
    }
}

async fn serve(mut stream: TcpStream, state: Arc<Mutex<State>>) {
    let mut request = Vec::new();
    let (head, length) = loop {
        if stream.read_buf(&mut request).await.unwrap() == 0 {
            return;
        }
        let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8(request[..end].to_vec()).unwrap();
        let length: usize = head
            .lines()
            .filter_map(|line| line.split_once(": "))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, value)| value.parse().unwrap());
        break (head, end + 4 + length);
    };
    while request.len() < length {
        assert_ne!(stream.read_buf(&mut request).await.unwrap(), 0);
    }
    assert!(head.starts_with("POST /token "), "{head}");
    let body = &request[head.len() + 4..];
    let form = url::form_urlencoded::parse(body).into_owned().collect();
    let (status, body) = state.lock().unwrap().token(&form);
    let response = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
}

/// An engine with an empty store whose Gmail client uses the fake server.
pub struct Fixture {
    pub server: AuthServer,
    pub secrets: Arc<MemorySecretStore>,
    pub store: Arc<Store>,
    pub accounts: Accounts,
    _dir: TempDir,
}

impl Fixture {
    pub async fn new() -> Self {
        let server = AuthServer::start().await;
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Arc::new(Store::open(dir.path(), &*secrets).unwrap());
        let mut fixture = Self {
            accounts: Accounts::new(store.clone(), secrets.clone(), OAuthClients::default()),
            server,
            secrets,
            store,
            _dir: dir,
        };
        fixture.restart();
        fixture
    }

    /// How many downloaded messages are on the disk.
    #[allow(dead_code, reason = "not every test downloads")]
    pub fn files(&self) -> usize {
        let directories = std::fs::read_dir(self._dir.path().join("blobs")).unwrap();
        let count = |directory: std::fs::DirEntry| {
            let files = std::fs::read_dir(directory.path());
            files.map_or(0, Iterator::count)
        };
        directories.map(|directory| count(directory.unwrap())).sum()
    }

    /// Replaces the engine, as if the application had been restarted.
    pub fn restart(&mut self) {
        let clients = OAuthClients {
            google: Some(self.server.client()),
            microsoft: None,
            google_identity: None,
        };
        self.accounts = Accounts::new(self.store.clone(), self.secrets.clone(), clients);
    }
}
