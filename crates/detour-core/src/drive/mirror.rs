//! A vault's working copy mirrored with a folder in a cloud drive.
//!
//! The rules are those of the Git transport: a file this device has is never replaced or
//! deleted by what comes in (another version of it is kept beside it, and reported as a
//! second version of that entry); a file the drive lost is sent again; what this device
//! changed or deleted itself goes out, unless the drive's copy changed meanwhile.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// A file in the drive: its id there and a version that changes with its contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub version: String,
}

/// Everything under the vault's folder.
#[derive(Debug, Default, Clone)]
pub struct Listing {
    /// Path (`ops/dev/00000001.json`) -> file.
    pub files: BTreeMap<String, Item>,
    /// Path (`ops/dev`) -> folder id. The root is not listed.
    pub folders: BTreeMap<String, String>,
}

/// Files at the same time while pulling.
const DOWNLOADS: usize = 8;

/// Pulls of at least this many files report how far they are (opening a team or a vault on a
/// new device; an everyday sync brings a few).
const REPORTED: usize = 10;

type Progress = std::sync::Arc<dyn Fn(usize, usize) + Send + Sync>;
static PROGRESS: std::sync::Mutex<Option<Progress>> = std::sync::Mutex::new(None);

/// Called with (files done, files in all) while a long pull downloads. Replaces the one before.
pub fn on_progress(f: impl Fn(usize, usize) + Send + Sync + 'static) {
    *PROGRESS.lock().unwrap() = Some(std::sync::Arc::new(f));
}

/// Folders and file in a path of a vault's folder (`ops/<device>/00000001.json`), as in Git.
pub(crate) const MAX_DEPTH: usize = 4;
/// Files a vault's folder may list.
const MAX_FILES: usize = 1 << 20;
/// The largest file a vault's folder holds; entries are a few kilobytes.
const MAX_FILE: usize = 16 << 20;
/// All that one pull downloads.
const MAX_PULL: usize = 1 << 30;

/// Downloads the items, `DOWNLOADS` at a time, handing each to `handle` as it arrives (one at
/// a time), so that what is held at once is a few files, not all of them. The first failure
/// stops the rest and is returned.
fn download_all(storage: &dyn Storage, items: &[(&String, &Item)], handle: impl FnMut(usize, Vec<u8>) -> Result<()> + Send) -> Result<()> {
    use std::sync::atomic::Ordering::Relaxed;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let bytes = std::sync::atomic::AtomicUsize::new(0);
    let report = PROGRESS.lock().unwrap().clone().filter(|_| items.len() >= REPORTED);
    if let Some(f) = &report {
        f(0, items.len());
    }
    let failed = std::sync::atomic::AtomicBool::new(false);
    let first_error: std::sync::Mutex<Option<Error>> = std::sync::Mutex::new(None);
    let handle = std::sync::Mutex::new(handle);
    let work = || {
        while !failed.load(Relaxed) {
            let n = next.fetch_add(1, Relaxed);
            let Some((_, item)) = items.get(n) else { break };
            let r = storage.download(item).and_then(|data| {
                if data.len() > MAX_FILE || bytes.fetch_add(data.len(), Relaxed) + data.len() > MAX_PULL {
                    return Err(bad("the folder holds more than a vault does"));
                }
                (handle.lock().unwrap())(n, data)
            });
            if let Err(e) = r {
                failed.store(true, Relaxed);
                first_error.lock().unwrap().get_or_insert(e);
                break;
            }
            let d = done.fetch_add(1, Relaxed) + 1;
            if let Some(f) = &report {
                f(d, items.len());
            }
        }
    };
    if items.len() < 2 {
        work();
    } else {
        std::thread::scope(|s| {
            for _ in 0..DOWNLOADS.min(items.len()) {
                s.spawn(work);
            }
        });
    }
    match first_error.into_inner().unwrap() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// One drive's API, on the vault's folder. Blocking: called off the async threads.
pub trait Storage: Send + Sync {
    fn list(&self) -> Result<Listing>;
    fn download(&self, item: &Item) -> Result<Vec<u8>>;
    /// Creates a file in a folder (`None`: the vault's folder). `Ok(None)`: one with that
    /// name is there already.
    fn create(&self, parent: Option<&str>, name: &str, data: &[u8]) -> Result<Option<Item>>;
    /// Replaces a file's contents if it is still at `item.version`. `Ok(None)`: it changed.
    fn replace(&self, item: &Item, data: &[u8]) -> Result<Option<Item>>;
    /// Deletes a file if it is still at `item.version`; gone or changed is fine.
    fn delete(&self, item: &Item) -> Result<()>;
    /// A folder in a folder (`None`: the vault's folder), made if missing. Returns its id.
    fn folder(&self, parent: Option<&str>, name: &str) -> Result<String>;
}

/// What was last seen in the drive, and what of it this device holds the same.
#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// The drive's files as last listed.
    #[serde(default)]
    remote: BTreeMap<String, Item>,
    /// For each of them: the hash of the local file that stands for it here. Ours differs
    /// when both changed it (the drive's version is kept beside ours) or we changed it since.
    #[serde(default)]
    synced: BTreeMap<String, String>,
    #[serde(default)]
    folders: BTreeMap<String, String>,
    /// Paths where both sides have their own version: ours (this hash) still has to go to
    /// the drive, beside theirs.
    #[serde(default)]
    beside: BTreeMap<String, String>,
}

