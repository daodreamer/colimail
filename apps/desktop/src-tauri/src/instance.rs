//! Only one application at a time uses a data directory. When it is started again, the one that is
//! running shows its window. Applications with different directories do not know each other.
//!
//! The lock ends with the process, however that happens. Whoever has it listens on a port of this
//! computer and writes that into a file next to the data, with a random word that others cannot
//! know. All one can ask for is the window, one for writing to an address, or that the application
//! quits as if the user had chosen that.

use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const LOCK_FILE: &str = "instance.lock";
const ADDRESS_FILE: &str = "instance.address";
/// How long the other one can take to end, or to start listening.
const PATIENCE: Duration = Duration::from_secs(40);
const PAUSE: Duration = Duration::from_millis(100);
/// How long a connection can take. Both sides are on this computer.
const TIMEOUT: Duration = Duration::from_secs(5);
const DONE: &[u8] = b"ok";
/// `options.rs` does not take longer ones.
const MAX_LINK: usize = 64 * 1024;

/// The right to use the data directory. It ends with the process.
pub struct Instance {
    listener: TcpListener,
    word: String,
    address_file: PathBuf,
    _lock: File,
}

/// What a running application is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    /// To show its window.
    Show,
    /// To write to the address in a link.
    Mail(String),
    /// Only whether it is there.
    Nothing,
    /// To quit, for an installer that wants to replace the program.
    Quit,
}

impl Wish {
    /// All have the same length.
    fn text(&self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Mail(_) => "mail",
            Self::Nothing => "none",
            Self::Quit => "quit",
        }
    }
}

pub enum Claim {
    First(Instance),
    /// Another one is running and has been told.
    Running,
}

/// Becomes the only one with this directory, or asks the one that is running for `wish`. If that one is
/// just ending, this waits for it.
pub fn claim(data_dir: &Path, wish: &Wish) -> io::Result<Claim> {
    claim_within(data_dir, wish, PATIENCE)
}

/// Asks the application that uses the directory to quit, and waits until it has ended. Returns
/// whether none is running then. The user may have decided to keep it open.
pub fn quit(data_dir: &Path, patience: Duration) -> bool {
    let Ok(lock) = File::open(data_dir.join(LOCK_FILE)) else {
        // Nobody has ever used it.
        return true;
    };
    let address_file = data_dir.join(ADDRESS_FILE);
    let start = Instant::now();
    let mut is_told = false;
    while matches!(lock.try_lock(), Err(TryLockError::WouldBlock)) {
        if start.elapsed() > patience {
            return false;
        }
        // It may just be starting.
        is_told = is_told || tell(&address_file, &Wish::Quit).is_ok();
        thread::sleep(PAUSE);
    }
    true
}

fn claim_within(data_dir: &Path, wish: &Wish, patience: Duration) -> io::Result<Claim> {
    mail_engine::create_data_dir(data_dir)?;
    let lock = File::create(data_dir.join(LOCK_FILE))?;
    let address_file = data_dir.join(ADDRESS_FILE);
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
        if tell(&address_file, wish).is_ok() {
            return Ok(Claim::Running);
        }
        if start.elapsed() > patience {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(PAUSE);
    }

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let word: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let port = listener.local_addr()?.port();
    fs::write(&address_file, format!("{port} {word}"))?;
    Ok(Claim::First(Instance {
        listener,
        word,
        address_file,
        _lock: lock,
    }))
}

/// Without the link, which follows after its length.
fn request(word: &str, wish: &Wish) -> String {
    format!("{word} {}", wish.text())
}

