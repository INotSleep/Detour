//! Files on a host over SFTP: listing, transfers with progress and
//! cancelling, and the usual operations. A file browser shares its host's
//! kept SSH connection, on a channel of its own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use futures::{StreamExt, TryStreamExt, stream};
use tokio::sync::watch;

use crate::ssh::{self, ConnectRequest, Session};
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    File,
    Dir,
    Link,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
    /// Unix ms.
    pub modified: Option<i64>,
    /// Unix mode bits (`0o755`), when the server says.
    pub permissions: Option<u32>,
}

struct Open {
    sftp: SftpSession,
    _session: Session,
}

/// Open file browsers by id, and transfers that can be cancelled.
#[derive(Default, Clone)]
pub struct Files {
    open: Arc<Mutex<HashMap<String, Arc<Open>>>>,
    transfers: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
}

/// Turns an SFTP error about `path` into ours.
fn err(e: SftpError, path: &str) -> Error {
    match &e {
        SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile => Error::NotFound { what: path.to_string() },
        SftpError::Status(s) if s.status_code == StatusCode::PermissionDenied => Error::Forbidden,
        SftpError::Status(s) => Error::Sftp { message: if s.error_message.is_empty() { s.status_code.to_string() } else { s.error_message.clone() } },
        SftpError::Timeout => Error::Sftp { message: "the server did not answer in time".into() },
        other => Error::Sftp { message: other.to_string() },
    }
}

/// A name from the server as a file or folder name here. Anything else than one plain name
/// (a path, a drive, a device, a name this system would change) is refused, naming it.
fn local_name(name: &str) -> Result<&str> {
    if crate::untrusted::plain_file_name(name) { Ok(name) } else { Err(Error::Sftp { message: format!("{name:?}: this name can't be a file on this computer") }) }
}

/// `dir` joined with `name` in the server's syntax.
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

/// Calls `report(done, total)` at most every 100 ms, and always at the end. Files copied at
/// the same time add to one count.
struct Progress<F: Fn(u64, u64)> {
    report: F,
    total: u64,
    /// Bytes done, and when they were last reported.
    state: Mutex<(u64, Instant)>,
}

impl<F: Fn(u64, u64)> Progress<F> {
    fn new(total: u64, report: F) -> Self {
        report(0, total);
        Self { report, total, state: Mutex::new((0, Instant::now())) }
    }
    fn add(&self, n: usize) {
        let mut s = self.state.lock().unwrap();
        s.0 += n as u64;
        if s.1.elapsed() >= Duration::from_millis(100) {
            s.1 = Instant::now();
            (self.report)(s.0, self.total.max(s.0));
        }
    }
    fn finish(&self) {
        let done = self.state.lock().unwrap().0;
        (self.report)(done, self.total.max(done));
    }
}

/// How many of a folder's files are copied at once when the caller doesn't say.
pub const AT_ONCE: usize = 4;

const CHUNK: usize = 256 * 1024;