/// The result of mirroring with the drive.
#[derive(Debug, Default)]
pub struct Synced {
    pub pulled: bool,
    pub pushed: bool,
    /// Files in the drive left alone: their names are not ones a vault uses, or would be the
    /// same file here as another one on a system that ignores case.
    pub refused: Vec<String>,
}

#[derive(Clone)]
pub struct Mirror {
    dir: PathBuf,
}

fn hash(data: &[u8]) -> String {
    let h = Sha256::digest(data);
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn bad(what: &str) -> Error {
    Error::Internal { message: format!("drive copy: {what}") }
}

/// A second version of `path` that the drive holds, kept beside ours.
pub fn conflict_name(path: &str, data_hash: &str) -> String {
    let short = &data_hash[..12.min(data_hash.len())];
    let (dir, file) = path.rsplit_once('/').map_or(("", path), |(d, f)| (d, f));
    let renamed = match file.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}.drive-conflict-{short}.{ext}"),
        None => format!("{file}.drive-conflict-{short}"),
    };
    if dir.is_empty() { renamed } else { format!("{dir}/{renamed}") }
}

/// A file of the working copy, refused when it isn't a regular file or is larger than a vault's files are.
fn read_file(path: &Path) -> Result<Vec<u8>> {
    crate::untrusted::read_regular(path, MAX_FILE as u64).map_err(|e| if e.kind() == std::io::ErrorKind::InvalidData { bad("a file in the vault is not one Detour wrote") } else { e.into() })
}

/// Writes through a temp file, so a reader never sees half a file.
fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("")));
    Ok(crate::localfs::replace_file(path, &tmp, data)?)
}

