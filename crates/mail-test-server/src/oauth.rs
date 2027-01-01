//! An authorization server like those of Google and Microsoft, and a user with a browser that logs in
//! to it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use url::{Position, Url};

/// What the server does and what it has seen.
pub struct OAuthState {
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
    /// Sends no refresh token after a login.
    pub withholds_refresh: bool,
    /// Puts this nonce into the ID token instead of the one that it got.
    pub nonce: Option<String>,
    /// The parameters of every login that the user has answered.
    pub logins: Vec<HashMap<String, String>>,
    /// Codes that were handed out.
    codes: HashMap<String, Grant>,
    id_tokens: HashMap<String, IssuedLogin>,
    valid_refresh_token: String,
    issued: usize,
}

struct Grant {
    challenge: String,
    redirect: String,
    nonce: Option<String>,
}

/// What belongs to an ID token.
#[derive(Clone)]
pub(crate) struct IssuedLogin {
    pub access_token: String,
    pub hashed_nonce: String,
    pub email: String,
}

impl OAuthState {
    fn issue(&mut self, kind: &str) -> String {
        self.issued += 1;
        let secret = format!("{kind}-secret-{}", self.issued);
        self.secrets.push(secret.clone());
        secret
    }

    /// Answers a request to the token endpoint.
    fn token(&mut self, form: &HashMap<String, String>) -> (u16, String) {
        let invalid_grant = (400, r#"{"error":"invalid_grant"}"#.to_owned());
        let mut nonce = None;
        let refresh_token = match form["grant_type"].as_str() {
            "authorization_code" => {
                let verifier = &form["code_verifier"];
                self.secrets.push(verifier.clone());
                let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
                let grant = self.codes.remove(&form["code"]).filter(|grant| {
                    grant.challenge == challenge && grant.redirect == form["redirect_uri"]
                });
                let Some(grant) = grant else {
                    return invalid_grant;
                };
                nonce = self.nonce.clone().or(grant.nonce);
                (!self.withholds_refresh).then(|| {
                    self.valid_refresh_token = self.issue("refresh");
                    self.valid_refresh_token.clone()
                })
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
        self.issued += 1;
        let mut claims = json!({"email": self.email, "jti": self.issued});
        if let Some(nonce) = &nonce {
            claims["nonce"] = json!(nonce);
        }
        let id_token = format!("e30.{}.s", URL_SAFE_NO_PAD.encode(claims.to_string()));
        self.secrets.push(id_token.clone());
        let access = self.issue("access");
        let login = IssuedLogin {
            access_token: access.clone(),
            hashed_nonce: nonce.unwrap_or_default(),
            email: self.email.clone(),
        };
        self.id_tokens.insert(id_token.clone(), login);
        let mut fields = vec![
            r#""token_type":"Bearer""#.to_owned(),
            format!(r#""access_token":"{access}""#),
            format!(r#""expires_in":{}"#, self.lifetime),
            format!(r#""id_token":"{id_token}""#),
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

/// Runs inside the test and stops with its runtime. Clones are the same server.
#[derive(Clone)]
pub struct FakeOAuth {
    state: Arc<Mutex<OAuthState>>,
    port: u16,
}

impl FakeOAuth {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            port: listener.local_addr().unwrap().port(),
            state: Arc::new(Mutex::new(OAuthState {
                email: "user@example.com".to_owned(),
                lifetime: 3600,
                granted_scopes: None,
                failure: None,
                rotate: false,
                refreshes: 0,
                secrets: Vec::new(),
                withholds_refresh: false,
                nonce: None,
                logins: Vec::new(),
                codes: HashMap::new(),
                id_tokens: HashMap::new(),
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

    pub fn state(&self) -> MutexGuard<'_, OAuthState> {
        self.state.lock().unwrap()
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// What was issued together with an ID token, which counts once.
    pub(crate) fn redeem(&self, id_token: &str) -> Option<IssuedLogin> {
        self.state().id_tokens.remove(id_token)
    }

    /// Does what the browser does after the user agreed, and returns the page they see.
    pub async fn approve(&self, login_url: &str) -> String {
        let query = self.visit(login_url);
        assert_eq!(query["response_type"], "code");
        assert_eq!(query["code_challenge_method"], "S256");

        let code = {
            let mut state = self.state();
            let code = state.issue("code");
            let grant = Grant {
                challenge: query["code_challenge"].clone(),
                redirect: query["redirect_uri"].clone(),
                nonce: query.get("nonce").cloned(),
            };
            state.codes.insert(code.clone(), grant);
            state.secrets.push(query["state"].clone());
            state.secrets.extend(query.get("nonce").cloned());
            code
        };
        self.redirect(&query, &[("code", &code)]).await
    }

    /// Does what the browser does after the user cancelled.
    pub async fn refuse(&self, login_url: &str) -> String {
        let query = self.visit(login_url);
        self.redirect(&query, &[("error", "access_denied")]).await
    }

    fn visit(&self, login_url: &str) -> HashMap<String, String> {
        let url = Url::parse(login_url).unwrap();
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        self.state().logins.push(query.clone());
        query
    }

    /// Does what the browser does if it is sent back with these parameters.
    pub async fn redirect(
        &self,
        query: &HashMap<String, String>,
        result: &[(&str, &str)],
    ) -> String {
        let mut url = Url::parse(&query["redirect_uri"]).unwrap();
        url.query_pairs_mut()
            .append_pair("state", &query["state"])
            .extend_pairs(result);
        // The callback only listens on IPv4, which browsers find out by themselves.
        let address = ("127.0.0.1", url.port().unwrap());
        let mut stream = TcpStream::connect(address).await.unwrap();
        let target = &url[Position::BeforePath..];
        let request = format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer
    }
}

async fn serve(mut stream: TcpStream, state: Arc<Mutex<OAuthState>>) {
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
