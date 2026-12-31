//! Command line tool for debugging, automated tests and soak tests.

use std::{
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use mail_cli::{
    audit::audit,
    samples::FOLDER,
    soak::{self, Log, Options},
    sort_report::sort_report,
};
use mail_engine::{
    Account, Accounts, Bodies, Connector, Engine, Intervals, KeyringSecretStore, OAuthClients,
    PasswordAccount, Provider, Server, SmtpConnector, Statuses, Store, Sync, TlsMode, Vault,
    edition::Edition,
    folders,
    folders::NewFolder,
    gate::{self, Gate},
    messages::{self, Flags, NewMessage},
    preset, search,
    secrecy::SecretString,
    transfer,
};
use tracing_subscriber::EnvFilter;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(
    about,
    version = concat!(
        env!("CARGO_PKG_VERSION"),
        "\nCopyright © 2025-2026 ",
        env!("CARGO_PKG_AUTHORS"),
        " and Colimail contributors\n",
        env!("CARGO_PKG_HOMEPAGE"),
        "\nLicense: ",
        env!("CARGO_PKG_LICENSE")
    )
)]
struct Cli {
    /// Directory for the database. There is no default, to keep development data apart.
    #[arg(long, env = "COLIMAIL_DATA_DIR")]
    data_dir: PathBuf,
    /// JSON file with the OAuth clients. Only needed for Gmail and Outlook.
    #[arg(long, env = "COLIMAIL_OAUTH_CREDENTIALS")]
    oauth_credentials: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Manage accounts
    #[command(subcommand)]
    Account(AccountCommand),
    /// Bring the local copy of an account up to date and complete its history. Only changes from
    /// the desktop app that are still waiting are written to the server. It can be interrupted, and
    /// continues the next time.
    Sync {
        id: i64,
        /// Also trust the authority in this PEM file. For test servers.
        #[arg(long, value_name = "FILE")]
        trust: Option<PathBuf>,
    },
    /// Keep all accounts up to date until Ctrl+C, and print what they are doing. Only changes that
    /// are still waiting are written to the servers, and messages in the outbox are sent.
    Run {
        /// Also trust the authority in this PEM file. For test servers.
        #[arg(long, value_name = "FILE")]
        trust: Option<PathBuf>,
    },
    /// Compare the local copy of an account with the server, and print what differs. This only
    /// reads from the server.
    Audit {
        id: i64,
        /// Also trust the authority in this PEM file. For test servers.
        #[arg(long, value_name = "FILE")]
        trust: Option<PathBuf>,
    },
    /// Keep all accounts up to date for hours, and regularly compare them with their servers. The
    /// results have no private data in them. Do not run the desktop app with the same data
    /// meanwhile.
    Soak {
        /// The directory for the results
        #[arg(long, value_name = "DIRECTORY")]
        log: PathBuf,
        #[arg(long, default_value_t = 12)]
        hours: u64,
        /// The pause between two comparisons
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..))]
        minutes: u64,
        /// Add a made-up message to the folder Colimail-Test of every account each time. Without
        /// this, nothing is written to the servers.
        #[arg(long)]
        feed: bool,
        /// Also trust the authority in this PEM file. For test servers.
        #[arg(long, value_name = "FILE")]
        trust: Option<PathBuf>,
    },
    /// Add made-up messages to the folder Colimail-Test ON THE SERVER. Nothing else is changed.
    Seed {
        id: i64,
        #[arg(long, default_value_t = 600)]
        count: u32,
        /// Also trust the authority in this PEM file. For test servers.
        #[arg(long, value_name = "FILE")]
        trust: Option<PathBuf>,
    },
    /// Search the local messages, the newest first. The text of messages that were not downloaded
    /// is not searched.
    Search {
        query: String,
        /// Only search this account
        #[arg(long)]
        account: Option<i64>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Sort the downloaded messages in the inboxes into advertising, transactions and the rest, and
    /// list them in a page in the data directory. This changes no message and uses no network, and
    /// prints only numbers. Like every command, it brings an older database up to date.
    SortReport {
        /// A page from an earlier report about the same data, to list first what is different
        #[arg(long, value_name = "FILE")]
        compare: Option<PathBuf>,
        /// Also print which lines of the lists have decided, and what could be learned from
        /// messages that were deleted unread
        #[arg(long)]
        details: bool,
    },
    /// Copy all data with the logins to the released application, so that nobody has to log in
    /// again. The original stays as it is. Nothing may use either of them meanwhile.
    CopyToRelease {
        /// The data directory of the released application. It must be empty or not exist.
        to: PathBuf,
    },
    /// Fill a local folder with made-up messages, to try the interface with a large mailbox. Use an
    /// account whose server cannot be reached, because a sync removes folders that the server does
    /// not have.
    Fill {
        account: i64,
        #[arg(long, default_value = "Made up")]
        folder: String,
        #[arg(long, default_value_t = 500_000)]
        count: u32,
    },
}