fn tell(address_file: &Path, wish: &Wish) -> io::Result<()> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let address = fs::read_to_string(address_file)?;
    let (port, word) = address.split_once(' ').ok_or_else(invalid)?;
    let port = port.parse().map_err(|_| invalid())?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    let mut asked = request(word, wish).into_bytes();
    if let Wish::Mail(link) = wish {
        let length = u32::try_from(link.len()).map_err(|_| invalid())?;
        asked.extend(length.to_be_bytes());
        asked.extend(link.as_bytes());
    }
    stream.write_all(&asked)?;
    let mut answer = [0; DONE.len()];
    stream.read_exact(&mut answer)?;
    if answer == DONE {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn read_link(stream: &mut TcpStream) -> io::Result<String> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = usize::try_from(u32::from_be_bytes(length)).unwrap_or(usize::MAX);
    if length > MAX_LINK {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut link = vec![0; length];
    stream.read_exact(&mut link)?;
    String::from_utf8(link).map_err(|_| io::ErrorKind::InvalidData.into())
}

impl Instance {
    /// Calls `grant` whenever somebody asks for something. Returns what has to be kept until the
    /// end.
    pub fn listen(self, grant: impl Fn(Wish) + Send + 'static) -> io::Result<Running> {
        let listener = self.listener.try_clone()?;
        let word = self.word.clone();
        let answer = move |mut stream: TcpStream| -> io::Result<()> {
            stream.set_read_timeout(Some(TIMEOUT))?;
            let mut asked = vec![0; request(&word, &Wish::Nothing).len()];
            stream.read_exact(&mut asked)?;
            let is_asked = |wish: &Wish| asked == request(&word, wish).as_bytes();
            let wish = if is_asked(&Wish::Mail(String::new())) {
                Wish::Mail(read_link(&mut stream)?)
            } else {
                let all = [Wish::Show, Wish::Nothing, Wish::Quit];
                let Some(wish) = all.into_iter().find(is_asked) else {
                    return Ok(());
                };
                wish
            };
            grant(wish);
            stream.write_all(DONE)
        };
        let serve = move || {
            for stream in listener.incoming() {
                match stream {
                    // One that goes wrong does not matter for the others.
                    Ok(stream) => drop(answer(stream)),
                    Err(_) => thread::sleep(PAUSE),
                }
            }
        };
        thread::Builder::new()
            .name("instance".to_owned())
            .spawn(serve)?;
        Ok(Running(self))
    }
}

/// The application as the only one with its data directory.
pub struct Running(Instance);

impl Running {
    /// Whoever starts from now on waits until this process has ended.
    pub fn leave(&self) {
        let _ = fs::remove_file(&self.0.address_file);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn first(claim: Claim) -> Instance {
        match claim {
            Claim::First(instance) => instance,
            Claim::Running => panic!("another one is running"),
        }
    }

    #[test]
    fn the_second_one_wakes_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let (sender, asked) = mpsc::channel();
        let instance = first(claim(dir.path(), &Wish::Show).unwrap());
        let grant = move |wish| sender.send(wish).unwrap();
        let running = instance.listen(grant).unwrap();

        assert!(matches!(
            claim(dir.path(), &Wish::Show).unwrap(),
            Claim::Running
        ));
        assert_eq!(asked.recv_timeout(TIMEOUT).unwrap(), Wish::Show);
        // One that starts with the computer does not want a window.
        assert!(matches!(
            claim(dir.path(), &Wish::Nothing).unwrap(),
            Claim::Running
        ));
        assert_eq!(asked.recv_timeout(TIMEOUT).unwrap(), Wish::Nothing);

        let link = Wish::Mail(format!(
            "mailto:{}@x.example?subject=\u{4e2d}",
            "a".repeat(60_000)
        ));
        assert!(matches!(claim(dir.path(), &link).unwrap(), Claim::Running));
        assert_eq!(asked.recv_timeout(TIMEOUT).unwrap(), link);

        // Whoever does not know the word gets nothing.
        let port = running.0.listener.local_addr().unwrap().port();
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(&[b'x'; 37]).unwrap();
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        assert!(answer.is_empty() && asked.try_recv().is_err());

        let other = tempfile::tempdir().unwrap();
        first(claim(other.path(), &Wish::Show).unwrap());
    }

    #[test]
    fn one_that_is_ending_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let instance = first(claim(dir.path(), &Wish::Show).unwrap());
        let running = instance.listen(|_| {}).unwrap();
        running.leave();
        let blocked = claim_within(dir.path(), &Wish::Show, Duration::from_millis(300));
        assert_eq!(blocked.err().unwrap().kind(), io::ErrorKind::TimedOut);

        let instance = first(claim(&dir.path().join("a"), &Wish::Show).unwrap());
        // As if the process had been killed: the file with the address is still there.
        thread::scope(|scope| {
            let next = scope.spawn(|| first(claim(&dir.path().join("a"), &Wish::Show).unwrap()));
            thread::sleep(Duration::from_millis(300));
            assert!(!next.is_finished());
            drop(instance);
            next.join().unwrap();
        });
    }

    #[test]
    fn installers_wait_until_it_has_quit() {
        let dir = tempfile::tempdir().unwrap();
        // Asking must not make it look as if there was data.
        assert!(quit(dir.path(), TIMEOUT));
        assert!(quit(&dir.path().join("none"), TIMEOUT));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        let (sender, asked) = mpsc::channel();
        let instance = first(claim(dir.path(), &Wish::Show).unwrap());
        let running = instance.listen(move |wish| sender.send(wish).unwrap());
        let running = running.unwrap();
        // The user keeps it open.
        assert!(!quit(dir.path(), Duration::from_millis(300)));
        assert_eq!(asked.recv_timeout(TIMEOUT).unwrap(), Wish::Quit);
        assert!(asked.try_recv().is_err(), "it was asked more than once");

        thread::scope(|scope| {
            let installer = scope.spawn(|| quit(dir.path(), TIMEOUT));
            assert_eq!(asked.recv_timeout(TIMEOUT).unwrap(), Wish::Quit);
            running.leave();
            drop(running);
            assert!(installer.join().unwrap());
        });
    }
}
