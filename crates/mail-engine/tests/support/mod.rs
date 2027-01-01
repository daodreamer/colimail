//! An engine whose Gmail client uses a fake authorization server.

use std::{ops::Deref, sync::Arc};

use mail_engine::{
    Accounts, BrowserTurn, MemorySecretStore, OAuthClients, Store, secrecy::SecretString,
};
use mail_proto::oauth::{OAuthClient, OAuthServer};
use mail_test_server::FakeOAuth;
use tempfile::TempDir;

pub const CLIENT_SECRET: &str = "client-secret-value";
const MAIL_SCOPE: &str = "https://mail.example.com/";

#[derive(Clone)]
pub struct AuthServer(FakeOAuth);

impl Deref for AuthServer {
    type Target = FakeOAuth;

    fn deref(&self) -> &FakeOAuth {
        &self.0
    }
}

impl AuthServer {
    pub fn client(&self) -> OAuthClient {
        let server = OAuthServer {
            auth_url: format!("{}/authorize", self.0.url()),
            token_url: format!("{}/token", self.0.url()),
            scopes: vec!["openid".to_owned(), MAIL_SCOPE.to_owned()],
            mail_scope: Some(MAIL_SCOPE.to_owned()),
            extra_params: vec![("prompt".to_owned(), "consent".to_owned())],
        };
        let secret = SecretString::from(CLIENT_SECRET);
        OAuthClient::new(server, "client-id".to_owned(), Some(secret), 0).unwrap()
    }

    /// For signing in to Colimail itself, with what Google is asked for.
    fn identity_client(&self) -> OAuthClient {
        let server = OAuthServer {
            auth_url: format!("{}/authorize", self.0.url()),
            token_url: format!("{}/token", self.0.url()),
            ..OAuthServer::google_identity()
        };
        let secret = SecretString::from(CLIENT_SECRET);
        OAuthClient::new(server, "client-id".to_owned(), Some(secret), 0).unwrap()
    }

    /// Like [`AuthServer::approve`], for what is not about mail.
    #[allow(dead_code, reason = "not every test signs in to Colimail")]
    pub async fn allow(&self, login_url: &str) -> String {
        self.0.approve(login_url).await
    }

    /// Does what the browser does after the user agreed, and returns the page they see.
    pub async fn approve(&self, login_url: &str) -> String {
        let page = self.0.approve(login_url).await;
        let state = self.state();
        let query = state.logins.last().unwrap();
        assert_eq!(query["client_id"], "client-id");
        assert_eq!(query["scope"], format!("openid {MAIL_SCOPE}"));
        assert_eq!(query["prompt"], "consent");
        assert!(!query.contains_key("nonce"));
        page
    }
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
        let server = AuthServer(FakeOAuth::start().await);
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
            google_identity: Some(self.server.identity_client()),
            turn: BrowserTurn::default(),
        };
        self.accounts = Accounts::new(self.store.clone(), self.secrets.clone(), clients);
    }
}