#[derive(Subcommand)]
enum AccountCommand {
    /// Add an account. Gmail and Outlook log in through the browser, others with a password.
    Add(Box<AddArgs>),
    /// List the accounts
    List,
    /// Log in again to a Gmail or Outlook account
    Login { id: i64 },
    /// Remove an account with all its local data. Nothing changes on the server.
    Remove { id: i64 },
}

#[derive(Args)]
struct AddArgs {
    provider: ProviderArg,
    /// The address. Optional for Gmail and Outlook, where it only preselects the account.
    #[arg(long)]
    email: Option<String>,
    /// The name that recipients see
    #[arg(long)]
    display_name: Option<String>,
    /// The user name, if it is not the address
    #[arg(long)]
    login_name: Option<String>,
    #[arg(long)]
    imap_host: Option<String>,
    #[arg(long)]
    imap_port: Option<u16>,
    #[arg(long)]
    imap_tls: Option<TlsArg>,
    #[arg(long)]
    smtp_host: Option<String>,
    #[arg(long)]
    smtp_port: Option<u16>,
    #[arg(long)]
    smtp_tls: Option<TlsArg>,
    /// Use a password, and read it from standard input instead of asking for it
    #[arg(long)]
    password_stdin: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum ProviderArg {
    Gmail,
    Outlook,
    Gmx,
    Other,
}

#[derive(Clone, Copy, ValueEnum)]
enum TlsArg {
    Implicit,
    Starttls,
}

impl From<ProviderArg> for Provider {
    fn from(provider: ProviderArg) -> Self {
        match provider {
            ProviderArg::Gmail => Self::Gmail,
            ProviderArg::Outlook => Self::Outlook,
            ProviderArg::Gmx => Self::Gmx,
            ProviderArg::Other => Self::Other,
        }
    }
}

impl From<TlsArg> for TlsMode {
    fn from(tls: TlsArg) -> Self {
        match tls {
            TlsArg::Implicit => Self::Implicit,
            TlsArg::Starttls => Self::StartTls,
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    mail_log::replace_panic_hook();
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .init();
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            match error.downcast_ref::<mail_engine::Error>() {
                Some(known) => eprintln!("error [{}]: {known}", known.code()),
                None => eprintln!("error: {error}"),
            }
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<()> {
    let clients = match &cli.oauth_credentials {
        Some(path) => OAuthClients::load(path)?,
        None => OAuthClients::default(),
    };
    let data_dir = cli.data_dir;
    if let Command::CopyToRelease { to } = cli.command {
        return copy_to_release(data_dir, to).await;
    }
    let (store, accounts) = gate::open(vault(data_dir.clone()).await?, clients).await?;

    let result = match cli.command {
        Command::Account(command) => {
            account(&accounts, &Bodies::new(Arc::clone(&store)), command).await
        }
        Command::Sync { id, trust } => {
            sync(Arc::clone(&store), &accounts, id, trust.as_deref()).await
        }
        Command::Run { trust } => {
            keep_in_sync(Arc::clone(&store), &accounts, trust.as_deref()).await
        }
        Command::Audit { id, trust } => compare(&store, &accounts, id, trust.as_deref()).await,
        Command::Soak {
            log,
            hours,
            minutes,
            feed,
            trust,
        } => {
            let options = Options {
                duration: Duration::from_hours(hours),
                interval: Duration::from_mins(minutes),
                feed,
            };
            let connector = connector(trust.as_deref())?;
            soak(Arc::clone(&store), &accounts, connector, options, &log).await
        }
        Command::Seed { id, count, trust } => {
            let run = format!("seed-{id}-{}", now().as_secs());
            let connector = connector(trust.as_deref())?;
            soak::add_samples(&accounts, &connector, id, &run, 1, count).await?;
            println!("Added {count} messages to {FOLDER}.");
            Ok(())
        }
        Command::Search {
            query,
            account,
            limit,
        } => find(&store, query, account, limit).await,
        Command::SortReport { compare, details } => {
            sort(Arc::clone(&store), &data_dir, compare.as_deref(), details).await
        }
        Command::Fill {
            account,
            folder,
            count,
        } => fill(&store, account, folder, count).await,
        Command::CopyToRelease { .. } => unreachable!("it does not use the open store"),
    };

    drop(accounts);
    if let Some(store) = Arc::into_inner(store) {
        tokio::task::spawn_blocking(move || store.close()).await?;
    }
    result
}

async fn copy_to_release(from: PathBuf, to: PathBuf) -> Result<()> {
    let dir = from.clone();
    let open = move || {
        // The names of the secrets start with the ID of the data, which the copy keeps.
        let open = |edition: Edition| KeyringSecretStore::open(edition.keyring_service(), &dir);
        mail_store::Result::Ok((open(Edition::Development)?, open(Edition::Release)?))
    };
    // Otherwise a mistyped name would create a directory.
    if !from.join("profile-id").try_exists()? {
        return Err("there is no data in this directory".into());
    }
    let (old, new) = tokio::task::spawn_blocking(open)
        .await?
        .map_err(mail_engine::Error::from)?;
    transfer::copy(from, to.clone(), Arc::new(old), Arc::new(new), unlock).await?;
    println!("Copied to {}.", to.display());
    Ok(())
}

/// Asks for the master password if there is one.
async fn unlock(gate: &Gate) -> mail_engine::Result<()> {
    if gate.protection()?.locked && io::stdin().is_terminal() {
        let password =
            rpassword::prompt_password("Master password: ").map_err(mail_store::Error::Io)?;
        gate.unlock(password.into(), async |_| Ok(())).await?;
    }
    Ok(())
}

async fn vault(data_dir: PathBuf) -> Result<Arc<Vault>> {
    let dir = data_dir.clone();
    let open = move || KeyringSecretStore::open(Edition::Development.keyring_service(), &dir);
    let secrets = tokio::task::spawn_blocking(open).await?;
    let secrets = Arc::new(secrets.map_err(mail_engine::Error::from)?);
    let gate = Gate::new(data_dir, secrets).await?;
    unlock(&gate).await?;
    let locked =
        "the data is locked with a master password, and there is no terminal to ask for it";
    gate.vault().ok_or_else(|| locked.into())
}

fn connector(trust: Option<&Path>) -> Result<Connector> {
    let connector = match trust {
        Some(path) => Connector::trusting(&std::fs::read_to_string(path)?),
        None => Connector::new(),
    };
    Ok(connector.map_err(mail_engine::Error::from)?)
}

fn outgoing(trust: Option<&Path>) -> Result<SmtpConnector> {
    let connector = match trust {
        Some(path) => SmtpConnector::trusting(&std::fs::read_to_string(path)?),
        None => Ok(SmtpConnector::new()),
    };
    Ok(connector.map_err(mail_engine::Error::from)?)
}

async fn keep_in_sync(store: Arc<Store>, accounts: &Accounts, trust: Option<&Path>) -> Result<()> {
    let sync = Sync::new(Arc::clone(&store), accounts.clone(), connector(trust)?);
    let sync = sync.outgoing(outgoing(trust)?);
    let bodies = Bodies::new(store);
    let engine = Engine::start(accounts.clone(), sync, bodies, Intervals::default());
    let mut statuses = engine.statuses();
    let mut known = Statuses::new();
    loop {
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                result?;
                break;
            }
            _ = statuses.changed() => {
                let current = statuses.borrow_and_update().clone();
                for (id, status) in &current {
                    if known.get(id) != Some(status) {
                        println!("{id}: {status:?}");
                    }
                }
                known = current;
            }
        }
    }
    engine.stop().await;
    Ok(())
}

async fn sync(store: Arc<Store>, accounts: &Accounts, id: i64, trust: Option<&Path>) -> Result<()> {
    let skipped = Sync::new(store, accounts.clone(), connector(trust)?)
        .run(id)
        .await?;
    println!("Synced. Folders that could not be read: {}", skipped.len());
    Ok(())
}

async fn compare(store: &Store, accounts: &Accounts, id: i64, trust: Option<&Path>) -> Result<()> {
    let report = audit(store, accounts, &connector(trust)?, id).await?;
    println!(
        "Folders: {}, of which incomplete: {}, refused: {}",
        report.folders, report.incomplete, report.refused
    );
    println!(
        "Messages on the server: {}, here: {}, in the largest folder: {}, CONDSTORE: {}",
        report.on_server, report.local, report.largest, report.has_condstore
    );
    println!("Changes that were not sent yet: {}", report.waiting);
    for difference in &report.differences {
        println!("{difference:?}");
    }
    if report.differences.is_empty() {
        println!("No differences.");
        Ok(())
    } else {
        Err(format!("{} differences", report.differences.len()).into())
    }
}

async fn soak(
    store: Arc<Store>,
    accounts: &Accounts,
    connector: Connector,
    options: Options,
    dir: &Path,
) -> Result<()> {
    let (log, path) = Log::create(dir)?;
    println!("Writing to {}. Press Ctrl+C to stop.", path.display());
    let stop = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            eprintln!("Ctrl+C does not work: {error}");
            std::future::pending::<()>().await;
        }
    };
    let summary = soak::soak(store, accounts, connector, options, log, stop).await?;
    println!("{summary:?}");
    if summary.problems > 0 || summary.audits == 0 {
        return Err("the test did not pass, see the log".into());
    }
    Ok(())
}

