//! The part of Supabase that knows the users, as far as the application uses it. It behaves like
//! the source code of `supabase/auth`, but has no reuse interval, so that a mistake with refresh
//! tokens always shows.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::Notify,
    task::AbortHandle,
};

use crate::{FakeOAuth, web};

/// What goes wrong with a request.
#[derive(Clone, Debug)]
pub enum UserFault {
    /// It is not done, and this is the answer.
    Reply(u16, String),
    /// It is done, but the connection ends without an answer.
    Lose,
    /// It is done, but the answer comes after [`FakeSupabase::release`].
    Hold,
}

/// Stops when it is dropped.
pub struct FakeSupabase {
    address: SocketAddr,
    shared: Arc<Shared>,
    task: AbortHandle,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    received: Notify,
    released: Notify,
}

struct State {
    faults: VecDeque<UserFault>,
    requests: Vec<String>,
    /// By address.
    users: HashMap<String, User>,
    google: HashMap<String, GoogleToken>,
    trusted: Option<FakeOAuth>,
    sessions: Vec<Session>,
    /// All access tokens so far, and the number of the user.
    access_tokens: HashMap<String, u32>,
    /// Those that are not valid anymore.
    expired: HashSet<String>,
    lifetime: u64,
    issued: u32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            faults: VecDeque::new(),
            requests: Vec::new(),
            users: HashMap::new(),
            google: HashMap::new(),
            trusted: None,
            sessions: Vec::new(),
            access_tokens: HashMap::new(),
            expired: HashSet::new(),
            lifetime: 3600,
            issued: 0,
        }
    }
}

struct User {
    id: u32,
    /// Only if somebody has set it.
    language: Option<String>,
    code: Option<String>,
    /// Whether the last message was sent within a minute.
    is_recent: bool,
}

struct GoogleToken {
    access_token: String,
    hashed_nonce: String,
    email: String,
}

struct Session {
    email: String,
    /// The last one is the current one.
    refresh_tokens: Vec<String>,
    access_tokens: Vec<String>,
}

type Reply = (u16, String);

fn refuse(status: u16, code: &str, message: &str) -> Reply {
    (
        status,
        json!({"code": code, "message": message}).to_string(),
    )
}

impl State {
    fn handle(&mut self, request: &Request) -> Reply {
        if request.header("apikey") != Some(FakeSupabase::KEY) {
            let message = json!({"message": "No API key found in request"});
            return (401, message.to_string());
        }
        // The format of errors depends on it, and there is only one here.
        if request.header("x-supabase-api-version") != Some("2024-01-01") {
            return (
                400,
                json!({"code": 400, "msg": "another version"}).to_string(),
            );
        }
        match &*request.path {
            "/auth/v1/otp" => self.send_code(&request.body),
            "/auth/v1/verify" => self.check_code(&request.body),
            "/auth/v1/token?grant_type=id_token" => self.check_google(&request.body),
            "/auth/v1/token?grant_type=refresh_token" => self.refresh(&request.body),
            "/auth/v1/user" => match self.session_of(request) {
                Ok(index) => {
                    let email = self.sessions[index].email.clone();
                    let language = request.body["data"]["lang"].as_str();
                    self.user(&email).language = language.map(str::to_owned);
                    (200, json!({"email": email}).to_string())
                }
                Err(reply) => reply,
            },
            "/auth/v1/logout?scope=local" => match self.session_of(request) {
                Ok(index) => {
                    self.sessions.remove(index);
                    (204, String::new())
                }
                Err(reply) => reply,
            },
            "/rest/v1/rpc/delete_my_account" => self.delete_user(request),
            _ => refuse(404, "not_found", "there is nothing here"),
        }
    }

    fn user(&mut self, email: &str) -> &mut User {
        self.issued += 1;
        let id = self.issued;
        self.users.entry(email.to_owned()).or_insert_with(|| User {
            id,
            language: None,
            code: None,
            is_recent: false,
        })
    }