impl Files {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, id: &str) -> Result<Arc<Open>> {
        self.open.lock().unwrap().get(id).cloned().ok_or_else(|| Error::NotFound { what: "file browser".into() })
    }

    /// Opens a file browser on the host `req` logs in to. Returns its id, the
    /// home directory, and a server key to pin if it was new.
    pub async fn open(&self, req: &ConnectRequest) -> Result<(String, String, ssh::NewKeys)> {
        let (mut session, mut known) = ssh::session(req).await?;
        let stream = match session.subsystem("sftp").await {
            Ok(s) => s,
            // A kept connection the server closed in the meantime.
            Err(_) if known.is_empty() => {
                ssh::forget_pooled(req);
                (session, known) = ssh::session(req).await?;
                session.subsystem("sftp").await?
            }
            Err(e) => return Err(e),
        };
        let sftp = SftpSession::new(stream).await.map_err(|e| match e {
            SftpError::IO(_) | SftpError::UnexpectedPacket => Error::Sftp { message: "the server has no SFTP".into() },
            other => err(other, ""),
        })?;
        sftp.set_timeout(30);
        let home = sftp.canonicalize(".").await.map_err(|e| err(e, "."))?;
        let id = crate::new_id();
        self.open.lock().unwrap().insert(id.clone(), Arc::new(Open { sftp, _session: session }));
        Ok((id, home, known))
    }

    pub fn close(&self, id: &str) {
        self.open.lock().unwrap().remove(id);
    }

    /// Closes every browser and cancels every transfer (when the vault locks).
    pub fn close_all(&self) {
        self.open.lock().unwrap().clear();
        for (_, t) in self.transfers.lock().unwrap().drain() {
            let _ = t.send(true);
        }
    }

    /// A directory's entries: folders first, then by name; without `.` and `..`.
    pub async fn list(&self, id: &str, path: &str) -> Result<Vec<FileEntry>> {
        let o = self.get(id)?;
        let dir = o.sftp.read_dir(path).await.map_err(|e| err(e, path))?;
        let mut out: Vec<FileEntry> = dir
            .filter(|e| e.file_name() != "." && e.file_name() != "..")
            .map(|e| {
                let m = e.metadata();
                let kind = if m.is_symlink() { FileKind::Link } else if m.is_dir() { FileKind::Dir } else { FileKind::File };
                FileEntry {
                    name: e.file_name(),
                    kind,
                    size: m.size.unwrap_or(0),
                    modified: m.mtime.map(|t| t as i64 * 1000),
                    permissions: m.permissions.map(|p| p & 0o7777),
                }
            })
            .collect();
        out.sort_by_key(|a| (a.kind != FileKind::Dir, a.name.to_lowercase()));
        Ok(out)
    }

    /// The absolute form of a path (`..`, `~`-less), e.g. to go up.
    pub async fn resolve(&self, id: &str, path: &str) -> Result<String> {
        let o = self.get(id)?;
        o.sftp.canonicalize(path).await.map_err(|e| err(e, path))
    }

    pub async fn mkdir(&self, id: &str, path: &str) -> Result<()> {
        self.get(id)?.sftp.create_dir(path).await.map_err(|e| err(e, path))
    }

    pub async fn rename(&self, id: &str, from: &str, to: &str) -> Result<()> {
        let o = self.get(id)?;
        if o.sftp.try_exists(to).await.unwrap_or(false) {
            return Err(Error::Sftp { message: format!("{to} already exists") });
        }
        o.sftp.rename(from, to).await.map_err(|e| err(e, from))
    }

    /// Removes a file, or a folder with everything in it, reporting how many of
    /// its files and folders are gone. A cancelled removal stops where it is.
    pub async fn remove(&self, id: &str, path: &str, transfer: &str, report: impl Fn(u64, u64)) -> Result<()> {
        let o = self.get(id)?;
        let cancelled = self.begin(transfer);
        let result = remove_tree(&o.sftp, path, Some(&cancelled), report).await;
        self.end(transfer);
        result
    }

    /// Sets Unix permission bits (`0o755`).
    pub async fn chmod(&self, id: &str, path: &str, mode: u32) -> Result<()> {
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(mode & 0o7777);
        self.get(id)?.sftp.set_metadata(path, attrs).await.map_err(|e| err(e, path))
    }

    fn begin(&self, transfer: &str) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        self.transfers.lock().unwrap().insert(transfer.to_string(), tx);
        rx
    }

    fn end(&self, transfer: &str) {
        self.transfers.lock().unwrap().remove(transfer);
    }

    pub fn cancel(&self, transfer: &str) {
        if let Some(t) = self.transfers.lock().unwrap().remove(transfer) {
            let _ = t.send(true);
        }
    }

    /// Copies a remote file to `local`, written beside it first so a failed or
    /// cancelled download never leaves half a file under the real name.
    pub async fn download(&self, id: &str, remote: &str, local: &Path, transfer: &str, report: impl Fn(u64, u64)) -> Result<()> {
        let o = self.get(id)?;
        let cancelled = self.begin(transfer);
        let part = part_path(local);
        let mut made = false;
        let result = async {
            let total = o.sftp.metadata(remote).await.map_err(|e| err(e, remote))?.size.unwrap_or(0);
            let progress = Progress::new(total, report);
            copy_down(&o.sftp, remote, &part, &cancelled, &progress, &mut made).await?;
            tokio::fs::rename(&part, local).await?;
            progress.finish();
            Ok(())
        }
        .await;
        self.end(transfer);
        if result.is_err() && made {
            let _ = tokio::fs::remove_file(&part).await;
        }
        result
    }

    /// Downloads a file or a whole folder into `local_dir`, under its own name
    /// or the first free one like it, a folder's files `at_once` at a time. Links inside a
    /// folder are not followed. Returns where it went.
    pub async fn download_into(&self, id: &str, remote: &str, local_dir: &Path, at_once: usize, transfer: &str, report: impl Fn(u64, u64)) -> Result<PathBuf> {
        let o = self.get(id)?;
        let name = remote.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("download");
        let target = free_name(local_dir, local_name(name)?);
        if target.parent() != Some(local_dir) {
            return Err(Error::Sftp { message: format!("{name:?}: this name can't be a file on this computer") });
        }
        let meta = o.sftp.metadata(remote).await.map_err(|e| err(e, remote))?;
        if !meta.is_dir() {
            self.download(id, remote, &target, transfer, report).await?;
            return Ok(target);
        }
        let cancelled = self.begin(transfer);
        let part = part_path(&target);
        let mut made = false;
        let result = async {
            let tree = remote_tree(&o.sftp, remote).await?;
            let progress = Progress::new(tree.size(), report);
            // A folder of our own: made here, not one that was there.
            tokio::fs::create_dir(&part).await?;
            made = true;
            // Every name was checked as it was listed; each path is checked again whole.
            let inside = |rel: &str| crate::untrusted::join_inside(&part, rel.split('/')).ok_or_else(|| Error::Sftp { message: format!("{rel:?}: this name can't be a file on this computer") });
            for d in &tree.dirs {
                tokio::fs::create_dir(inside(d)?).await?;
            }
            let (sftp, cancelled, progress, inside) = (&o.sftp, &cancelled, &progress, &inside);
            stream::iter(&tree.files)
                .map(Ok)
                .try_for_each_concurrent(at_once.max(1), |(f, _)| async move { copy_down(sftp, &join(remote, f), &inside(f)?, cancelled, progress, &mut false).await })
                .await?;
            tokio::fs::rename(&part, &target).await?;
            progress.finish();
            Ok(())
        }
        .await;
        self.end(transfer);
        if result.is_err() && made {
            let _ = tokio::fs::remove_dir_all(&part).await;
        }
        result.map(|_| target)
    }

    /// Uploads a local file or folder to `remote`, a folder's files `at_once` at a time.
    /// Without `replace`, something already there is an error. Everything is written beside
    /// it first: a failed or cancelled upload leaves what was there as it was.
    pub async fn upload(&self, id: &str, local: &Path, remote: &str, replace: bool, at_once: usize, transfer: &str, report: impl Fn(u64, u64)) -> Result<()> {
        let o = self.get(id)?;
        if !replace && o.sftp.try_exists(remote).await.unwrap_or(false) {
            return Err(Error::Sftp { message: format!("{remote} already exists") });
        }
        let cancelled = self.begin(transfer);
        // A name of its own each time, made new (never one that is there, nor what a link there
        // points to): only what this upload made is ever removed.
        let part = format!("{remote}.{}.part", &crate::new_id()[..8]);
        let mut wrote = false;
        let result = async {
            if tokio::fs::metadata(local).await?.is_dir() {
                let tree = local_tree(local)?;
                let progress = Progress::new(tree.size(), report);
                o.sftp.create_dir(&part).await.map_err(|e| err(e, remote))?;
                wrote = true;
                for d in &tree.dirs {
                    let p = join(&part, d);
                    o.sftp.create_dir(&p).await.map_err(|e| err(e, &p))?;
                }
                let (sftp, cancelled, progress, part) = (&o.sftp, &cancelled, &progress, &part);
                stream::iter(&tree.files)
                    .map(Ok)
                    .try_for_each_concurrent(at_once.max(1), |(f, _)| async move { copy_up(sftp, &local.join(f), &join(part, f), cancelled, progress, &mut false).await })
                    .await?;
                progress.finish();
            } else {
                let total = tokio::fs::metadata(local).await?.len();
                let progress = Progress::new(total, report);
                copy_up(&o.sftp, local, &part, &cancelled, &progress, &mut wrote).await?;
                progress.finish();
            }
            // SFTP's rename does not replace anything.
            if o.sftp.try_exists(remote).await.unwrap_or(false) {
                remove_tree(&o.sftp, remote, None, |_, _| {}).await?;
            }
            o.sftp.rename(&part, remote).await.map_err(|e| err(e, remote))
        }
        .await;
        self.end(transfer);
        if result.is_err() && wrote {
            let _ = remove_tree(&o.sftp, &part, None, |_, _| {}).await;
        }
        result
    }
}

