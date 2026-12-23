//! How the application is started. All of this can be left out.
//!
//! - `--background`: only shows the icon in the tray, for starting with the computer.
//! - `--data-dir <path>`: where the data is, as the environment variable `COLIMAIL_DATA_DIR`, which
//!   programs that start with the computer do not get.
//! - `--quit`: only asks the application that is running to quit, and waits for that. For installers.
//! - `--uninstall`: the same, and removes what the application has told the system about itself. The
//!   mail stays. For uninstallers.

use std::{
    env,
    ffi::OsString,
    path::{self, PathBuf},
};

use mail_engine::Error;

const BACKGROUND: &str = "--background";
const DATA_DIR: &str = "--data-dir";
const QUIT: &str = "--quit";
const UNINSTALL: &str = "--uninstall";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub background: bool,
    /// `None` for the usual directory.
    pub data_dir: Option<PathBuf>,
    pub errand: Option<Errand>,
}

/// Something to do instead of starting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errand {
    Quit,
    Uninstall,
}

impl Options {
    pub fn read() -> Self {
        let mut options = Self::parse(env::args_os().skip(1));
        if options.data_dir.is_none() {
            options.data_dir = env::var_os("COLIMAIL_DATA_DIR").map(PathBuf::from);
        }
        options
    }

    /// Ignores what it does not know, because systems add things of their own.
    fn parse(mut arguments: impl Iterator<Item = OsString>) -> Self {
        let mut options = Self::default();
        while let Some(argument) = arguments.next() {
            if argument == BACKGROUND {
                options.background = true;
            } else if argument == DATA_DIR {
                options.data_dir = arguments.next().map(PathBuf::from);
            } else if argument == QUIT {
                options.errand = Some(Errand::Quit);
            } else if argument == UNINSTALL {
                options.errand = Some(Errand::Uninstall);
            }
        }
        options
    }

    /// The arguments for starting the application again with the same data, and with a window.
    pub fn for_restart(&self) -> Vec<OsString> {
        let dir = self.data_dir.iter();
        dir.flat_map(|dir| [DATA_DIR.into(), dir.into()]).collect()
    }

    /// The arguments with which the system should start the application, with the same data.
    pub fn for_autostart(&self) -> mail_engine::Result<Vec<String>> {
        let mut arguments = vec![BACKGROUND.to_owned()];
        if let Some(dir) = &self.data_dir {
            let dir = path::absolute(dir).map_err(Error::Autostart)?;
            let dir = dir.into_os_string().into_string().map_err(|_| {
                let message = "the path of the data is not Unicode";
                Error::Autostart(std::io::Error::other(message))
            })?;
            arguments.extend([DATA_DIR.to_owned(), dir]);
        }
        Ok(arguments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_with_the_computer_uses_the_same_data() {
        let parse = |arguments: &[&str]| Options::parse(arguments.iter().map(OsString::from));
        assert_eq!(parse(&["-psn_0_1", "x"]), Options::default());
        assert_eq!(parse(&["--data-dir"]), Options::default());
        assert_eq!(parse(&["--quit"]).errand, Some(Errand::Quit));
        assert_eq!(parse(&["--uninstall"]).errand, Some(Errand::Uninstall));

        let dir = env::temp_dir().join("a b");
        let started = Options {
            background: false,
            data_dir: Some(dir.clone()),
            errand: None,
        };
        let again = Options::parse(started.for_restart().into_iter());
        assert_eq!(again, started);
        assert!(Options::default().for_restart().is_empty());
        let arguments = started.for_autostart().unwrap();
        let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
        let again = parse(&arguments);
        assert_eq!((again.background, again.data_dir), (true, Some(dir)));
        assert_eq!(Options::default().for_autostart().unwrap(), [BACKGROUND]);
    }
}