async fn find(store: &Store, query: String, account: Option<i64>, limit: usize) -> Result<()> {
    let rows = store
        .read(move |tx| messages::rows(tx, &search::search(tx, account, &query, limit)?))
        .await?;
    for row in rows {
        let subject = row.subject.unwrap_or_default();
        println!("{}\t{}\t{subject}", row.message_id, row.received_at);
    }
    Ok(())
}

async fn sort(
    store: Arc<Store>,
    data_dir: &Path,
    earlier: Option<&Path>,
    has_details: bool,
) -> Result<()> {
    let report = sort_report(store, data_dir, earlier)
        .await
        .map_err(mail_engine::Error::from)?;
    println!("{}", report.summary);
    if has_details {
        println!(
            "{}{}\n{}",
            report.learning, report.following, report.reasons
        );
    }
    println!("The list is in {}.", report.page.display());
    Ok(())
}

async fn account(accounts: &Accounts, bodies: &Bodies, command: AccountCommand) -> Result<()> {
    match command {
        AccountCommand::Add(args) => print(&add(accounts, *args).await?),
        AccountCommand::List => accounts.list().await?.iter().for_each(print),
        AccountCommand::Login { id } => {
            let known = accounts.list().await?;
            let account = known
                .iter()
                .find(|account| account.id == id)
                .ok_or(mail_engine::Error::AccountNotFound)?;
            let login = accounts
                .start_login(account.provider, Some(account.login_name()))
                .await?;
            ask_to_open(login.url());
            accounts.reauthorize(id, login).await?;
            println!("Logged in.");
        }
        AccountCommand::Remove { id } => {
            accounts.remove(id).await?;
            // Otherwise its messages would stay on the disk until the engine runs again.
            bodies.clean().await?;
            println!("Removed.");
        }
    }
    Ok(())
}