/// Requests a removal keeps in flight. SFTP answers them as they come, so a
/// folder of thousands of files costs a round trip per batch, not per file.
const IN_FLIGHT: usize = 64;

/// Removes a file, or a folder with everything in it, without following links.
/// The folder is listed first, a level at a time, so `report(done, total)` knows
/// the total; then its files go, then its folders from the deepest up.
async fn remove_tree(sftp: &SftpSession, path: &str, cancelled: Option<&watch::Receiver<bool>>, report: impl Fn(u64, u64)) -> Result<()> {
    let meta = sftp.symlink_metadata(path).await.map_err(|e| err(e, path))?;
    if !meta.is_dir() || meta.is_symlink() {
        report(0, 1);
        sftp.remove_file(path).await.map_err(|e| err(e, path))?;
        report(1, 1);
        return Ok(());
    }
    let stop = || if cancelled.is_some_and(|c| *c.borrow()) { Err(Error::Cancelled) } else { Ok(()) };

    let mut levels = vec![vec![path.to_string()]];
    let mut files = Vec::new();
    loop {
        let listed: Vec<_> = stream::iter(levels.last().unwrap().clone())
            .map(|dir| async move {
                stop()?;
                let entries = sftp.read_dir(&dir).await.map_err(|e| err(e, &dir))?;
                Ok::<_, Error>((dir, entries))
            })
            .buffer_unordered(IN_FLIGHT)
            .try_collect()
            .await?;
        let mut next = Vec::new();
        for (dir, entries) in listed {
            for e in entries {
                let name = e.file_name();
                if name == "." || name == ".." {
                    continue;
                }
                let m = e.metadata();
                if m.is_dir() && !m.is_symlink() { next.push(join(&dir, &name)) } else { files.push(join(&dir, &name)) }
            }
        }
        if next.is_empty() {
            break;
        }
        levels.push(next);
    }

    let progress = Mutex::new(Progress::new((files.len() + levels.iter().map(Vec::len).sum::<usize>()) as u64, report));
    let gone = |p: String, dir: bool| {
        let progress = &progress;
        async move {
            stop()?;
            if dir { sftp.remove_dir(&p).await } else { sftp.remove_file(&p).await }.map_err(|e| err(e, &p))?;
            progress.lock().unwrap().add(1);
            Ok::<_, Error>(())
        }
    };
    stream::iter(files).map(Ok).try_for_each_concurrent(IN_FLIGHT, |f| gone(f, false)).await?;
    for level in levels.into_iter().rev() {
        stream::iter(level).map(Ok).try_for_each_concurrent(IN_FLIGHT, |d| gone(d, true)).await?;
    }
    progress.lock().unwrap().finish();
    Ok(())
}

