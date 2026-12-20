/// What a caller should do about an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// Trying again later can succeed without the user doing anything.
    Retry,
    /// The user has to log in again. Retrying does not help and can get the account locked.
    LoginRequired,
    /// Neither retrying nor logging in again helps.
    Permanent,
}
