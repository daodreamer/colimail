//! Only one application at a time uses a data directory. When it is started again, the one that is
//! running shows its window. Applications with different directories do not know each other.
//!
//! The lock ends with the process, however that happens. Whoever has it listens on a port of this
//! computer and writes that into a file next to the data, with a random word that others cannot
//! know. The only thing to ask for is the window.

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

/// The right to use the data directory. It ends with the process.
pub struct Instance {
    listener: TcpListener,
    word: String,
    address_file: PathBuf,
    _lock: File,
}

pub enum Claim {
    First(Instance),
    /// Another one is running and has been told.
    Running,
}

/// Becomes the only one with this directory, or tells the one that is running to show its window
/// if `show` is set. If that one is just ending, this waits for it.
pub fn claim(data_dir: &Path, show: bool) -> io::Result<Claim> {
    claim_within(data_dir, show, PATIENCE)
}

fn claim_within(data_dir: &Path, show: bool, patience: Duration) -> io::Result<Claim> {
    fs::create_dir_all(data_dir)?;
    let lock = File::create(data_dir.join(LOCK_FILE))?;
    let address_file = data_dir.join(ADDRESS_FILE);
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
        if tell(&address_file, show).is_ok() {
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

/// The two things to ask for have the same length.
fn request(word: &str, show: bool) -> String {
    format!("{word} {}", if show { "show" } else { "none" })
}

fn tell(address_file: &Path, show: bool) -> io::Result<()> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let address = fs::read_to_string(address_file)?;
    let (port, word) = address.split_once(' ').ok_or_else(invalid)?;
    let port = port.parse().map_err(|_| invalid())?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.write_all(request(word, show).as_bytes())?;
    let mut answer = [0; DONE.len()];
    stream.read_exact(&mut answer)?;
    if answer == DONE {
        Ok(())
    } else {
        Err(invalid())
    }
}

impl Instance {
    /// Calls `show` whenever the application is started again. Returns what has to be kept until
    /// the end.
    pub fn listen(self, show: impl Fn() + Send + 'static) -> io::Result<Running> {
        let listener = self.listener.try_clone()?;
        let word = self.word.clone();
        let answer = move |mut stream: TcpStream| -> io::Result<()> {
            stream.set_read_timeout(Some(TIMEOUT))?;
            let wanted = request(&word, true);
            let mut asked = vec![0; wanted.len()];
            stream.read_exact(&mut asked)?;
            if asked == wanted.as_bytes() {
                show();
            } else if asked != request(&word, false).as_bytes() {
                return Ok(());
            }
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
        let (sender, shown) = mpsc::channel();
        let instance = first(claim(dir.path(), true).unwrap());
        let show = move || sender.send(()).unwrap();
        let running = instance.listen(show).unwrap();

        assert!(matches!(claim(dir.path(), true).unwrap(), Claim::Running));
        shown.recv_timeout(TIMEOUT).unwrap();
        // One that starts with the computer does not want a window.
        assert!(matches!(claim(dir.path(), false).unwrap(), Claim::Running));
        assert!(shown.try_recv().is_err());

        // Whoever does not know the word gets nothing.
        let port = running.0.listener.local_addr().unwrap().port();
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(&[b'x'; 37]).unwrap();
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        assert!(answer.is_empty() && shown.try_recv().is_err());

        let other = tempfile::tempdir().unwrap();
        first(claim(other.path(), true).unwrap());
    }

    #[test]
    fn one_that_is_ending_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let instance = first(claim(dir.path(), true).unwrap());
        let running = instance.listen(|| {}).unwrap();
        running.leave();
        let blocked = claim_within(dir.path(), true, Duration::from_millis(300));
        assert_eq!(blocked.err().unwrap().kind(), io::ErrorKind::TimedOut);

        let instance = first(claim(&dir.path().join("a"), true).unwrap());
        // As if the process had been killed: the file with the address is still there.
        thread::scope(|scope| {
            let next = scope.spawn(|| first(claim(&dir.path().join("a"), true).unwrap()));
            thread::sleep(Duration::from_millis(300));
            assert!(!next.is_finished());
            drop(instance);
            next.join().unwrap();
        });
    }
}