async fn add(accounts: &Accounts, args: AddArgs) -> Result<Account> {
    let provider = Provider::from(args.provider);
    let has_server = args.imap_host.is_some() || args.smtp_host.is_some();
    if matches!(provider, Provider::Gmail | Provider::Outlook)
        && !args.password_stdin
        && !has_server
    {
        let login = accounts
            .start_login(provider, args.email.as_deref())
            .await?;
        ask_to_open(login.url());
        return Ok(accounts.add_oauth(login, args.display_name).await?);
    }

    let (imap, smtp) = preset(provider).unzip();
    let imap = server(imap, args.imap_host, args.imap_port, args.imap_tls, "imap")?;
    let smtp = server(smtp, args.smtp_host, args.smtp_port, args.smtp_tls, "smtp")?;
    let email = args.email.ok_or("--email is required")?;
    let login_name = args.login_name.as_deref();
    // Checked before asking for the password.
    let account =
        PasswordAccount::new(provider, &email, login_name, args.display_name, imap, smtp)?;
    let password = read_password(args.password_stdin)?;
    Ok(accounts.add_password(account, &password).await?)
}

/// Combines the options with the preset of the provider.
fn server(
    preset: Option<Server>,
    host: Option<String>,
    port: Option<u16>,
    tls: Option<TlsArg>,
    name: &str,
) -> Result<Server> {
    let implicit_port = if name == "imap" { 993 } else { 465 };
    let preset = match (preset, host) {
        (Some(server), None) => server,
        // Port and TLS mode of a preset say nothing about another server.
        (_, Some(host)) => Server {
            host,
            port: implicit_port,
            tls: TlsMode::Implicit,
        },
        (None, None) => return Err(format!("--{name}-host is required").into()),
    };
    Ok(Server {
        host: preset.host,
        port: port.unwrap_or(preset.port),
        tls: tls.map_or(preset.tls, TlsMode::from),
    })
}