/// What a folder holds, relative to it with `/`: folders (parents first) and files with their sizes.
#[derive(Default)]
struct Tree {
    dirs: Vec<String>,
    files: Vec<(String, u64)>,
}

impl Tree {
    fn size(&self) -> u64 {
        self.files.iter().map(|(_, s)| s).sum()
    }
}

fn under(rel: &str, name: &str) -> String {
    if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") }
}

/// A remote folder's contents. Links are left out: following them could loop or leave the folder.
async fn remote_tree(sftp: &SftpSession, root: &str) -> Result<Tree> {
    let mut tree = Tree::default();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        let dir = if rel.is_empty() { root.to_string() } else { join(root, &rel) };
        for e in sftp.read_dir(&dir).await.map_err(|e| err(e, &dir))? {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let m = e.metadata();
            if m.is_symlink() {
                continue;
            }
            let child = under(&rel, local_name(&name)?);
            if m.is_dir() {
                tree.dirs.push(child.clone());
                stack.push(child);
            } else {
                tree.files.push((child, m.size.unwrap_or(0)));
            }
        }
    }
    Ok(tree)
}

/// A local folder's contents, links left out.
fn local_tree(root: &Path) -> Result<Tree> {
    let mut tree = Tree::default();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        for e in std::fs::read_dir(root.join(&rel))? {
            let e = e?;
            let name = e.file_name().to_string_lossy().to_string();
            let m = std::fs::symlink_metadata(e.path())?;
            let child = under(&rel, &name);
            if m.file_type().is_symlink() {
                continue;
            }
            if m.is_dir() {
                tree.dirs.push(child.clone());
                stack.push(child);
            } else {
                tree.files.push((child, m.len()));
            }
        }
    }
    Ok(tree)
}

