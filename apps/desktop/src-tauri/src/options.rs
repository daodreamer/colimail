//! How the application is started. All of this can be left out.
//!
//! - `--background`: only shows the icon in the tray, for starting with the computer.
//! - `--data-dir <path>`: where the data is, as the environment variable `COLIMAIL_DATA_DIR`, which
//!   programs that start with the computer do not get.
//! - `--quit`: only asks the application that is running to quit, and waits for that. For installers.
//! - `--mail <link>`: writes to the address in a link of the kind `mailto:`. It is the last one that
//!   counts, see [`MAIL`].
//! - `--version`: only says which version this is, and who has made it.
//! - `--uninstall`: like `--quit`, and removes what the application has told the system about itself. The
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
const VERSION: &str = "--version";
/// The rest is ignored: a web page has written the link, and could add other arguments to it.
const MAIL: &str = "--mail";
/// Longer links are ignored.
const MAX_LINK: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub background: bool,
    /// `None` for the usual directory.
    pub data_dir: Option<PathBuf>,
    pub errand: Option<Errand>,
    /// A link of the kind `mailto:`.
    pub mail: Option<String>,
}

/// Something to do instead of starting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errand {
    Quit,
    Uninstall,
    Version,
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
            } else if argument == VERSION {
                options.errand = Some(Errand::Version);
            } else if argument == MAIL {
                let link = arguments.next().and_then(|link| link.into_string().ok());
                options.mail = link.filter(|link| is_mail_link(link));
                break;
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

fn is_mail_link(link: &str) -> bool {
    const SCHEME: &str = "mailto:";
    let start = link.get(..SCHEME.len());
    link.len() <= MAX_LINK && start.is_some_and(|start| start.eq_ignore_ascii_case(SCHEME))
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
        assert_eq!(parse(&["--version"]).errand, Some(Errand::Version));

        let dir = env::temp_dir().join("a b");
        let started = Options {
            background: false,
            data_dir: Some(dir.clone()),
            errand: None,
            mail: None,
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

    #[test]
    fn a_link_cannot_bring_other_arguments() {
        let parse = |arguments: &[&str]| Options::parse(arguments.iter().map(OsString::from));
        let link = "MailTo:a@x.example?subject=b c";
        let found = parse(&[
            "--data-dir",
            "d",
            "--mail",
            link,
            "--uninstall",
            "--data-dir",
            "e",
        ]);
        assert_eq!(found.mail.as_deref(), Some(link));
        assert_eq!((found.errand, found.data_dir), (None, Some("d".into())));
        let long = format!("mailto:{}", "a".repeat(MAX_LINK));
        for other in [
            "",
            "--uninstall",
            "https://x.example",
            "mailto",
            "\u{e9}ailto:",
            &long,
        ] {
            assert_eq!(parse(&["--mail", other, "--quit"]), Options::default());
        }
        // The menu of the desktop starts it like this.
        assert_eq!(parse(&["--mail"]), Options::default());
        assert_eq!(
            parse(&[link]),
            Options::default(),
            "only where it is expected"
        );
    }

    /// Otherwise a web page could write arguments.
    #[test]
    fn installers_mark_the_link() {
        let windows = [
            (
                include_str!("../installer/hooks.nsh"),
                "\\${MAINBINARYNAME}.exe\" --mail \"%1\"'",
            ),
            (
                include_str!("../installer/cleanup.wxs"),
                "colimail.exe&quot; --mail &quot;%1&quot;\"",
            ),
        ];
        for (installer, command) in windows {
            assert_eq!(installer.matches("%1").count(), 1);
            assert!(installer.contains(command));
        }
        let desktop = include_str!("../installer/colimail.desktop");
        assert!(desktop.contains("Exec={{exec}} --mail %u\n") || desktop.contains("--mail %u\r\n"));
    }
}