fn read_password(from_stdin: bool) -> Result<SecretString> {
    if from_stdin {
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        Ok(line.trim_end_matches(['\r', '\n']).into())
    } else if io::stdin().is_terminal() {
        Ok(rpassword::prompt_password("Password: ")?.into())
    } else {
        Err("there is no terminal to ask for the password, use --password-stdin".into())
    }
}

fn ask_to_open(url: &str) {
    println!("Open this address in your browser and log in:\n\n{url}\n");
}

fn now() -> Duration {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default()
}

fn print(account: &Account) {
    println!(
        "{}\t{}\t{}\t{}\t{}:{}\t{}:{}",
        account.id,
        account.email,
        account.provider.as_str(),
        account.state.as_str(),
        account.imap.host,
        account.imap.port,
        account.smtp.host,
        account.smtp.port,
    );
}

async fn fill(store: &Store, account: i64, name: String, count: u32) -> Result<()> {
    const BATCH: u32 = 5_000;
    const SENDERS: [&str; 6] = [
        "Alice Example",
        "Bob 王",
        "Carol",
        "陈小明",
        "Dave",
        "Eve Müller",
    ];
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .cast_signed();
    let folder = NewFolder {
        remote_name: name.clone(),
        display_name: name.clone(),
        role: None,
        delimiter: None,
        selectable: true,
    };
    let folder_id = store
        .write(move |tx| {
            folders::save(tx, account, &folder)?;
            let list = folders::list(tx, account)?;
            Ok(list
                .into_iter()
                .find(|item| item.remote_name == name)
                .map(|item| item.id))
        })
        .await?
        .ok_or("the folder was not saved")?;
    let mut done = 0;
    while done < count {
        let batch: Vec<_> = (done + 1..=count.min(done + BATCH))
            .map(|number| {
                let sender = SENDERS[number as usize % SENDERS.len()];
                NewMessage {
                    uid: number,
                    subject: Some(format!("Made-up message {number} · 测试邮件 {number}")),
                    from_json: Some(format!(
                        r#"[{{"name":"{sender}","email":"sender{}@example.com"}}]"#,
                        number % 97
                    )),
                    received_at: now - i64::from(number) * 300,
                    size: 2_000,
                    flags: Flags {
                        seen: number % 4 != 0,
                        flagged: number % 50 == 0,
                        ..Flags::default()
                    },
                    ..NewMessage::default()
                }
            })
            .collect();
        done += u32::try_from(batch.len())?;
        store
            .write(move |tx| {
                for message in &batch {
                    messages::save(tx, account, folder_id, message)?;
                }
                Ok(())
            })
            .await?;
        println!("{done} of {count}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn command_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn options_override_the_preset() {
        let gmx = || preset(Provider::Gmx).unwrap().1;
        let kept = server(Some(gmx()), None, None, None, "smtp").unwrap();
        assert_eq!(kept, gmx());

        let port = server(Some(gmx()), None, Some(465), Some(TlsArg::Implicit), "smtp").unwrap();
        assert_eq!(port.host, gmx().host);
        assert_eq!((port.port, port.tls), (465, TlsMode::Implicit));

        let host = Some("mail.example.com".to_owned());
        let own = server(Some(gmx()), host, None, None, "smtp").unwrap();
        assert_eq!((own.port, own.tls), (465, TlsMode::Implicit));

        assert!(server(None, None, None, None, "imap").is_err());
    }
}
