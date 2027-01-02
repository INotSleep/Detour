//! Detour core.
//!
//! Everything that is not UI lives here: the domain model, the encrypted
//! vault, SSH keys and SSH sessions (team sync comes later). This crate must
//! never depend on Tauri or any other UI toolkit, so the frontend can be
//! replaced without touching it.

mod algorithms;
pub mod agent;
pub mod bundle;
pub mod drive;
pub mod export;
pub mod foreign;
pub mod github;
pub mod groups;
pub mod identity;
pub mod import;
pub mod keys;
pub mod localfs;
pub mod logfile;
pub mod login;
pub mod mcp_clients;
pub mod merge;
pub mod model;
pub mod os;
pub mod personal;
pub mod proxy;
pub mod sftp;
pub mod ssh;
pub mod store;
pub mod sync;
pub mod team;
pub mod tokens;
pub mod tunnel;
pub mod untrusted;
pub mod valid;

use serde::Serialize;

/// Version of the core crate, shown in the UI's About section.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Which secret a login is missing or got wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretKind {
    Password,
    Passphrase,
}

/// Errors are part of the UI contract: they serialize as `{ "kind": ..., ...fields }`
/// so a frontend can react to each case (prompt for a secret, confirm a host key, ...).
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Error {
    /// A cloud drive refused or failed (`provider`: onedrive, gdrive, dropbox).
    #[error("{provider}: {message}")]
    Drive { provider: String, message: String },
    /// Signing in to the drive is needed (never signed in here, or the sign-in ran out).
    #[error("sign in to {provider}")]
    DriveSignIn {
        provider: String,
        /// The account to sign in with, when the vault is reached with a particular one.
        #[serde(skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    /// The drive's account has no access to the folder.
    #[error("{provider}: no access to the folder")]
    DriveNoAccess { provider: String },
    #[error("vault is locked")]
    Locked,
    #[error("vault is already set up")]
    AlreadyInitialized,
    #[error("vault is not set up yet")]
    NotInitialized,
    #[error("wrong master password")]
    WrongMasterPassword,
    #[error("{what} not found")]
    NotFound { what: String },
    #[error("invalid key: {reason}")]
    InvalidKey { reason: String },
    #[error("this key is protected with a passphrase")]
    PassphraseRequired,
    #[error("wrong key passphrase")]
    WrongPassphrase,
    /// Not an OpenSSH user certificate (`ssh-keygen -s`), or one that can't be read.
    #[error("not an OpenSSH user certificate")]
    InvalidCertificate,
    /// A certificate of another key than the one it was given for.
    #[error("the certificate is for another key")]
    CertificateMismatch,
    #[error("{prompt}")]
    NeedSecret { secret: SecretKind, prompt: String },
    #[error("authentication failed")]
    AuthFailed { secret: Option<SecretKind> },
    /// The server asks for something more (a code, see `login`) and there is no one to answer it here.
    #[error("the server asks for more: {prompt}")]
    LoginStep { prompt: String },
    /// ssh-agent has the key and didn't sign with it: its security key isn't plugged in or wasn't
    /// touched, or the person declined. `key` is the agent's name for it.
    #[error("ssh-agent didn't sign with {key}")]
    AgentRefused {
        key: String,
        /// It is on a security key (FIDO).
        security: bool,
    },
    /// The server didn't take the key, and the key's certificate isn't valid now (it ran out, or
    /// its time hasn't come), so it wasn't offered: that is likely what is missing.
    #[error("the certificate {name} isn't valid now")]
    CertificateNotValid { name: String },
    /// A step after the first one (a code, an approval) was not accepted.
    #[error("the server didn't accept the login")]
    LoginRefused,
    /// The server hung up before the login was finished (its time for it ran out).
    #[error("the server closed the connection before the login was finished")]
    LoginClosed,
    /// `via`: the id of the host a connection goes through, when it is that host's key.
    #[error("unknown host key {fingerprint}")]
    HostKeyUnknown {
        fingerprint: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        via: Option<String>,
    },
    #[error("host key changed: expected {expected}, got {actual}")]
    HostKeyChanged {
        expected: String,
        actual: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        via: Option<String>,
    },
    /// The server and Detour have no key exchange, host key, cipher or MAC in common (`offered`:
    /// what the server has of it). `old`: it has old ones, which the person may allow for the
    /// host (`Host::old_algorithms`). `via`: the id of the host on the way, when it is that one.
    #[error("no encryption in common with the server, it has: {offered}")]
    NoCommonAlgorithms {
        offered: String,
        old: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        via: Option<String>,
    },
    /// The host a connection goes through needs a password or passphrase saved for it.
    #[error("the jump host needs a saved login")]
    JumpNeedsLogin { via: String },
    /// A SOCKS5 or HTTP proxy failed: `unreachable`, `auth`, `refused` (could not reach the host) or `protocol`.
    #[error("proxy: {reason}")]
    Proxy { reason: String },
    /// Jump hosts that lead back to themselves, or too many of them.
    #[error("jump hosts loop or nest too deep")]
    JumpLoop,
    #[error("{endpoint} is not responding")]
    Unreachable { endpoint: String },
    #[error("no ssh-agent is running")]
    AgentUnavailable,
    #[error("{message}")]
    Connect { message: String },
    #[error("invalid {reason}")]
    InvalidId { reason: String },
    #[error("not allowed")]
    Forbidden,
    #[error("this folder has no team vault")]
    NotATeamVault,
    /// The folder or repository holds no synced personal vault.
    #[error("this folder has no synced personal vault")]
    NotASyncVault,
    /// A device pairing code that matches nothing in the vault.
    #[error("wrong pairing code")]
    InvalidCode,
    #[error("the pairing code has expired")]
    CodeExpired,
    /// A Detour file (see `bundle`) that its password doesn't open.
    #[error("wrong password for this file")]
    WrongFilePassword,
    #[error("this is not a Detour file")]
    NotADetourFile,
    /// A list to import from has no column with host addresses.
    #[error("no column with host addresses")]
    NoAddressColumn,
    /// The key this device logs in to a repository with (sync or a team's): not to be deleted.
    #[error("this key logs in to a repository")]
    KeyInUse,
    /// The key set for a repository is gone from this device.
    #[error("the repository's key is gone")]
    RepoKeyMissing,
    /// A Detour file written by a newer version.
    #[error("this file is from a newer Detour")]
    NewerFile,
    /// This device's identity is in use by teams, so it can't take another person's.
    #[error("leave your teams on this device first")]
    SyncHasTeams,
    /// Joining a synced vault as another identity would add this device's own hosts, keys and
    /// the rest to it: done only when the person chose to (`merge`).
    #[error("this device has its own data, to add to the synced vault or not")]
    SyncHasRecords,
    /// The synced vault shows less than this device had read, or entries that don't check
    /// out: nothing is taken from it or written to it until the person decides.
    #[error("the synced vault is damaged or was rolled back; syncing is paused")]
    SyncDamaged,
    /// Another device deleted many records at once: they are deleted here only once the
    /// person agrees (`count` of them).
    #[error("{count} records were deleted on another device")]
    SyncDeletes { count: usize },
    #[error("the folder is not empty")]
    FolderNotEmpty,
    /// Turning sync on where a synced personal vault already is: this device joins it instead.
    #[error("a synced vault is already there")]
    SyncExists,
    #[error("{path} is not available")]
    Unavailable { path: String },
    /// The folder for a new vault is there (or could be made), but the system doesn't let Detour
    /// write to it: no permission, or a program guarding the folder (an antivirus, Windows'
    /// controlled folder access), which answers "file not found" as often as "access denied".
    /// `program`: what to allow there, on Windows.
    #[error("can't write to {path}: {message}")]
    CantWrite {
        path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        program: Option<String>,
        message: String,
    },
    #[error("the team vault's creator key changed")]
    RootChanged,
    #[error("already a member")]
    AlreadyMember,
    /// The server refused or failed a file operation.
    #[error("sftp: {message}")]
    Sftp { message: String },
    /// The user cancelled it.
    #[error("cancelled")]
    Cancelled,
    /// A local port for a tunnel is taken by another program.
    #[error("port {port} is in use")]
    PortBusy { port: u16 },
    /// The server does not let us listen on its port (`ssh -R`).
    #[error("server refused to forward port {port}")]
    ForwardRefused { port: u16 },
    /// A host's or a proxy's field holds what it may not (see `valid`): `field` names which.
    #[error("invalid {field}")]
    InvalidField { field: String },
    /// The Git repository or its server said no, or sent something unusable.
    #[error("git: {message}")]
    Git { message: String },
    #[error("{message}")]
    Io { message: String },
    #[error("{message}")]
    Internal { message: String },
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io { message: e.to_string() }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Internal { message: format!("vault data: {e}") }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Opens what a passphrase sealed, on any of this person's devices. age caps the scrypt work
/// factor it accepts by timing this device right now, which turns down a file sealed on a
/// faster device, or at a moment this one was less busy (a pairing code made on a desktop and
/// typed on a phone, a vault unlocked under load). The cap is fixed instead: 2^22, as far as
/// age advises.
pub(crate) fn scrypt_identity(secret: &str) -> age::scrypt::Identity {
    scrypt_identity_up_to(secret, 22)
}

/// The same for what someone else sealed (a Detour file sent to this person, a pairing offer
/// in a shared folder): 2^22 asks for 4 GB of memory, which a file from elsewhere is not given.
/// 2^20 (1 GB) is above what age picks on any device, so no file Detour made is turned away.
pub(crate) fn shared_scrypt_identity(secret: &str) -> age::scrypt::Identity {
    scrypt_identity_up_to(secret, 20)
}

fn scrypt_identity_up_to(secret: &str, max_log_n: u8) -> age::scrypt::Identity {
    let mut id = age::scrypt::Identity::new(age::secrecy::SecretString::from(secret.to_owned()));
    id.set_max_work_factor(max_log_n);
    id
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Is `s` an id as `new_id` makes them (32 lowercase hex digits)? Ids read from elsewhere
/// (a team's `vault.json`) name folders and files here, so nothing else is taken for one.
pub fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