    fn send_code(&mut self, body: &Value) -> Reply {
        let email = text(body, "email").to_lowercase();
        let is_valid = email.rsplit_once('@').is_some_and(|(_, domain)| {
            let is_usual = |c: char| c.is_ascii_alphanumeric() || c == '-';
            domain
                .split('.')
                .all(|label| !label.is_empty() && label.chars().all(is_usual))
        });
        if !is_valid {
            let message = "Unable to validate email address: invalid format";
            return refuse(400, "validation_failed", message);
        }
        if body["create_user"] != true {
            return refuse(422, "otp_disabled", "Signups not allowed for otp");
        }
        self.issued += 1;
        let code = format!("{}", 748_200 + self.issued);
        let is_new = !self.users.contains_key(&email);
        let user = self.user(&email);
        if user.is_recent {
            let message = "For security purposes, you can only request this after 59 seconds.";
            return refuse(429, "over_email_send_rate_limit", message);
        }
        user.is_recent = true;
        user.code = Some(code);
        // It ignores the data for users that exist.
        if is_new {
            user.language = body["data"]["lang"].as_str().map(str::to_owned);
        }
        (200, "{}".to_owned())
    }

    fn check_code(&mut self, body: &Value) -> Reply {
        let email = text(body, "email").to_lowercase();
        let code = text(body, "token");
        let user = self.users.get_mut(&email);
        let is_right = text(body, "type") == "email"
            && user.is_some_and(|user| user.code.take_if(|expected| *expected == code).is_some());
        if !is_right {
            return refuse(403, "otp_expired", "Token has expired or is invalid");
        }
        self.start_session(email)
    }

    fn check_google(&mut self, body: &Value) -> Reply {
        // These errors have the format of OAuth.
        let refuse = |description: &str| {
            let error = json!({"error": "invalid request", "error_description": description});
            (400, error.to_string())
        };
        if text(body, "provider") != "google" {
            return refuse("provider or client_id and issuer required");
        }
        let id_token = text(body, "id_token");
        let issued = || {
            let login = self.trusted.as_ref()?.redeem(&id_token)?;
            Some(GoogleToken {
                access_token: login.access_token,
                hashed_nonce: login.hashed_nonce,
                email: login.email,
            })
        };
        let Some(token) = self.google.remove(&id_token).or_else(issued) else {
            return refuse("Bad ID token");
        };
        let hash = Sha256::digest(text(body, "nonce"));
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        if token.access_token != text(body, "access_token") || token.hashed_nonce != hash {
            return refuse("Nonces mismatch");
        }
        self.start_session(token.email)
    }

    fn start_session(&mut self, email: String) -> Reply {
        self.user(&email).code = None;
        self.sessions.push(Session {
            email,
            refresh_tokens: Vec::new(),
            access_tokens: Vec::new(),
        });
        let index = self.sessions.len() - 1;
        self.add_refresh_token(index);
        self.issue(index)
    }

    fn add_refresh_token(&mut self, index: usize) {
        self.issued += 1;
        let token = format!("secret-refresh-{}", self.issued);
        self.sessions[index].refresh_tokens.push(token);
    }

    /// Answers with the current refresh token and a new access token.
    fn issue(&mut self, index: usize) -> Reply {
        self.issued += 1;
        let access = format!("secret-access-{}", self.issued);
        let session = &mut self.sessions[index];
        session.access_tokens.push(access.clone());
        let user = &self.users[&session.email];
        self.access_tokens.insert(access.clone(), user.id);
        let metadata = match &user.language {
            Some(language) => json!({"lang": language}),
            None => json!({}),
        };
        let answer = json!({
            "access_token": access,
            "token_type": "bearer",
            "expires_in": self.lifetime,
            // As if the clocks differed.
            "expires_at": 1,
            "refresh_token": session.refresh_tokens.last(),
            "user": {
                "id": format!("secret-user-{}", user.id),
                "email": session.email,
                "user_metadata": metadata,
            },
        });
        (200, answer.to_string())
    }