/// Copies one remote file to a local path, reporting into `progress`.
/// The file is made new: one that is there (or a link) is never written through. `made`
/// says it was.
async fn copy_down(sftp: &SftpSession, remote: &str, local: &Path, cancelled: &watch::Receiver<bool>, progress: &Progress<impl Fn(u64, u64)>, made: &mut bool) -> Result<()> {
    let mut src = sftp.open(remote).await.map_err(|e| err(e, remote))?;
    let mut dst = tokio::fs::OpenOptions::new().write(true).create_new(true).open(local).await?;
    *made = true;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if *cancelled.borrow() {
            return Err(Error::Cancelled);
        }
        let n = src.read(&mut buf).await.map_err(|e| Error::Sftp { message: e.to_string() })?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await?;
        progress.add(n);
    }
    dst.flush().await?;
    dst.sync_all().await?;
    Ok(())
}

/// Copies one local file to a remote path, reporting into `progress`. The remote file is made
/// new (SFTP's exclusive create: not through a link, not over a file there); `made` says it was.
async fn copy_up(sftp: &SftpSession, local: &Path, remote: &str, cancelled: &watch::Receiver<bool>, progress: &Progress<impl Fn(u64, u64)>, made: &mut bool) -> Result<()> {
    let mut src = tokio::fs::File::open(local).await?;
    let mut dst = sftp.open_with_flags(remote, OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE).await.map_err(|e| err(e, remote))?;
    *made = true;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if *cancelled.borrow() {
            return Err(Error::Cancelled);
        }
        let n = src.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await.map_err(|e| Error::Sftp { message: e.to_string() })?;
        progress.add(n);
    }
    dst.shutdown().await.map_err(|e| Error::Sftp { message: e.to_string() })
}

/// Where a download is written first: beside it, under a name of its own each time.
fn part_path(local: &Path) -> PathBuf {
    let mut name = local.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".{}.part", &crate::new_id()[..8]));
    local.with_file_name(name)
}

/// `dir/name`, or `dir/name (2).ext` and so on if that is taken.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let taken = |p: &Path| p.symlink_metadata().is_ok();
    let mut candidate = dir.join(name);
    let mut n = 2;
    while taken(&candidate) {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    candidate
}

/* ---------- this computer's files, shown beside a server's ---------- */

