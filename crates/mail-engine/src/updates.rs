//! What the interface knows about new versions of the application. Finding and installing them is
//! up to the application itself (DESIGN.md section 12).

use serde::Serialize;
use ts_rs::TS;

/// Versions are like `2.1.0`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdateState {
    /// This build does not update itself, like all development builds.
    #[default]
    Unsupported,
    /// Nobody has looked yet.
    Unknown,
    Checking,
    /// There is no newer version.
    Current,
    /// Nothing happens until the user wants it.
    Available {
        version: String,
    },
    Downloading {
        version: String,
        /// In percent, if the server has said how large it is.
        progress: Option<u8>,
    },
    /// Installing it ends the application.
    Ready {
        version: String,
    },
    /// The application is about to end.
    Installing {
        version: String,
    },
    Failed {
        step: UpdateStep,
        /// The same kind of code as that of other errors.
        code: String,
        /// Unknown if looking for one has failed.
        version: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStep {
    Check,
    Download,
    Install,
}