    fn refresh(&mut self, body: &Value) -> Reply {
        let token = text(body, "refresh_token");
        let places = self
            .sessions
            .iter()
            .enumerate()
            .find_map(|(index, session)| {
                let position = session.refresh_tokens.iter().position(|it| *it == token)?;
                Some((index, session.refresh_tokens.len() - 1 - position))
            });
        match places {
            None => {
                let message = "Invalid Refresh Token: Refresh Token Not Found";
                refuse(400, "refresh_token_not_found", message)
            }
            Some((index, 0)) => {
                self.add_refresh_token(index);
                self.issue(index)
            }
            // The client did not get or save the last answer.
            Some((index, 1)) => self.issue(index),
            Some((index, _)) => {
                self.sessions.remove(index);
                let message = "Invalid Refresh Token: Already Used";
                refuse(400, "refresh_token_already_used", message)
            }
        }
    }

    fn session_of(&self, request: &Request) -> Result<usize, Reply> {
        let Some(token) = request.bearer() else {
            let message = "This endpoint requires a valid Bearer token";
            return Err(refuse(401, "no_authorization", message));
        };
        let user = self.access_tokens.get(token);
        let Some(user) = user.filter(|_| !self.expired.contains(token)) else {
            return Err(refuse(403, "bad_jwt", "invalid JWT: token is expired"));
        };
        if !self.users.values().any(|known| known.id == *user) {
            let message = "User from sub claim in JWT does not exist";
            return Err(refuse(403, "user_not_found", message));
        }
        let mut sessions = self.sessions.iter();
        sessions
            .position(|session| session.access_tokens.iter().any(|known| known == token))
            .ok_or_else(|| {
                let message = "Session from session_id claim in JWT does not exist";
                refuse(403, "session_not_found", message)
            })
    }

    /// Another service does it. That knows only what is in the token, and not whether the session or
    /// the user still exists.
    fn delete_user(&mut self, request: &Request) -> Reply {
        let Some(token) = request.bearer() else {
            let message = "permission denied for function delete_my_account";
            return refuse(401, "42501", message);
        };
        let Some(id) = self.access_tokens.get(token) else {
            return refuse(401, "PGRST301", "No suitable key or wrong key type");
        };
        if self.expired.contains(token) {
            return refuse(401, "PGRST303", "JWT expired");
        }
        let mut users = self.users.iter();
        if let Some((email, _)) = users.find(|(_, user)| user.id == *id) {
            let email = email.clone();
            self.users.remove(&email);
            self.sessions.retain(|session| session.email != email);
        }
        (204, String::new())
    }
}

fn text(body: &Value, field: &str) -> String {
    body[field].as_str().unwrap_or_default().to_owned()
}

struct Request {
    path: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Request {
    fn parse(text: &str) -> Option<Self> {
        let (head, body) = text.split_once("\r\n\r\n")?;
        let mut lines = head.lines();
        let (method, path) = lines.next()?.split_once(' ')?;
        let expected = match path.starts_with("/auth/v1/user ") {
            true => "PUT",
            false => "POST",
        };
        if method != expected {
            return None;
        }
        let headers = lines.filter_map(|line| line.split_once(':'));
        Some(Self {
            path: path.split(' ').next()?.to_owned(),
            headers: headers
                .map(|(name, value)| (name.to_lowercase(), value.trim().to_owned()))
                .collect(),
            body: serde_json::from_str(body).ok()?,
        })
    }

    fn bearer(&self) -> Option<&str> {
        self.header("authorization")?.strip_prefix("Bearer ")
    }

    fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        let (_, value) = headers.find(|(known, _)| known == name)?;
        Some(value)
    }
}

impl FakeSupabase {
    /// What every request must have.
    pub const KEY: &str = "sb_publishable_test";

