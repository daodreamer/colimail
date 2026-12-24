//! Development builds and the released application share nothing on a computer (DESIGN.md section
//! 9), so that trying something out never damages the mail that somebody works with.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edition {
    Development,
    Release,
}

impl Edition {
    /// Everything that is not certainly the released application is a development build.
    pub fn of_identifier(identifier: &str) -> Self {
        if identifier == Self::Release.identifier() {
            Self::Release
        } else {
            Self::Development
        }
    }

    /// The identifier of the application, as in the configuration of Tauri. The usual data directory
    /// is named after it, so changing it would lose the data.
    pub fn identifier(self) -> &'static str {
        match self {
            Self::Development => "com.jiong.colimail.v2dev",
            Self::Release => "com.colimail.desktop",
        }
    }

    /// Under which name the secrets are in the keyring. v1 uses `com.colimail.app`,
    /// `com.colimail.app.auth` and `com.colimail.app.wallet`.
    pub fn keyring_service(self) -> &'static str {
        match self {
            Self::Development => "com.colimail.v2dev",
            Self::Release => "com.colimail.desktop",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editions_share_nothing_with_each_other_or_with_v1() {
        let (development, release) = (Edition::Development, Edition::Release);
        for edition in [development, release] {
            assert_eq!(Edition::of_identifier(edition.identifier()), edition);
            assert_ne!(edition.identifier(), "com.jiong.colimail");
            for service in ["app", "app.auth", "app.wallet"] {
                assert_ne!(edition.keyring_service(), format!("com.colimail.{service}"));
            }
        }
        assert_ne!(development.identifier(), release.identifier());
        assert_ne!(development.keyring_service(), release.keyring_service());
        assert_eq!(Edition::of_identifier("com.example"), development);
    }
}
