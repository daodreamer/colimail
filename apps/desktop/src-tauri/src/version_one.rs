//! Removes what version 1 has left on the computer, once version 2 works there (DESIGN.md section
//! 9). Only the released application does this, and only with its usual data: whoever starts it with
//! other data is trying something out.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use mail_engine::{
    Error,
    edition::Edition,
    version_one::{
        Directories, Leftovers, OldDrafts, OldDraftsView, OldSecrets, SecretError, System,
        SystemSecrets,
    },
};
use tauri::{AppHandle, Emitter, Manager, State};
use tracing::{info, warn};

use crate::{Answer, blocking, options::Options};

/// Tells the main window that there is a question.
const EVENT: &str = "old-drafts";
/// Development builds take what is in this directory for the home of somebody who has used version
/// 1. The release does not know it.
const TRIAL: &str = "COLIMAIL_TRIAL_VERSION_1";

pub struct Old {
    /// `None` if this must not touch anything.
    leftovers: Option<Arc<Leftovers>>,
    /// What the user has to decide.
    drafts: Mutex<Option<OldDrafts>>,
    /// Whether this is about the user of this computer.
    is_real: bool,
}

/// Where to look, and whether that is real.
#[derive(Debug, PartialEq, Eq)]
enum Scope {
    Nothing,
    Trial(PathBuf),
    Computer,
}

fn scope(edition: Edition, has_other_data: bool, trial: Option<PathBuf>) -> Scope {
    match (edition, trial) {
        (Edition::Release, _) if !has_other_data => Scope::Computer,
        (Edition::Development, Some(home)) if home.is_absolute() => Scope::Trial(home),
        _ => Scope::Nothing,
    }
}

/// A trial has no secrets.
struct NoSecrets;

impl OldSecrets for NoSecrets {
    fn remove(&self, _: &str, _: &str) -> Result<bool, SecretError> {
        Ok(false)
    }
}

impl Old {
    pub fn new(edition: Edition, options: &Options) -> Self {
        let trial = std::env::var_os(TRIAL).map(PathBuf::from);
        let scope = scope(edition, options.data_dir.is_some(), trial);
        let leftovers = match &scope {
            Scope::Nothing => None,
            Scope::Trial(home) => {
                let directories = Directories {
                    home: home.clone(),
                    data: home.join("data"),
                    local_data: home.join("local"),
                };
                Some((directories, Box::new(NoSecrets) as Box<dyn OldSecrets>))
            }
            Scope::Computer => computer().map(|directories| {
                let secrets: Box<dyn OldSecrets> = Box::new(SystemSecrets);
                (directories, secrets)
            }),
        };
        let leftovers = leftovers.map(|(directories, secrets)| {
            Arc::new(Leftovers::new(System::CURRENT, &directories, secrets))
        });
        Self {
            leftovers,
            drafts: Mutex::default(),
            is_real: scope == Scope::Computer,
        }
    }

    fn set(&self, drafts: Option<OldDrafts>) {
        *self.drafts.lock().unwrap_or_else(PoisonError::into_inner) = drafts;
    }

    fn get(&self) -> Option<OldDrafts> {
        let drafts = self.drafts.lock().unwrap_or_else(PoisonError::into_inner);
        drafts.clone()
    }
}

/// The same directories as version 1 used.
fn computer() -> Option<Directories> {
    Some(Directories {
        home: dirs::home_dir()?,
        data: dirs::data_dir()?,
        local_data: dirs::data_local_dir()?,
    })
}

/// Starts to clean up. Call this when the data is open, because only then version 2 works here.
pub fn start(app: &AppHandle) {
    let old = app.state::<Old>();
    let Some(leftovers) = old.leftovers.clone() else {
        return;
    };
    let is_real = old.is_real;
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(windows)]
        if is_real {
            windows::forget_links(windows::LINKS);
            crate::notifications::forget_shown("com.jiong.colimail");
        }
        let cleaned = leftovers.clean();
        if let Some(problem) = &cleaned.problem {
            warn!(error = %problem, "something of version 1 is still there");
        }
        if let Some(drafts) = cleaned.drafts {
            info!(count = drafts.count, "version 1 has left drafts");
            app.state::<Old>().set(Some(drafts));
            // The window also asks by itself when it opens.
            let _ = app.emit(EVENT, ());
        }
    });
    #[cfg(not(windows))]
    let _ = is_real;
}

/// Whether the main window should ask about old drafts.
#[tauri::command]
pub fn query_old_drafts(old: State<'_, Old>) -> Option<OldDraftsView> {
    old.get().map(OldDraftsView::from)
}

/// Deletes the drafts of version 1, or keeps the file for good. It is not asked again then.
#[tauri::command]
pub async fn action_decide_old_drafts(old: State<'_, Old>, keep: bool) -> Answer<()> {
    if let (Some(leftovers), Some(_)) = (old.leftovers.clone(), old.get()) {
        let decide = move || leftovers.decide(keep).map_err(Error::from);
        blocking(decide).await?;
        info!(keep, "the user has decided about the drafts of version 1");
        old.set(None);
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use windows_registry::CURRENT_USER;

    /// Where version 1 has told Windows that it opens links that start with `colimail://`.
    pub const LINKS: &str = r"Software\Classes\colimail";

    /// Deletes the key if it is the one of version 1.
    pub fn forget_links(path: &str) {
        let owner = CURRENT_USER.open(path).and_then(|key| key.get_string(""));
        if owner.is_ok_and(|owner| owner.starts_with("URL:com.jiong.colimail")) {
            let _ = CURRENT_USER.remove_tree(path);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_the_key_of_version_one_is_deleted() {
            let base = format!(r"Software\Colimail v2 Test {}", std::process::id());
            let put = |name: &str, owner: &str| {
                let path = format!(r"{base}\{name}");
                let key = CURRENT_USER.create(&path).unwrap();
                key.set_string("", owner).unwrap();
                key.set_string("URL Protocol", "").unwrap();
                let command = key.create(r"shell\open\command").unwrap();
                command.set_string("", "\"colimail.exe\" \"%1\"").unwrap();
                path
            };
            let old = put("old", "URL:com.jiong.colimail protocol");
            let other = put("other", "URL:Another program");
            for path in [&old, &other, &format!(r"{base}\missing")] {
                forget_links(path);
            }
            assert!(CURRENT_USER.open(old).is_err());
            assert!(CURRENT_USER.open(other).is_ok());
            CURRENT_USER.remove_tree(&base).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_release_with_its_usual_data_touches_the_computer() {
        let trial = std::env::temp_dir().join("trial");
        let (release, development) = (Edition::Release, Edition::Development);
        assert_eq!(scope(release, false, None), Scope::Computer);
        assert_eq!(scope(release, false, Some(trial.clone())), Scope::Computer);
        assert_eq!(scope(release, true, None), Scope::Nothing);
        assert_eq!(scope(release, true, Some(trial.clone())), Scope::Nothing);
        for has_other_data in [true, false] {
            assert_eq!(scope(development, has_other_data, None), Scope::Nothing);
            let trial = Some(trial.clone());
            let expected = Scope::Trial(trial.clone().unwrap());
            assert_eq!(scope(development, has_other_data, trial), expected);
        }
        assert_eq!(scope(development, false, Some("".into())), Scope::Nothing);
        assert_eq!(scope(development, false, Some("a".into())), Scope::Nothing);
    }
}