impl Mirror {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        Self { dir: dir.as_ref().to_path_buf() }
    }

    /// The working copy: what a vault reads and writes.
    pub fn files(&self) -> PathBuf {
        self.dir.join("files")
    }

    fn state_path(&self) -> PathBuf {
        self.dir.join("drive.json")
    }

    /// What was last seen in the drive. Without it (a damaged one counts as none) the next pull
    /// downloads everything and finds what is here already.
    fn state(&self) -> Result<State> {
        Ok(crate::localfs::read_rebuildable(&self.state_path())?)
    }

    fn save_state(&self, st: &State) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        write_file(&self.state_path(), &serde_json::to_vec_pretty(st)?)
    }

    /// Every file of the working copy with its hash. Temp files are skipped.
    fn local(&self) -> Result<BTreeMap<String, String>> {
        fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, String>) -> Result<()> {
            for e in std::fs::read_dir(dir)? {
                let e = e?;
                let name = e.file_name().to_string_lossy().to_string();
                let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
                let kind = e.file_type()?;
                // Links are not part of a vault: following them could read anything here.
                if kind.is_dir() {
                    walk(&e.path(), &rel, out)?;
                } else if kind.is_file() && !name.ends_with(".tmp") {
                    out.insert(rel, hash(&read_file(&e.path())?));
                }
            }
            Ok(())
        }
        let mut out = BTreeMap::new();
        if self.files().is_dir() {
            walk(&self.files(), "", &mut out)?;
        }
        Ok(out)
    }

    /// Local changes the drive doesn't have yet.
    pub fn pending(&self) -> Result<bool> {
        let st = self.state()?;
        let local = self.local()?;
        Ok(!st.beside.is_empty() || local.iter().any(|(p, h)| st.synced.get(p) != Some(h)) || st.synced.keys().any(|p| !local.contains_key(p)))
    }

    /// Is the drive's folder empty? Checked before making a vault there.
    pub fn is_empty(storage: &dyn Storage) -> Result<bool> {
        Ok(storage.list()?.files.is_empty())
    }

    /// `path` of the drive's listing in the working copy, if it is a name a vault uses and stays inside it.
    fn local_path(&self, path: &str) -> Option<PathBuf> {
        if !crate::untrusted::storage_path(path, MAX_DEPTH) {
            return None;
        }
        crate::untrusted::join_inside(&self.files(), path.split('/'))
    }

    /// Brings the drive's changes into the working copy. Files whose names a vault doesn't use
    /// are left alone (in the drive too) and reported.
    pub fn pull(&self, storage: &dyn Storage) -> Result<Synced> {
        let mut st = self.state()?;
        let listing = storage.list()?;
        if listing.files.len() > MAX_FILES {
            return Err(bad("the folder holds more than a vault does"));
        }
        let mut synced = Synced::default();
        let local = self.local()?;
        // Names that would be the same file on a system that ignores case (Windows, macOS):
        // what is here already keeps its name, the first of the drive's the next.
        let mut taken: BTreeMap<String, &String> = local.keys().map(|p| (crate::untrusted::fold_key(p), p)).collect();
        let mut usable: BTreeMap<&String, &Item> = BTreeMap::new();
        for (path, item) in &listing.files {
            if crate::personal::expired_offer(path) {
                continue;
            }
            let same = match self.local_path(path) {
                None => false,
                Some(_) => *taken.entry(crate::untrusted::fold_key(path)).or_insert(path) == path,
            };
            if same {
                usable.insert(path, item);
            } else {
                synced.refused.push(path.clone());
            }
        }
        if !synced.refused.is_empty() {
            crate::logfile::write("warn", &format!("drive copy: {} files with names a vault doesn't use were left alone", synced.refused.len()));
        }
        // What changed there, fetched several at a time: one request per file, and a team or a
        // vault opened on a new device is hundreds of them.
        let wanted: Vec<(&String, &Item)> = usable.into_iter().filter(|(p, i)| st.remote.get(*p) != Some(*i)).collect();
        download_all(storage, &wanted, |n, data| {
            let (path, item) = wanted[n];
            let h = hash(&data);
            match local.get(path) {
                // The same here already.
                Some(ours) if *ours == h => {}
                // Ours is something else: theirs goes beside it here, ours beside theirs there
                // (on the next push), and ours stays what stands for the path here.
                Some(ours) => {
                    let beside = conflict_name(path, &h);
                    // A name with no room left for the conflict's mark is left alone like any
                    // other the vault doesn't use.
                    let Some(at) = self.local_path(&beside) else {
                        synced.refused.push(path.clone());
                        return Ok(());
                    };
                    if local.get(&beside) != Some(&h) {
                        write_file(&at, &data)?;
                        synced.pulled = true;
                    }
                    st.synced.insert(beside, h);
                    st.beside.insert(path.clone(), ours.clone());
                    st.synced.insert(path.clone(), ours.clone());
                    st.remote.insert(path.clone(), item.clone());
                    return Ok(());
                }
                None => {
                    write_file(&self.local_path(path).ok_or_else(|| bad("file name"))?, &data)?;
                    synced.pulled = true;
                }
            }
            st.synced.insert(path.clone(), h);
            st.remote.insert(path.clone(), item.clone());
            Ok(())
        })?;
        // Gone from the drive: forgotten here, so that push sends ours again.
        let gone: Vec<String> = st.remote.keys().filter(|p| !listing.files.contains_key(*p)).cloned().collect();
        for p in gone {
            st.remote.remove(&p);
            st.synced.remove(&p);
        }
        st.folders = listing.folders.into_iter().filter(|(p, _)| p.split('/').count() < MAX_DEPTH && p.split('/').all(crate::untrusted::storage_name)).collect();
        self.save_state(&st)?;
        Ok(synced)
    }

    /// Sends what changed here: new files, changed ones, deleted ones.
    pub fn push(&self, storage: &dyn Storage) -> Result<Synced> {
        let mut st = self.state()?;
        let local = self.local()?;
        let mut synced = Synced::default();
        // Our versions of paths the drive has another version of.
        for (path, h) in std::mem::take(&mut st.beside) {
            if local.get(&path) != Some(&h) {
                continue;
            }
            let name = conflict_name(&path, &h);
            if !st.remote.contains_key(&name) {
                let data = std::fs::read(self.files().join(&path))?;
                if let Some(item) = self.create_at(storage, &mut st, &name, &data)? {
                    st.remote.insert(name, item);
                }
                synced.pushed = true;
            }
        }
        for (path, h) in &local {
            if st.synced.get(path) == Some(h) {
                continue;
            }
            let data = std::fs::read(self.files().join(path))?;
            match st.remote.get(path).cloned() {
                // Changed here since: replace theirs, if it is still the one we saw.
                Some(item) => match storage.replace(&item, &data)? {
                    Some(new) => {
                        st.remote.insert(path.clone(), new);
                        st.synced.insert(path.clone(), h.clone());
                        synced.pushed = true;
                    }
                    // It changed there too: ours goes beside it; the next pull brings theirs.
                    None => {
                        self.beside_there(storage, &mut st, path, h, &data)?;
                        st.synced.insert(path.clone(), h.clone());
                        synced.pushed = true;
                    }
                },
                None => {
                    match self.create_at(storage, &mut st, path, &data)? {
                        Some(item) => {
                            st.remote.insert(path.clone(), item);
                        }
                        // Another device wrote that path first: ours goes beside it.
                        None => self.beside_there(storage, &mut st, path, h, &data)?,
                    }
                    st.synced.insert(path.clone(), h.clone());
                    synced.pushed = true;
                }
            }
        }
        // Deleted here: deleted there too, unless it changed there meanwhile.
        let deleted: Vec<String> = st.synced.keys().filter(|p| !local.contains_key(*p)).cloned().collect();
        for p in deleted {
            if let Some(item) = st.remote.remove(&p) {
                storage.delete(&item)?;
                synced.pushed = true;
            }
            st.synced.remove(&p);
        }
        self.save_state(&st)?;
        Ok(synced)
    }

    /// Pull, then push what is pending.
    pub fn sync(&self, storage: &dyn Storage) -> Result<Synced> {
        let a = self.pull(storage)?;
        let b = self.push(storage)?;
        Ok(Synced { pulled: a.pulled, pushed: b.pushed, refused: a.refused })
    }

    /// Creates `path` in the drive, making its folders first. `None`: it exists already.
    fn create_at(&self, storage: &dyn Storage, st: &mut State, path: &str, data: &[u8]) -> Result<Option<Item>> {
        let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
        let parent = if dir.is_empty() { None } else { Some(self.folder_id(storage, st, dir)?) };
        storage.create(parent.as_deref(), name, data)
    }

    /// Our version of `path` into the drive beside theirs. Only the drive has it under that
    /// name: here it is still `path`.
    fn beside_there(&self, storage: &dyn Storage, st: &mut State, path: &str, h: &str, data: &[u8]) -> Result<()> {
        let name = conflict_name(path, h);
        if !st.remote.contains_key(&name)
            && let Some(item) = self.create_at(storage, st, &name, data)?
        {
            st.remote.insert(name, item);
        }
        Ok(())
    }

    fn folder_id(&self, storage: &dyn Storage, st: &mut State, dir: &str) -> Result<String> {
        if let Some(id) = st.folders.get(dir) {
            return Ok(id.clone());
        }
        let (parent_dir, name) = dir.rsplit_once('/').map_or(("", dir), |(p, n)| (p, n));
        let parent = if parent_dir.is_empty() { None } else { Some(self.folder_id(storage, st, parent_dir)?) };
        let id = storage.folder(parent.as_deref(), name)?;
        st.folders.insert(dir.to_string(), id.clone());
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::fake::FakeDrive;

    fn mirror() -> Mirror {
        let dir = std::env::temp_dir().join(format!("detour-drive-{}", crate::new_id()));
        Mirror::new(dir)
    }

    fn put(m: &Mirror, path: &str, data: &str) {
        write_file(&m.files().join(path), data.as_bytes()).unwrap();
    }

    fn read(m: &Mirror, path: &str) -> Option<String> {
        std::fs::read_to_string(m.files().join(path)).ok()
    }

    fn names(m: &Mirror) -> Vec<String> {
        m.local().unwrap().keys().cloned().collect()
    }

    #[test]
    fn two_devices_converge() {
        let drive = FakeDrive::new();
        let (a, b) = (mirror(), mirror());
        put(&a, "vault.json", "v");
        put(&a, "ops/a/00000001.json", "a1");
        assert!(a.pending().unwrap());
        assert!(a.sync(&drive.folder()).unwrap().pushed);
        assert!(!a.pending().unwrap());

        assert!(b.sync(&drive.folder()).unwrap().pulled);
        assert_eq!(read(&b, "ops/a/00000001.json").as_deref(), Some("a1"));
        put(&b, "ops/b/00000001.json", "b1");
        b.sync(&drive.folder()).unwrap();

        a.sync(&drive.folder()).unwrap();
        assert_eq!(names(&a), names(&b));
        assert_eq!(names(&a), vec!["ops/a/00000001.json", "ops/b/00000001.json", "vault.json"]);
        assert!(!a.pending().unwrap() && !b.pending().unwrap());
    }

    #[test]
    fn same_path_from_two_devices_keeps_both_versions() {
        let drive = FakeDrive::new();
        let (a, b) = (mirror(), mirror());
        put(&a, "pair/x.age", "from a");
        put(&b, "pair/x.age", "from b");
        a.sync(&drive.folder()).unwrap();
        b.sync(&drive.folder()).unwrap();
        a.sync(&drive.folder()).unwrap();
        // Each keeps its own at the path, the other's beside it; no file is overwritten.
        assert_eq!(read(&a, "pair/x.age").as_deref(), Some("from a"));
        assert_eq!(read(&b, "pair/x.age").as_deref(), Some("from b"));
        let both = |m: &Mirror| -> Vec<String> { m.local().unwrap().keys().filter_map(|p| read(m, p)).collect::<std::collections::BTreeSet<_>>().into_iter().collect() };
        assert_eq!(both(&a), vec!["from a", "from b"]);
        assert_eq!(both(&b), vec!["from a", "from b"]);
        // Nothing keeps going back and forth.
        assert!(!a.sync(&drive.folder()).unwrap().pushed);
        assert!(!b.sync(&drive.folder()).unwrap().pushed);
    }

    #[test]
    fn deletes_and_changes_go_out_and_lost_files_come_back() {
        let drive = FakeDrive::new();
        let (a, b) = (mirror(), mirror());
        put(&a, "pair/offer.age", "1");
        put(&a, "ops/a/00000001.json", "a1");
        a.sync(&drive.folder()).unwrap();
        b.sync(&drive.folder()).unwrap();

        // A changes the offer, then deletes it: B follows.
        put(&a, "pair/offer.age", "2");
        a.sync(&drive.folder()).unwrap();
        b.sync(&drive.folder()).unwrap();
        // B has the old one: it is kept, the new one beside it.
        assert_eq!(read(&b, "pair/offer.age").as_deref(), Some("1"));
        std::fs::remove_file(a.files().join("pair/offer.age")).unwrap();
        a.sync(&drive.folder()).unwrap();
        assert!(!drive.has("pair/offer.age"));

        // The drive loses a file: whoever has it sends it again.
        drive.remove("ops/a/00000001.json");
        b.sync(&drive.folder()).unwrap();
        assert!(drive.has("ops/a/00000001.json"));
    }

    #[test]
    fn a_change_there_is_not_overwritten_by_ours() {
        let drive = FakeDrive::new();
        let (a, b) = (mirror(), mirror());
        put(&a, "pair/p.age", "base");
        a.sync(&drive.folder()).unwrap();
        b.sync(&drive.folder()).unwrap();
        put(&a, "pair/p.age", "a's");
        put(&b, "pair/p.age", "b's");
        a.sync(&drive.folder()).unwrap();
        // B's replace finds the drive's copy changed: B's goes beside it.
        b.sync(&drive.folder()).unwrap();
        assert_eq!(drive.read("pair/p.age").as_deref(), Some("a's"));
        assert!(drive.paths().iter().any(|p| p.contains(".drive-conflict-")));
        a.sync(&drive.folder()).unwrap();
        b.sync(&drive.folder()).unwrap();
        let versions = |m: &Mirror| m.local().unwrap().keys().filter_map(|p| read(m, p)).filter(|s| s != "base").collect::<std::collections::BTreeSet<_>>();
        assert_eq!(versions(&a), versions(&b));
    }

    #[test]
    fn an_expired_pairing_file_another_device_keeps_sending_is_left_alone() {
        let drive = FakeDrive::new();
        let (new, old) = (mirror(), mirror());
        let file = "pair/abcd-1000.used";
        put(&new, "vault.json", "v");
        new.sync(&drive.folder()).unwrap();
        for _ in 0..3 {
            // An older Detour sends its copy again whenever the drive lacks it.
            put(&old, file, "");
            old.sync(&drive.folder()).unwrap();
            assert!(drive.has(file));
            let s = new.sync(&drive.folder()).unwrap();
            assert!(!s.pulled && !s.pushed && s.refused.is_empty(), "{s:?}");
            assert!(!new.pending().unwrap());
            assert_eq!(read(&new, file), None);
            assert!(drive.has(file));
        }
        // One that is still good travels.
        put(&old, "pair/efgh-9999999999999.age", "offer");
        old.sync(&drive.folder()).unwrap();
        assert!(new.sync(&drive.folder()).unwrap().pulled);
        assert_eq!(read(&new, "pair/efgh-9999999999999.age").as_deref(), Some("offer"));
    }

    #[test]
    fn a_damaged_state_file_is_made_again() {
        let drive = FakeDrive::new();
        let (a, b) = (mirror(), mirror());
        put(&a, "pair/p.age", "from a");
        put(&b, "pair/p.age", "from b");
        a.sync(&drive.folder()).unwrap();
        b.sync(&drive.folder()).unwrap();
        a.sync(&drive.folder()).unwrap();
        put(&a, "ops/a/00000001.json", "a1");
        a.sync(&drive.folder()).unwrap();
        put(&b, "ops/b/00000001.json", "b1");
        // A power cut left B's state file full of zeros, or half written.
        for damage in [vec![0u8; 4096], b"{\"remote\": {".to_vec(), vec![]] {
            std::fs::write(b.state_path(), &damage).unwrap();
            assert!(b.pending().unwrap());
            assert_eq!(std::fs::read(b.dir.join("drive.json.broken")).unwrap(), damage);
            b.sync(&drive.folder()).unwrap();
            assert!(!b.pending().unwrap());
        }
        a.sync(&drive.folder()).unwrap();
        assert_eq!(read(&b, "ops/a/00000001.json").as_deref(), Some("a1"));
        assert_eq!(read(&a, "ops/b/00000001.json").as_deref(), Some("b1"));
        assert_eq!(read(&b, "pair/p.age").as_deref(), Some("from b"));
        // Two versions of the one file both devices wrote, not more, and nothing keeps going out.
        assert_eq!(drive.paths().iter().filter(|p| p.starts_with("pair/")).count(), 2, "{:?}", drive.paths());
        assert!(!a.sync(&drive.folder()).unwrap().pushed && !b.sync(&drive.folder()).unwrap().pushed);
    }

    /// A folder listing whatever names it is given, each file holding its own name.
    struct Listed(Vec<&'static str>, usize);

    impl Storage for Listed {
        fn list(&self) -> Result<Listing> {
            let mut l = Listing::default();
            for (i, name) in self.0.iter().enumerate() {
                l.files.insert(name.to_string(), Item { id: i.to_string(), version: "1".into() });
            }
            Ok(l)
        }
        fn download(&self, item: &Item) -> Result<Vec<u8>> {
            let name = self.0[item.id.parse::<usize>().unwrap()];
            Ok(if self.1 > 0 { vec![0; self.1] } else { name.as_bytes().to_vec() })
        }
        fn create(&self, _: Option<&str>, _: &str, _: &[u8]) -> Result<Option<Item>> {
            Ok(None)
        }
        fn replace(&self, _: &Item, _: &[u8]) -> Result<Option<Item>> {
            Ok(None)
        }
        fn delete(&self, _: &Item) -> Result<()> {
            Ok(())
        }
        fn folder(&self, _: Option<&str>, _: &str) -> Result<String> {
            Ok("f".into())
        }
    }

    #[test]
    fn names_from_storage_stay_inside_the_folder() {
        let m = mirror();
        let outside = ["../escaped.txt", "../../escaped.txt", "/abs.txt", "ops/../../escaped.txt", r"ops\..\..\escaped.txt", r"C:\escaped.txt", "ops/a./x.json", "ops/CON/x.json", "a/b/c/d/e.json", "ops/a b/x.json", ""];
        let mut listed = vec!["vault.json", "ops/a/00000001.json"];
        listed.extend(outside);
        let synced = m.pull(&Listed(listed, 0)).unwrap();
        assert_eq!(names(&m), vec!["ops/a/00000001.json", "vault.json"]);
        let mut refused = synced.refused.clone();
        refused.sort();
        let mut want: Vec<String> = outside.iter().map(|s| s.to_string()).collect();
        want.sort();
        assert_eq!(refused, want);
        let parent = m.files().parent().unwrap().parent().unwrap().to_path_buf();
        assert!(!parent.join("escaped.txt").exists() && !m.files().parent().unwrap().join("escaped.txt").exists());
    }

    #[test]
    fn names_differing_only_by_case_are_not_one_file() {
        let m = mirror();
        put(&m, "ops/dev1/00000001.json", "ours");
        let synced = m.pull(&Listed(vec!["ops/DEV1/00000001.json", "ops/dev1/00000001.json", "ops/x/A.json", "ops/x/a.json"], 0)).unwrap();
        assert_eq!(read(&m, "ops/dev1/00000001.json").as_deref(), Some("ours"));
        assert_eq!(synced.refused, vec!["ops/DEV1/00000001.json", "ops/x/a.json"]);
    }

    #[test]
    fn downloads_are_bounded() {
        let m = mirror();
        assert!(m.pull(&Listed(vec!["vault.json"], MAX_FILE + 1)).is_err());
        assert!(names(&m).is_empty());
    }

    #[test]
    fn conflict_names_keep_the_extension() {
        assert_eq!(conflict_name("ops/a/00000001.json", "abcdef0123456789"), "ops/a/00000001.drive-conflict-abcdef012345.json");
        assert_eq!(conflict_name("README", "abcdef0123456789"), "README.drive-conflict-abcdef012345");
    }
}