/// Where browsing this computer starts from: the drives on Windows, `/` elsewhere.
pub fn local_roots() -> Vec<String> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z').map(|c| format!("{}:\\", c as char)).filter(|d| Path::new(d).exists()).collect()
    }
    #[cfg(not(windows))]
    {
        vec!["/".into()]
    }
}

/// This person's home folder.
pub fn local_home() -> String {
    directories::UserDirs::new()
        .map(|d| d.home_dir().display().to_string())
        .or_else(|| local_roots().into_iter().next())
        .unwrap_or_else(|| "/".into())
}

/// A folder on this computer; `""` lists the roots. Hidden and system files
/// on Windows stay out, as Explorer does; a link counts as what it points to.
pub fn local_list(path: &str) -> Result<Vec<FileEntry>> {
    if path.is_empty() {
        return Ok(local_roots().into_iter().map(|name| FileEntry { name, kind: FileKind::Dir, size: 0, modified: None, permissions: None }).collect());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path)?.flatten() {
        let Ok(link) = entry.metadata() else { continue };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            // FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM
            if link.file_attributes() & 0x6 != 0 {
                continue;
            }
        }
        let meta = std::fs::metadata(entry.path()).unwrap_or(link);
        let kind = if meta.is_dir() { FileKind::Dir } else if meta.is_file() { FileKind::File } else { FileKind::Link };
        #[cfg(unix)]
        let permissions = {
            use std::os::unix::fs::PermissionsExt;
            Some(meta.permissions().mode() & 0o7777)
        };
        #[cfg(not(unix))]
        let permissions = None;
        out.push(FileEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            size: if kind == FileKind::Dir { 0 } else { meta.len() },
            modified: meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64),
            kind,
            permissions,
        });
    }
    Ok(out)
}

/// Opens a file browser on a host of a vault, logging in as a terminal would.
pub async fn open_in(store: &std::sync::Mutex<crate::store::Store>, files: &Files, vault: &str, host_id: &str, secret: Option<String>, trust_fingerprint: Option<String>) -> Result<(String, String)> {
    let poisoned = || Error::Internal { message: "state lock poisoned".into() };
    let req = store.lock().map_err(|_| poisoned())?.connect_request_in(vault, host_id, secret, trust_fingerprint)?;
    let (id, home, known) = files.open(&req).await?;
    store.lock().map_err(|_| poisoned())?.record_connection_in(vault, host_id, known)?;
    Ok((id, home))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(join("/home/u", "a"), "/home/u/a");
        assert_eq!(join("/", "etc"), "/etc");
        let part = part_path(Path::new("C:/x/report.pdf"));
        assert_eq!(part.parent(), Some(Path::new("C:/x")));
        let name = part.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("report.pdf.") && name.ends_with(".part") && name.len() == "report.pdf.".len() + 8 + ".part".len(), "{name}");
        assert_ne!(part_path(Path::new("C:/x/report.pdf")), part);
    }

    #[test]
    fn a_local_folder_lists_files_and_folders() {
        let dir = std::env::temp_dir().join(format!("detour-local-{}", crate::new_id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        let mut list = local_list(&dir.display().to_string()).unwrap();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(list.iter().map(|e| (e.name.as_str(), e.kind, e.size)).collect::<Vec<_>>(), [("a.txt", FileKind::File, 5), ("sub", FileKind::Dir, 0)]);
        assert!(list[0].modified.is_some());
        assert!(!local_list("").unwrap().is_empty(), "the roots");
        assert!(local_list(&dir.join("missing").display().to_string()).is_err());
    }

    #[test]
    fn free_names() {
        let dir = std::env::temp_dir().join(format!("detour-free-{}", crate::new_id()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(dir.join("a.txt"), b"").unwrap();
        std::fs::write(dir.join("a (2).txt"), b"").unwrap();
        assert_eq!(free_name(&dir, "a.txt"), dir.join("a (3).txt"));
        assert_eq!(free_name(&dir, "logs"), dir.join("logs (2)"));
        assert_eq!(free_name(&dir, ".bashrc"), dir.join(".bashrc"));
    }
}