    pub async fn start() -> Self {
        let shared = Arc::<Shared>::default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(accept(listener, Arc::clone(&shared))).abort_handle();
        Self {
            address,
            shared,
            task,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state()
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The code in the last message to the address, if it can still be used.
    pub fn code(&self, email: &str) -> Option<String> {
        self.state().users.get(email)?.code.clone()
    }

    /// The language of the messages to the address, if it is known.
    pub fn language(&self, email: &str) -> Option<String> {
        self.state().users[email].language.clone()
    }

    /// Makes a user as the first version of the application did, of whom no language is known.
    pub fn add_user(&self, email: &str) {
        self.state().user(email);
    }

    /// Lets so much time pass that another code can be requested.
    pub fn pass_minute(&self) {
        for user in self.state().users.values_mut() {
            user.is_recent = false;
        }
    }

    /// Lets so much time pass that the codes cannot be used anymore.
    pub fn expire_codes(&self) {
        for user in self.state().users.values_mut() {
            user.code = None;
        }
    }

    /// How many seconds new access tokens are valid, as the server says it.
    pub fn set_lifetime(&self, seconds: u64) {
        self.state().lifetime = seconds;
    }

    /// Accepts none of the access tokens so far anymore.
    pub fn expire_access_tokens(&self) {
        let state = &mut *self.state();
        state.expired.extend(state.access_tokens.keys().cloned());
    }

    /// Whether requests with this access token would be accepted.
    pub fn accepts(&self, access_token: &str) -> bool {
        let state = self.state();
        let mut sessions = state.sessions.iter();
        sessions.any(|it| it.access_tokens.iter().any(|known| known == access_token))
            && !state.expired.contains(access_token)
    }

    /// Ends all sessions, as if the user had been deleted.
    pub fn end_sessions(&self) {
        self.state().sessions.clear();
    }

    pub fn session_count(&self) -> usize {
        self.state().sessions.len()
    }

    pub fn has_user(&self, email: &str) -> bool {
        self.state().users.contains_key(email)
    }

    /// Changes the address of a user, as on a website.
    pub fn rename(&self, old: &str, new: &str) {
        let mut state = self.state();
        let user = state.users.remove(old).unwrap();
        state.users.insert(new.to_owned(), user);
        for session in &mut state.sessions {
            if session.email == old {
                new.clone_into(&mut session.email);
            }
        }
    }

    /// Accepts the logins at this server as those at Google.
    pub fn trust_google(&self, server: &FakeOAuth) {
        self.state().trusted = Some(server.clone());
    }

    /// Accepts these tokens of Google once. `hashed_nonce` is what Google got.
    pub fn expect_google(
        &self,
        id_token: &str,
        access_token: &str,
        hashed_nonce: &str,
        email: &str,
    ) {
        let token = GoogleToken {
            access_token: access_token.to_owned(),
            hashed_nonce: hashed_nonce.to_owned(),
            email: email.to_owned(),
        };
        self.state().google.insert(id_token.to_owned(), token);
    }

    /// Lets the next request go wrong. Later calls are for the requests after it.
    pub fn fail(&self, fault: UserFault) {
        self.state().faults.push_back(fault);
    }

    /// Lets one answer go on that is held.
    pub fn release(&self) {
        self.shared.released.notify_one();
    }

    /// The paths of all requests so far.
    pub fn requests(&self) -> Vec<String> {
        self.state().requests.clone()
    }

    /// Waits until `count` requests have arrived and were done.
    pub async fn received(&self, count: usize) {
        loop {
            let notified = self.shared.received.notified();
            if self.state().requests.len() >= count {
                return;
            }
            notified.await;
        }
    }
}

impl Drop for FakeSupabase {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    while let Ok((stream, _)) = listener.accept().await {
        let shared = Arc::clone(&shared);
        tokio::spawn(async move { serve(stream, &shared).await });
    }
}

async fn serve(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let Some(request) = web::read(&mut stream).await? else {
        return Ok(());
    };
    let Some(request) = Request::parse(&request) else {
        return Ok(());
    };
    let (fault, (status, body)) = {
        let mut state = shared.state();
        let fault = state.faults.pop_front();
        let reply = match &fault {
            Some(UserFault::Reply(status, body)) => (*status, body.clone()),
            _ => state.handle(&request),
        };
        state.requests.push(request.path);
        (fault, reply)
    };
    shared.received.notify_waiters();
    match fault {
        Some(UserFault::Lose) => return Ok(()),
        Some(UserFault::Hold) => shared.released.notified().await,
        _ => {}
    }
    let answer = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(answer.as_bytes()).await?;
    stream.shutdown().await
}
