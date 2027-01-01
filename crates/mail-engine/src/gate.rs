//! Whether the data can be opened, and the master password for that. This exists before the
//! [`crate::api::Api`], which needs the open database.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use mail_store::{
    Access, Lock, SecretStore, Store, USER_SESSION, Vault, accounts, accounts::Account,
};
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use tokio::{runtime::Handle, sync::Mutex as AsyncMutex, task::spawn_blocking};
use tracing::{info, warn};
use ts_rs::TS;

use crate::{Accounts, Error, OAuthClients, Result, accounts::secret_name};

/// What the interface may know before the password was entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Protection {
    /// Nothing else can be read until the password was entered.
    pub locked: bool,
    pub has_password: bool,
    /// After several wrong passwords, no other is accepted for this many seconds.
    pub wait_seconds: u32,
}

/// Why nothing could be opened at the start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StartProblem {
    /// The one of the error.
    pub code: String,
    /// Where the data is, for the user, who may want to restore or copy it.
    pub data_dir: String,
}

#[derive(Clone)]
enum State {
    Locked(Arc<Lock>),
    Open(Arc<Vault>),
}

pub struct Gate {
    state: Mutex<State>,
    /// Held while the state or the password changes.
    turn: AsyncMutex<()>,
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(work).await.map_err(|_| Error::Panicked)?
}

impl Gate {
    pub async fn new(data_dir: PathBuf, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        let access = blocking(move || Ok(Access::new(&data_dir, secrets)?)).await?;
        let state = match access {
            Access::Open(vault) => State::Open(Arc::new(vault)),
            Access::Locked(lock) => State::Locked(Arc::new(lock)),
        };
        Ok(Self {
            state: Mutex::new(state),
            turn: AsyncMutex::default(),
        })
    }

    fn state(&self) -> State {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.clone()
    }

    /// The keys, unless the password is needed for them.
    pub fn vault(&self) -> Option<Arc<Vault>> {
        match self.state() {
            State::Open(vault) => Some(vault),
            State::Locked(_) => None,
        }
    }

    pub fn protection(&self) -> Result<Protection> {
        // Rounded up, so that another try works after that time.
        let seconds = |time: Duration| time.as_millis().div_ceil(1000) as u32;
        Ok(match self.state() {
            State::Locked(lock) => Protection {
                locked: true,
                has_password: true,
                wait_seconds: seconds(lock.wait()),
            },
            State::Open(vault) => Protection {
                locked: false,
                has_password: vault.has_password()?,
                wait_seconds: seconds(vault.wait()),
            },
        })
    }

    /// Opens the data with the password, and lets `start` use it. If that fails, it stays locked.
    /// Does nothing if it is open already.
    pub async fn unlock<F>(
        &self,
        password: SecretString,
        start: impl FnOnce(Arc<Vault>) -> F,
    ) -> Result<()>
    where
        F: Future<Output = Result<()>>,
    {
        self.pass(
            move |lock| Ok(lock.unlock(password.expose_secret())?),
            start,
        )
        .await
    }

    /// For somebody who has forgotten the password: deletes all data, and starts without any.
    pub async fn start_over<F>(&self, start: impl FnOnce(Arc<Vault>) -> F) -> Result<()>
    where
        F: Future<Output = Result<()>>,
    {
        self.pass(|lock| Ok(lock.delete_everything()?), start).await
    }

    async fn pass<F>(
        &self,
        open: impl FnOnce(&Lock) -> Result<Vault> + Send + 'static,
        start: impl FnOnce(Arc<Vault>) -> F,
    ) -> Result<()>
    where
        F: Future<Output = Result<()>>,
    {
        let _turn = self.turn.lock().await;
        let State::Locked(lock) = self.state() else {
            return Ok(());
        };
        let vault = Arc::new(blocking(move || open(&lock)).await?);
        start(Arc::clone(&vault)).await?;
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = State::Open(vault);
        info!("the data was unlocked");
        Ok(())
    }

    async fn change<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Vault) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let _turn = self.turn.lock().await;
        let vault = self.vault().ok_or(mail_store::Error::Locked)?;
        blocking(move || work(&vault)).await
    }

    /// Sets the password that is needed to open the data.
    pub async fn set_password(&self, accounts: &Accounts, password: SecretString) -> Result<()> {
        let store = Arc::clone(accounts.store());
        let runtime = Handle::current();
        let names = move || {
            let accounts = runtime.block_on(store.read(accounts::list))?;
            Ok(login_names(&accounts))
        };
        let set = move |vault: &Vault| Ok(vault.set_password(password.expose_secret(), names)?);
        self.change(set).await?;
        info!("a master password was set");
        Ok(())
    }

    pub async fn change_password(&self, current: SecretString, new: SecretString) -> Result<()> {
        let change = move |vault: &Vault| {
            Ok(vault.change_password(current.expose_secret(), new.expose_secret())?)
        };
        self.change(change).await?;
        info!("the master password was changed");
        Ok(())
    }

    pub async fn remove_password(&self, current: SecretString) -> Result<()> {
        self.change(move |vault| Ok(vault.remove_password(current.expose_secret())?))
            .await?;
        info!("the master password was removed");
        Ok(())
    }
}

/// The names of everything in the keyring that lets somebody log in somewhere.
pub(crate) fn login_names(accounts: &[Account]) -> Vec<String> {
    let names = accounts.iter().map(|account| secret_name(account.id));
    names.chain([USER_SESSION.to_owned()]).collect()
}

/// Opens the database and the accounts in it.
pub async fn open(vault: Arc<Vault>, clients: OAuthClients) -> Result<(Arc<Store>, Accounts)> {
    let keys = Arc::clone(&vault);
    let store = Arc::new(blocking(move || Ok(keys.open_store()?)).await?);
    let list: Vec<Account> = store.read(accounts::list).await?;
    let secrets = Arc::clone(&vault);
    let seal = move || {
        // Another program may have saved some while a password was being set.
        // One that fails must not leave the others readable.
        let names = login_names(&list).into_iter();
        let results: Vec<_> = names.map(|name| secrets.seal(&name)).collect();
        Ok(results
            .into_iter()
            .collect::<std::result::Result<(), _>>()?)
    };
    if vault.has_password()?
        && let Err(error) = blocking(seal).await
    {
        // The accounts will report the same problem. Reading messages works without the keyring.
        warn!(%error, "cannot encrypt the logins");
    }
    let accounts = Accounts::new(Arc::clone(&store), vault, clients);
    Ok((store, accounts))
}
