//! Rebuilding a team vault's state from its logs.
//!
//! Verification first: signatures, each device's chain, cross references
//! between devices, the heads this client already knows, and stray files.
//! Then replay: entries in causal order (an entry after everything it refers
//! to; otherwise HLC, author, device, seq), every change checked against its
//! author's role and access at that point. A right an entry relies on must come
//! from an entry its author had read. Record fields merge last-writer-wins;
//! when two writers changed the same field without having seen each other's
//! change, both values are kept as a conflict until someone resolves it.
//!
//! A change that takes rights away is judged by how far the person making it
//! had read each of the target's devices (everything its entry refers to,
//! directly or through other entries). Entries of the target beyond that are
//! judged with the reduced rights wherever their timestamp places them; replay
//! is repeated without the ones that fail.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::log::{self, Entry, Head, Hlc, Key, Part, Scan};
use crate::identity::{Identity, PublicIdentity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Coll {
    Host,
    Key,
    Snippet,
    Tunnel,
    Proxy,
    Group,
    /// A person's own grouping of a team's hosts (personal vaults only).
    Layout,
    /// A person's own settings of a group (personal vaults only).
    GroupPrefs,
    /// A pinned server key (personal vaults only).
    KnownHost,
    /// A member's own login for a team host (personal vaults only).
    OwnLogin,
    /// A team this person is in, so their other devices join it too (personal vaults only).
    TeamLink,
}

impl Coll {
    pub fn has_secret(self) -> bool {
        matches!(self, Coll::Host | Coll::Key | Coll::OwnLogin | Coll::TeamLink | Coll::Proxy | Coll::GroupPrefs)
    }

    /// Fields kept under the record's secret key.
    pub fn secret_fields(self) -> &'static [&'static str] {
        match self {
            Coll::Host => &["password", "proxyPassword"],
            Coll::Key => &["privateKey", "passphrase"],
            Coll::OwnLogin | Coll::GroupPrefs => &["password"],
            Coll::TeamLink => &["token"],
            Coll::Proxy => &crate::model::PROXY_SECRETS,
            _ => &[],
        }
    }

    pub fn is_secret_field(self, field: &str) -> bool {
        self.secret_fields().contains(&field)
    }

    pub fn name_field(self) -> &'static str {
        match self {
            Coll::Host => "label",
            Coll::KnownHost => "endpoint",
            Coll::OwnLogin => "user",
            _ => "name",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Owner,
    Admin,
    Member,
}

impl Role {
    fn rank(self) -> u8 {
        match self {
            Role::Owner => 2,
            Role::Admin => 1,
            Role::Member => 0,
        }
    }
    pub fn can_manage(self) -> bool {
        self.rank() >= 1
    }
    pub fn at_least(self, other: Role) -> bool {
        self.rank() >= other.rank()
    }
}

/// Access to one record. Each level includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    None,
    /// Metadata key: name, address, login. Connect with own credentials.
    View,
    /// Secret key too: the shared password or private key.
    Secret,
    /// Same keys as Secret, and changes are accepted.
    Edit,
}

impl Level {
    /// Snippets and tunnels have no secret part.
    pub fn normalize(self, coll: Coll) -> Level {
        if self == Level::Secret && !coll.has_secret() { Level::View } else { self }
    }
}

/// The two keys of a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Section {
    Meta,
    Secret,
}

impl Section {
    pub fn level(self) -> Level {
        match self {
            Section::Meta => Level::View,
            Section::Secret => Level::Secret,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Section::Meta => "meta",
            Section::Secret => "secret",
        }
    }
}

/// Where a team key is announced, for `log::slot_proof`.
pub fn team_place() -> [&'static str; 1] {
    ["team"]
}

/// Where a record's section key is announced, for `log::slot_proof`.
pub fn record_place(rid: &str, s: Section) -> [&str; 3] {
    ["record", rid, s.name()]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    /// Signing key id.
    pub id: String,
    pub detour_id: String,
    pub name: String,
    pub role: Role,
    #[serde(default)]
    pub recovery: bool,
}

/// Device -> last sequence number the author of a change had read from it.
pub type Cutoff = BTreeMap<String, u64>;

/// Plaintext of a data part.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Payload {
    Team { ops: Vec<TeamOp> },
    Record { record: String, section: Section, ops: Vec<RecordOp> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TeamOp {
    Genesis {
        name: String,
        members: Vec<Member>,
        /// One person's synced vault rather than a team. Absent in vaults made before it was
        /// written here: those are personal when the creator is the only member.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        personal: Option<bool>,
    },
    /// A new team key generation, handed to `holders`. `proof` ties the key to this epoch
    /// (`log::slot_proof`); announcements written before it existed have none.
    Epoch {
        epoch: u32,
        kid: String,
        holders: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proof: Option<String>,
    },
    Rename { name: String },
    MemberPut { member: Member, cutoff: Cutoff },
    MemberRemove { id: String, cutoff: Cutoff },
    /// The current team key was handed to a member who missed it.
    Share { member: String, epoch: u32 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RecordOp {
    /// Metadata fields in the meta section, secret fields in the secret section.
    Set { coll: Coll, fields: BTreeMap<String, Value> },
    Delete,
    Grant { member: String, level: Level, cutoff: Cutoff },
    /// A new key generation for a section, handed to `holders`. `proof` ties the key to this
    /// record, section and generation (`log::slot_proof`); older announcements have none.
    Rotate {
        section: Section,
        generation: u32,
        kid: String,
        holders: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proof: Option<String>,
    },
    /// The current key of a section was handed to a member who missed it.
    Share { member: String, section: Section, generation: u32 },
}

/// Who wrote a value and what they had seen at the time.
#[derive(Debug, Clone)]
pub struct Version {
    pub hlc: Hlc,
    pub author: String,
    pub device: String,
    pub seq: u64,
    /// Device -> the last of its entries this one comes after: the ones it refers to,
    /// and everything those had read in turn.
    pub seen: BTreeMap<String, u64>,
}

impl Version {
    fn from(b: &log::Body, past: Option<&BTreeMap<String, u64>>) -> Self {
        Self { hlc: b.hlc, author: b.author.clone(), device: b.device.clone(), seq: b.seq, seen: past.cloned().unwrap_or_default() }
    }
    /// Had the writer of `self` seen `other` when writing?
    pub fn has_seen(&self, other: &Version) -> bool {
        if self.device == other.device {
            return other.seq < self.seq;
        }
        self.seen.get(&other.device).is_some_and(|&s| s >= other.seq)
    }
    /// Is `other` this very entry, or one it had seen?
    fn knows(&self, other: &Version) -> bool {
        (self.device == other.device && self.seq == other.seq) || self.has_seen(other)
    }
}

#[derive(Debug, Clone)]
pub struct Contender {
    pub value: Value,
    pub version: Version,
}

/// A key generation of the team or of a record section.
#[derive(Debug, Clone)]
pub struct Gen {
    pub generation: u32,
    pub kid: String,
    /// Members it was handed to.
    pub holders: BTreeSet<String>,
    /// Ties the key to its place; `None` for announcements written before proofs existed.
    pub proof: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Record {
    pub coll: Option<Coll>,
    pub creator: Option<String>,
    /// The entry that created the record: the id belongs to it from then on.
    pub created: Option<Version>,
    /// Two members created this id without either having seen the other's record: it is set
    /// aside for everyone, since neither can be told from a copy made to take it over.
    pub contested: bool,
    /// Concurrent values per field; one element unless the field is in conflict.
    pub fields: BTreeMap<String, Vec<Contender>>,
    pub deleted: Option<Version>,
    /// Member -> access. Absent means none.
    pub acl: BTreeMap<String, Level>,
    /// Member -> the change that gave them their current access.
    pub acl_since: BTreeMap<String, Version>,
    pub gens: BTreeMap<Section, Gen>,
    /// Every announced key generation per section, oldest first: history stays readable.
    pub history: BTreeMap<Section, Vec<Gen>>,
}

impl Record {
    /// Current value of each field (the latest contender).
    pub fn values(&self) -> BTreeMap<String, Value> {
        self.fields.iter().filter_map(|(k, cs)| cs.iter().max_by_key(|c| c.version.hlc).map(|c| (k.clone(), c.value.clone()))).collect()
    }

    /// Deleted, and no edit happened without the deleter having seen it.
    pub fn is_deleted(&self) -> bool {
        self.deleted.as_ref().is_some_and(|d| self.fields.values().flatten().all(|c| d.has_seen(&c.version)))
    }

    pub fn name(&self) -> String {
        let Some(coll) = self.coll else { return String::new() };
        match self.values().get(coll.name_field()) {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        }
    }
}

/// Something wrong with the storage or a change in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Problem {
    /// A change was ignored: bad signature, broken chain, or its author lacked the right.
    Rejected { device: String, author: String, seq: u64, reason: String },
    /// An entry is absent: a gap in a device's log, or one another entry refers to.
    Missing { device: String, author: String, seq: u64 },
    /// Two different versions of one entry exist.
    Forked { device: String, author: String, seq: u64 },
    /// The storage shows less of a device's log than this client had already read.
    RolledBack { device: String, author: String, seq: u64 },
    /// A file that is neither an entry nor known sync-tool debris.
    UnknownFile { path: String },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub author: String,
    pub at: u64,
    #[serde(flatten)]
    pub what: ActivityKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ActivityKind {
    Created,
    Renamed { name: String },
    Added { coll: Coll, id: String, name: String },
    Changed { coll: Coll, id: String, name: String },
    SecretChanged { coll: Coll, id: String, name: String },
    Deleted { coll: Coll, id: String, name: String },
    AccessChanged { coll: Coll, id: String, name: String, member: String, level: Level },
    MemberAdded { member: String },
    MemberChanged { member: String },
    MemberRemoved { member: String },
}

/// A right an applied entry relied on.
#[derive(Debug, Clone)]
enum Need {
    Member,
    Role(Role),
    Level(String, Level),
}

#[derive(Debug, Clone)]
struct Applied {
    hash: String,
    author: String,
    device: String,
    seq: u64,
    needs: Vec<Need>,
}

/// Rights taken from `target` by someone who is not an owner.
#[derive(Debug, Clone)]
struct Restriction {
    hash: String,
    target: String,
    version: Version,
}

/// Why entries are replayed as if they had not been written.
pub type Exclusions = HashMap<String, &'static str>;

#[derive(Debug, Default, Clone)]
pub struct State {
    /// The vault's id, which every entry names and key proofs are made with.
    pub vault: String,
    /// What the creator's first entry says the vault is: `Some(true)` for one person's synced
    /// vault, `Some(false)` for a team, `None` while this reader can't read it.
    pub personal: Option<bool>,
    pub name: String,
    pub members: BTreeMap<String, Member>,
    /// Display names of members as they were, for history after removal.
    pub former: HashMap<String, String>,
    /// Member -> the change that made them a member, and the one that gave them their role.
    member_since: HashMap<String, Version>,
    role_since: HashMap<String, Version>,
    pub epoch: Option<Gen>,
    /// Every announced team key generation, oldest first.
    pub epoch_history: Vec<Gen>,
    pub records: BTreeMap<String, Record>,
    pub activity: Vec<Activity>,
    pub problems: Vec<Problem>,
    /// Last valid entry per device.
    pub heads: BTreeMap<String, Head>,
    /// Device -> its author.
    pub devices: BTreeMap<String, String>,
    pub latest: Hlc,
    /// Key id -> every key this reader received.
    pub keys: HashMap<String, Key>,
    /// Data parts this reader has no key for.
    pub unreadable: usize,
    /// Time of each device's last accepted entry.
    pub last_at: BTreeMap<String, Hlc>,
    /// Key id -> how many accepted announcements name it.
    kid_uses: HashMap<String, usize>,
    /// Entries ignored as a whole, and single changes (entry, part, change) that were ignored.
    pub rejected: HashSet<String>,
    pub rejected_ops: HashSet<(String, usize, usize)>,
    applied: Vec<Applied>,
    restrictions: Vec<Restriction>,
    /// Entries to replay as unwritten: written after their author lost the right they needed.
    exclude: Exclusions,
}

impl State {
    pub fn role_of(&self, id: &str) -> Option<Role> {
        self.members.get(id).map(|m| m.role)
    }

    pub fn level_of(&self, member: &str, record: &str) -> Level {
        if !self.members.contains_key(member) {
            return Level::None;
        }
        self.records.get(record).filter(|r| !r.contested).and_then(|r| r.acl.get(member).copied()).unwrap_or(Level::None)
    }

    /// The key announced for a place, if this reader holds it and it belongs there: its
    /// proof matches, or (announced before proofs) no other place names the same key id.
    fn bound_key(&self, place: &[&str], g: &Gen) -> Option<Key> {
        let key = self.keys.get(&g.kid)?;
        let ok = match &g.proof {
            Some(p) => log::slot_proof(&self.vault, place, g.generation, key) == *p,
            None => self.kid_uses.get(&g.kid).copied().unwrap_or(0) <= 1,
        };
        ok.then_some(*key)
    }

    /// The key of a team epoch, if this reader holds it for that epoch.
    pub fn team_key(&self, g: &Gen) -> Option<Key> {
        self.bound_key(&team_place(), g)
    }

    /// The key of a record section's generation, if this reader holds it for that place.
    pub fn record_key(&self, rid: &str, s: Section, g: &Gen) -> Option<Key> {
        self.bound_key(&record_place(rid, s), g)
    }

    pub fn member_name(&self, id: &str) -> String {
        self.members.get(id).map(|m| m.name.clone()).or_else(|| self.former.get(id).cloned()).unwrap_or_default()
    }

    /// Someone holds the current team key who is no longer a member.
    pub fn team_key_stale(&self) -> bool {
        self.epoch.as_ref().is_some_and(|g| g.holders.iter().any(|h| !self.members.contains_key(h)))
    }

    /// Someone holds the record section's current key who no longer has that access.
    pub fn section_stale(&self, record: &str, section: Section) -> bool {
        let Some(g) = self.records.get(record).and_then(|r| r.gens.get(&section)) else { return false };
        g.holders.iter().any(|h| self.level_of(h, record) < section.level())
    }

    /// The device heads of `member` as this reader knows them.
    pub fn cutoff_for(&self, member: &str) -> Cutoff {
        self.devices.iter().filter(|(_, a)| a.as_str() == member).filter_map(|(d, _)| self.heads.get(d).map(|h| (d.clone(), h.seq))).collect()
    }
}

/* ---------- verification ---------- */

/// Entries that passed the storage checks, in replay order.
pub struct Verified {
    /// The vault's id, from `vault.json`.
    pub vault: String,
    pub entries: Vec<Entry>,
    /// Entry hash -> device -> the last of its entries this entry comes after.
    pub past: HashMap<String, BTreeMap<String, u64>>,
    pub heads: BTreeMap<String, Head>,
    pub devices: BTreeMap<String, String>,
    pub problems: Vec<Problem>,
}

/// Checks everything in the folder against itself and against the heads this client remembers.
/// `vault` is the id every entry must name, `root` the creator's key id, `now` this device's time.
pub fn verify_all(scan: Scan, known: &BTreeMap<String, Head>, verifier: &mut log::Verifier, vault: &str, root: &str, now: u64) -> Verified {
    let mut problems = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();
    let mut heads = BTreeMap::new();
    let mut devices = BTreeMap::new();
    // Device -> seq -> hash of its valid entries.
    let mut index: BTreeMap<String, BTreeMap<u64, String>> = BTreeMap::new();
    // Device -> its first entry dated too far ahead: it and what follows wait for their time.
    let mut held: BTreeMap<String, u64> = BTreeMap::new();
    let latest_allowed = now.saturating_add(log::MAX_SKEW_MS);

    // Each device's chain; stop a device at its first gap or bad entry.
    for (device, files) in scan.logs {
        let mut expected_seq = 1;
        let mut prev: Option<String> = None;
        let mut author: Option<String> = None;
        for (seq, bytes) in files {
            let who = author.clone().unwrap_or_default();
            if seq != expected_seq {
                problems.push(Problem::Missing { device: device.clone(), author: who, seq: expected_seq });
                break;
            }
            let e = match verifier.verify(&bytes) {
                Ok(e) => e,
                Err(why) => {
                    problems.push(Problem::Rejected { device: device.clone(), author: who, seq, reason: why });
                    break;
                }
            };
            if e.body.device != device || e.body.seq != seq || e.body.prev != prev || author.as_ref().is_some_and(|a| a != &e.body.author) {
                problems.push(Problem::Rejected { device: device.clone(), author: e.body.author.clone(), seq, reason: "broken chain".into() });
                break;
            }
            if e.body.vault != vault {
                problems.push(Problem::Rejected { device: device.clone(), author: e.body.author.clone(), seq, reason: "from another vault".into() });
                break;
            }
            if e.body.hlc.ms > latest_allowed {
                problems.push(Problem::Rejected { device: device.clone(), author: e.body.author.clone(), seq, reason: "dated ahead of this device's clock".into() });
                held.insert(device.clone(), seq);
                break;
            }
            author = Some(e.body.author.clone());
            prev = Some(e.hash.clone());
            devices.insert(device.clone(), e.body.author.clone());
            heads.insert(device.clone(), Head { seq, hash: e.hash.clone() });
            index.entry(device.clone()).or_default().insert(seq, e.hash.clone());
            expected_seq += 1;
            entries.push(e);
        }
    }
    let author_of = |d: &str| devices.get(d).cloned().unwrap_or_default();
    let waiting = |d: &str, seq: u64| held.get(d).is_some_and(|&from| seq >= from);

    // Stray files. A valid entry stored under another name is a second version if it differs.
    for x in scan.extras {
        if let (Some(device), Some(bytes)) = (&x.device, &x.bytes)
            && let Ok(e) = verifier.verify(bytes)
            && &e.body.device == device
        {
            match index.get(device).and_then(|m| m.get(&e.body.seq)) {
                Some(h) if *h == e.hash => continue,
                Some(_) => {
                    problems.push(Problem::Forked { device: device.clone(), author: e.body.author.clone(), seq: e.body.seq });
                    continue;
                }
                None => {}
            }
        }
        if !x.debris {
            problems.push(Problem::UnknownFile { path: x.path });
        }
    }

    // What others had read must still be here, byte for byte.
    let mut refs = BTreeSet::new();
    for e in &entries {
        for (d, h) in &e.body.seen {
            if d != &e.body.device {
                refs.insert((d.clone(), h.seq, h.hash.clone()));
            }
        }
    }
    let check = |d: &str, h: &Head, gone: fn(String, String, u64) -> Problem, problems: &mut Vec<Problem>| match index.get(d).and_then(|m| m.get(&h.seq)) {
        Some(hash) if *hash == h.hash => {}
        Some(_) => problems.push(Problem::Forked { device: d.to_string(), author: author_of(d), seq: h.seq }),
        None if waiting(d, h.seq) => {}
        None => problems.push(gone(d.to_string(), author_of(d), h.seq)),
    };
    for (d, seq, hash) in refs {
        check(&d, &Head { seq, hash }, |device, author, seq| Problem::Missing { device, author, seq }, &mut problems);
    }
    for (d, h) in known {
        check(d, h, |device, author, seq| Problem::RolledBack { device, author, seq }, &mut problems);
    }

    let mut seen = HashSet::new();
    problems.retain(|p| seen.insert(format!("{p:?}")));
    let (entries, past) = causal_order(entries, &index, root);
    Verified { vault: vault.to_string(), entries, past, heads, devices, problems }
}

/// Puts every entry after the ones it refers to (its device's previous entry, the heads it
/// had read, and the vault's first entry), otherwise in HLC order, and works out what each
/// entry had read directly or through the entries it refers to. An entry dated before
/// something it refers to is placed after it all the same.
fn causal_order(entries: Vec<Entry>, index: &BTreeMap<String, BTreeMap<u64, String>>, root: &str) -> (Vec<Entry>, HashMap<String, BTreeMap<String, u64>>) {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let n = entries.len();
    let at: HashMap<(&str, u64), usize> = entries.iter().enumerate().map(|(i, e)| ((e.body.device.as_str(), e.body.seq), i)).collect();
    // The creator's first entry starts the vault: everything else comes after it.
    let genesis = entries.iter().enumerate().filter(|(_, e)| e.body.author == root && e.body.seq == 1).min_by(|(_, a), (_, b)| (a.body.hlc, &a.body.device).cmp(&(b.body.hlc, &b.body.device))).map(|(i, _)| i);
    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, e) in entries.iter().enumerate() {
        let b = &e.body;
        if b.seq > 1
            && let Some(&p) = at.get(&(b.device.as_str(), b.seq - 1))
        {
            deps[i].push(p);
        }
        for (d, h) in &b.seen {
            if d == &b.device || index.get(d).and_then(|m| m.get(&h.seq)) != Some(&h.hash) {
                continue;
            }
            if let Some(&j) = at.get(&(d.as_str(), h.seq)) {
                deps[i].push(j);
            }
        }
        if let Some(g) = genesis
            && g != i
        {
            deps[i].push(g);
        }
        deps[i].sort_unstable();
        deps[i].dedup();
    }
    let mut waiting_on: Vec<usize> = deps.iter().map(Vec::len).collect();
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, ds) in deps.iter().enumerate() {
        for &d in ds {
            dependents[d].push(i);
        }
    }
    let key = |i: usize| {
        let b = &entries[i].body;
        Reverse((b.hlc, b.author.clone(), b.device.clone(), b.seq, i))
    };
    let mut ready: BinaryHeap<_> = (0..n).filter(|&i| waiting_on[i] == 0).map(key).collect();
    let mut order = Vec::with_capacity(n);
    while let Some(Reverse((.., i))) = ready.pop() {
        order.push(i);
        for &j in &dependents[i] {
            waiting_on[j] -= 1;
            if waiting_on[j] == 0 {
                ready.push(key(j));
            }
        }
    }
    // References can't form a loop (each names the hash of what it refers to), but if they
    // ever did, what is left follows in HLC order.
    if order.len() < n {
        let placed: HashSet<usize> = order.iter().copied().collect();
        let mut rest: Vec<usize> = (0..n).filter(|i| !placed.contains(i)).collect();
        rest.sort_by_key(|&i| key(i).0);
        order.extend(rest);
    }

    let mut past_of: Vec<Option<BTreeMap<String, u64>>> = vec![None; n];
    for &i in &order {
        let mut p: BTreeMap<String, u64> = BTreeMap::new();
        for &d in &deps[i] {
            let Some(dp) = &past_of[d] else { continue };
            for (dev, s) in dp {
                let v = p.entry(dev.clone()).or_default();
                *v = (*v).max(*s);
            }
            let db = &entries[d].body;
            let v = p.entry(db.device.clone()).or_default();
            *v = (*v).max(db.seq);
        }
        past_of[i] = Some(p);
    }
    let mut slots: Vec<Option<Entry>> = entries.into_iter().map(Some).collect();
    let mut past = HashMap::with_capacity(n);
    let mut out = Vec::with_capacity(n);
    for i in order {
        let e = slots[i].take().expect("each entry placed once");
        past.insert(e.hash.clone(), past_of[i].take().unwrap_or_default());
        out.push(e);
    }
    (out, past)
}

/* ---------- replay ---------- */

/// Keys from drops, cached per entry hash: opening a drop costs an X25519 operation.
pub type DropCache = HashMap<String, Vec<Key>>;

/// What a replay went through, to go on from when only new entries come in.
#[derive(Clone, Default)]
pub struct Replayed {
    /// Hashes of the entries replayed, in replay order.
    order: Vec<String>,
    excluded: Exclusions,
    /// How many of `state.problems` came from verification; the rest came from replay.
    verify_problems: usize,
}

fn covered(new: &Exclusions, old: &Exclusions) -> bool {
    new.keys().all(|k| old.contains_key(k))
}

/// Rebuilds state from every entry. `root` is the trusted creator key id.
pub fn replay(v: &Verified, root: &str, me: &Identity, drops: &mut DropCache) -> (State, Replayed) {
    let mut excluded = Exclusions::new();
    loop {
        let st = replay_once(v, root, me, drops, &excluded);
        if covered(&st.exclude, &excluded) {
            return (st, Replayed { order: v.entries.iter().map(|e| e.hash.clone()).collect(), excluded, verify_problems: v.problems.len() });
        }
        excluded.extend(st.exclude);
    }
}

/// Rebuilds state as if the entries in `skip` had never been written, for looking back.
/// Keys they hand over still count, so later entries stay readable.
pub fn replay_without(v: &Verified, root: &str, me: &Identity, drops: &mut DropCache, skip: &HashSet<String>) -> State {
    let mut excluded: Exclusions = skip.iter().map(|h| (h.clone(), "left out")).collect();
    loop {
        let st = replay_once(v, root, me, drops, &excluded);
        if covered(&st.exclude, &excluded) {
            return st;
        }
        excluded.extend(st.exclude);
    }
}

/// Goes on from an earlier replay when the storage only added entries placed after
/// the ones replayed before. Anything else replays everything: entries placed among
/// older ones, keys that may open entries unreadable so far, and a change that
/// makes earlier entries count differently.
pub fn replay_from(prev: Option<(State, &Replayed)>, v: &Verified, root: &str, me: &Identity, drops: &mut DropCache) -> (State, Replayed) {
    let Some((mut st, prev)) = prev else { return replay(v, root, me, drops) };
    let n = prev.order.len();
    if v.entries.len() < n || !v.entries[..n].iter().map(|e| &e.hash).eq(prev.order.iter()) {
        return replay(v, root, me, drops);
    }
    let new = &v.entries[n..];
    let mut fresh_keys = false;
    for e in new {
        for k in keys_in(e, me, drops) {
            fresh_keys |= st.keys.insert(log::key_id(&k), k).is_none();
        }
    }
    if fresh_keys && st.unreadable > 0 {
        return replay(v, root, me, drops);
    }
    st.heads = v.heads.clone();
    st.devices = v.devices.clone();
    let from_replay = st.problems.split_off(prev.verify_problems.min(st.problems.len()));
    st.problems = v.problems.clone();
    st.problems.extend(from_replay);
    for e in new {
        apply_entry(&mut st, e, v, root, &prev.excluded);
    }
    if !covered(&st.exclude, &prev.excluded) {
        return replay(v, root, me, drops);
    }
    finish(&mut st, v);
    (st, Replayed { order: v.entries.iter().map(|e| e.hash.clone()).collect(), excluded: prev.excluded.clone(), verify_problems: v.problems.len() })
}

/// Keys an entry hands to this reader (opening a drop is cached per entry).
fn keys_in(e: &Entry, me: &Identity, drops: &mut DropCache) -> Vec<Key> {
    drops
        .entry(e.hash.clone())
        .or_insert_with(|| e.body.parts.iter().filter_map(|p| if let Part::Drop { ct } = p { log::open_drop(ct, me) } else { None }).flatten().collect())
        .clone()
}

fn replay_once(v: &Verified, root: &str, me: &Identity, drops: &mut DropCache, excluded: &Exclusions) -> State {
    let mut st = State { vault: v.vault.clone(), heads: v.heads.clone(), devices: v.devices.clone(), problems: v.problems.clone(), ..Default::default() };

    // Keys handed to us open whatever they encrypt; which key belongs to which team epoch
    // or record section is decided by the announcements replayed below.
    for e in &v.entries {
        for k in keys_in(e, me, drops) {
            st.keys.insert(log::key_id(&k), k);
        }
    }
    for e in &v.entries {
        apply_entry(&mut st, e, v, root, excluded);
    }
    finish(&mut st, v);
    st
}

/// What this reader has read, once everything is replayed. Devices of people who were never
/// members are left out of it: their entries are reported, never referred to by this
/// reader's own entries, and don't move its clock.
fn finish(st: &mut State, v: &Verified) {
    // One line per entry and reason, however many of its changes it covers.
    let mut once = HashSet::new();
    st.problems.retain(|p| once.insert(format!("{p:?}")));
    if st.personal.is_some() {
        let strangers: Vec<String> = st.devices.iter().filter(|(_, a)| !st.members.contains_key(*a) && !st.former.contains_key(*a)).map(|(d, _)| d.clone()).collect();
        for d in strangers {
            st.heads.remove(&d);
            st.devices.remove(&d);
            st.last_at.remove(&d);
        }
    }
    st.latest = v.entries.iter().filter(|e| st.heads.contains_key(&e.body.device)).map(|e| e.body.hlc).max().unwrap_or_default();
}

/// Applies one entry's changes, each checked against its author's rights at this point.
fn apply_entry(st: &mut State, e: &Entry, v: &Verified, root: &str, excluded: &Exclusions) {
    let b = &e.body;
    let reject_entry = |st: &mut State, why: &str| {
        st.problems.push(Problem::Rejected { device: b.device.clone(), author: b.author.clone(), seq: b.seq, reason: why.into() });
        st.rejected.insert(e.hash.clone());
    };
    if let Some(why) = excluded.get(&e.hash) {
        reject_entry(st, why);
        return;
    }
    let version = Version::from(b, v.past.get(&e.hash));
    let bootstrapping = st.members.is_empty() && st.epoch.is_none() && b.author == root;
    // Once the member list is known, an entry counts only from a member who had read
    // the change that made them one.
    if st.personal.is_some() {
        match st.member_since.get(&b.author) {
            None => {
                reject_entry(st, "not a member");
                return;
            }
            Some(since) if !version.knows(since) => {
                reject_entry(st, "relies on a change its author had not read");
                return;
            }
            Some(_) => {}
        }
    }
    st.last_at.insert(b.device.clone(), b.hlc);
    let mut ctx = Ctx { bootstrapping, hash: e.hash.clone(), created: HashSet::new(), needs: Vec::new() };
    for (pi, part) in b.parts.iter().enumerate() {
        let Part::Data { kid, ct } = part else { continue };
        let Some(key) = st.keys.get(kid).copied() else {
            st.unreadable += 1;
            continue;
        };
        let reject = |st: &mut State, oi: usize, why: &str| {
            st.problems.push(Problem::Rejected { device: b.device.clone(), author: b.author.clone(), seq: b.seq, reason: why.into() });
            st.rejected_ops.insert((e.hash.clone(), pi, oi));
        };
        let Some(plain) = log::open_data(&key, kid, ct) else {
            reject(st, 0, "undecryptable");
            continue;
        };
        let Ok(payload) = serde_json::from_slice::<Payload>(&plain) else {
            reject(st, 0, "unreadable changes");
            continue;
        };
        match payload {
            Payload::Team { ops } => {
                for (oi, op) in ops.into_iter().enumerate() {
                    if let Err(why) = apply_team(st, op, &version, &mut ctx) {
                        reject(st, oi, why);
                    }
                }
            }
            Payload::Record { record, section, ops } => {
                if let Err(why) = claim(st, &record, &ops, &version, &ctx) {
                    for oi in 0..ops.len().max(1) {
                        reject(st, oi, why);
                    }
                    continue;
                }
                for (oi, op) in ops.into_iter().enumerate() {
                    if let Err(why) = apply_record(st, &record, section, op, &version, &mut ctx) {
                        reject(st, oi, why);
                    }
                }
            }
        }
    }
    if !ctx.needs.is_empty() {
        st.applied.push(Applied { hash: e.hash.clone(), author: b.author.clone(), device: b.device.clone(), seq: b.seq, needs: ctx.needs });
    }
}

/// A record id belongs to the entry that created it. Creating it again (announcing its first
/// meta key) is refused once the record was seen; done by another member without having seen
/// it, it sets the record aside, since the two can't be told apart.
fn claim(st: &mut State, rid: &str, ops: &[RecordOp], v: &Version, ctx: &Ctx) -> Result<(), &'static str> {
    let Some(rec) = st.records.get_mut(rid).filter(|r| r.coll.is_some()) else { return Ok(()) };
    if rec.contested {
        return Err("record created twice");
    }
    let creates = ops.iter().any(|op| matches!(op, RecordOp::Rotate { section: Section::Meta, generation: 1, .. }));
    if !creates || ctx.created.contains(rid) {
        return Ok(());
    }
    match rec.created.clone() {
        Some(first) if v.has_seen(&first) => Err("record already exists"),
        Some(first) if first.author != v.author => {
            rec.contested = true;
            // Both creations are named: either could be the copy.
            st.problems.push(Problem::Rejected { device: first.device, author: first.author, seq: first.seq, reason: "record created twice".into() });
            Err("record created twice")
        }
        // The same person on two devices at once: the second write is an edit, as it always was.
        _ => Ok(()),
    }
}

struct Ctx {
    bootstrapping: bool,
    /// The entry being applied.
    hash: String,
    /// Records created by this entry: their creator sets the first access list.
    created: HashSet<String>,
    needs: Vec<Need>,
}

/// Records that the entry relies on `need`, which its author must have read the source of.
fn rely(st: &State, v: &Version, ctx: &mut Ctx, need: Need) -> Result<(), &'static str> {
    let since = match &need {
        Need::Member => st.member_since.get(&v.author),
        Need::Role(_) => st.role_since.get(&v.author),
        Need::Level(rid, _) => st.records.get(rid).and_then(|r| r.acl_since.get(&v.author)),
    };
    if since.is_some_and(|s| !v.knows(s)) {
        return Err("relies on a change its author had not read");
    }
    ctx.needs.push(need);
    Ok(())
}

/// After `target` lost rights: their entries the person restricting them had not read
/// (`v`'s past, whatever cutoff the entry names) are judged with the reduced rights.
fn restrict(st: &mut State, target: &str, v: &Version, still: impl Fn(&Need) -> bool) {
    let late: Vec<String> = st
        .applied
        .iter()
        .filter(|a| a.author == target && a.seq > v.seen.get(&a.device).copied().unwrap_or(0) && a.needs.iter().any(|n| !still(n)))
        .map(|a| a.hash.clone())
        .collect();
    for h in late {
        st.exclude.insert(h, "written after losing access");
    }
}

/// Only owners take rights from admins. A member made an admin by someone who had not seen
/// an admin's restriction of them is restricted by an admin after all: that restriction is undone.
fn promoted(st: &mut State, target: &str, v: &Version) {
    let undone: Vec<String> = st.restrictions.iter().filter(|r| r.target == target && !v.knows(&r.version)).map(|r| r.hash.clone()).collect();
    for h in undone {
        st.exclude.insert(h, "restricted an admin");
    }
}

/// Remembers a restriction by someone who is not an owner, in case its target turns out to
/// have been made an admin meanwhile.
fn note_restriction(st: &mut State, author_role: Role, target: &str, v: &Version, ctx: &Ctx) {
    if author_role != Role::Owner {
        st.restrictions.push(Restriction { hash: ctx.hash.clone(), target: target.to_string(), version: v.clone() });
    }
}

/// The next generation after `current`: exactly one more, so nobody can use up the numbers.
fn next_generation(current: Option<u32>, generation: u32) -> Result<(), &'static str> {
    match current {
        None if generation == 1 => Ok(()),
        Some(g) if g.checked_add(1) == Some(generation) => Ok(()),
        _ => Err("old key generation"),
    }
}

fn apply_team(st: &mut State, op: TeamOp, v: &Version, ctx: &mut Ctx) -> Result<(), &'static str> {
    let author_role = st.role_of(&v.author);
    let at = v.hlc.ms;
    let log = |st: &mut State, what: ActivityKind| st.activity.push(Activity { author: v.author.clone(), at, what });

    match op {
        TeamOp::Genesis { name, members, personal } => {
            if !ctx.bootstrapping || !st.members.is_empty() {
                return Err("genesis from someone other than the creator");
            }
            if !members.iter().all(member_id_matches) {
                return Err("member id does not match its Detour ID");
            }
            if !members.iter().any(|m| m.id == v.author && m.role == Role::Owner) {
                return Err("creator is not an owner");
            }
            st.name = name;
            st.personal = Some(personal.unwrap_or(members.len() == 1));
            for m in members {
                st.former.insert(m.id.clone(), m.name.clone());
                st.member_since.insert(m.id.clone(), v.clone());
                st.role_since.insert(m.id.clone(), v.clone());
                st.members.insert(m.id.clone(), m);
            }
            log(st, ActivityKind::Created);
        }
        TeamOp::Epoch { epoch, kid, holders, proof } => {
            let first = st.epoch.is_none() && ctx.bootstrapping;
            if !first && !author_role.is_some_and(Role::can_manage) {
                return Err("team key from a non-admin");
            }
            next_generation(st.epoch.as_ref().map(|g| g.generation), epoch)?;
            if !first {
                rely(st, v, ctx, Need::Role(Role::Admin))?;
            }
            *st.kid_uses.entry(kid.clone()).or_default() += 1;
            let g = Gen { generation: epoch, kid, holders: holders.into_iter().collect(), proof };
            st.epoch_history.push(g.clone());
            st.epoch = Some(g);
        }
        TeamOp::Rename { name } => {
            if !author_role.is_some_and(Role::can_manage) {
                return Err("rename by a non-admin");
            }
            rely(st, v, ctx, Need::Role(Role::Admin))?;
            st.name = name.clone();
            log(st, ActivityKind::Renamed { name });
        }
        TeamOp::MemberPut { member, cutoff: _ } => {
            let author = author_role.ok_or("change by a non-member")?;
            if !member_id_matches(&member) {
                return Err("member id does not match its Detour ID");
            }
            let existing = st.members.get(&member.id).cloned();
            if member.recovery != existing.as_ref().is_some_and(|m| m.recovery) {
                return Err("recovery flag changed");
            }
            // Admins manage members; only owners touch owners and admins.
            let privileged = member.role.can_manage() || existing.as_ref().is_some_and(|m| m.role.can_manage());
            if !author.can_manage() || (privileged && author != Role::Owner) {
                return Err("not allowed to change this member");
            }
            let owners_left = st.members.values().filter(|m| m.role == Role::Owner && m.id != member.id).count();
            if existing.as_ref().is_some_and(|m| m.role == Role::Owner) && member.role != Role::Owner && owners_left == 0 {
                return Err("cannot demote the last owner");
            }
            rely(st, v, ctx, Need::Role(if privileged { Role::Owner } else { Role::Admin }))?;
            let name = member.name.clone();
            let id = member.id.clone();
            let new_role = member.role;
            st.former.insert(id.clone(), name.clone());
            st.members.insert(id.clone(), member);
            if existing.as_ref().is_none_or(|m| m.role != new_role) {
                st.role_since.insert(id.clone(), v.clone());
            }
            if new_role.can_manage() && existing.as_ref().is_none_or(|m| !m.role.can_manage()) {
                promoted(st, &id, v);
            }
            match existing {
                None => {
                    st.member_since.insert(id.clone(), v.clone());
                    // A new member gets the current team key in the same entry.
                    if let Some(g) = st.epoch.as_mut() {
                        g.holders.insert(id);
                    }
                    log(st, ActivityKind::MemberAdded { member: name });
                }
                Some(old) => {
                    if !new_role.at_least(old.role) {
                        restrict(st, &id, v, |n| !matches!(n, Need::Role(min) if !new_role.at_least(*min)));
                    }
                    log(st, ActivityKind::MemberChanged { member: name });
                }
            }
        }
        TeamOp::MemberRemove { id, cutoff: _ } => {
            let author = author_role.ok_or("change by a non-member")?;
            let target = st.members.get(&id).cloned().ok_or("removing a non-member")?;
            if !author.can_manage() || (target.role.can_manage() && author != Role::Owner) {
                return Err("not allowed to remove this member");
            }
            let owners_left = st.members.values().filter(|m| m.role == Role::Owner && m.id != id).count();
            if target.role == Role::Owner && owners_left == 0 {
                return Err("cannot remove the last owner");
            }
            rely(st, v, ctx, Need::Role(if target.role.can_manage() { Role::Owner } else { Role::Admin }))?;
            note_restriction(st, author, &id, v, ctx);
            st.former.insert(id.clone(), target.name.clone());
            st.members.remove(&id);
            st.member_since.remove(&id);
            st.role_since.remove(&id);
            // Coming back later starts from no access at all.
            for r in st.records.values_mut() {
                r.acl.remove(&id);
                r.acl_since.remove(&id);
            }
            restrict(st, &id, v, |_| false);
            log(st, ActivityKind::MemberRemoved { member: target.name });
        }
        TeamOp::Share { member, epoch } => {
            author_role.ok_or("change by a non-member")?;
            if !st.members.contains_key(&member) {
                return Err("team key for a non-member");
            }
            rely(st, v, ctx, Need::Member)?;
            if let Some(g) = st.epoch.as_mut().filter(|g| g.generation == epoch) {
                g.holders.insert(member);
            }
        }
    }
    Ok(())
}

fn member_id_matches(m: &Member) -> bool {
    PublicIdentity::parse(&m.detour_id).is_ok_and(|p| p.key_id() == m.id)
}

fn apply_record(st: &mut State, rid: &str, section: Section, op: RecordOp, v: &Version, ctx: &mut Ctx) -> Result<(), &'static str> {
    let author = v.author.as_str();
    let role = st.role_of(author).ok_or("change by a non-member")?;
    let at = v.hlc.ms;
    let creating_entry = ctx.created.contains(rid);
    if section == Section::Secret && !matches!(op, RecordOp::Set { .. }) {
        return Err("only values belong in the secret section");
    }
    let my_level = st.level_of(author, rid);

    match op {
        RecordOp::Set { coll, fields } => {
            if fields.keys().any(|f| coll.is_secret_field(f) != (section == Section::Secret)) {
                return Err("field in the wrong section");
            }
            let creating = st.records.get(rid).is_none_or(|r| r.coll.is_none());
            if creating {
                if section != Section::Meta {
                    return Err("secret for a record that does not exist");
                }
                rely(st, v, ctx, Need::Member)?;
                let rec = st.records.entry(rid.to_string()).or_default();
                rec.coll = Some(coll);
                rec.creator = Some(author.to_string());
                rec.created = Some(v.clone());
                rec.acl.insert(author.to_string(), Level::Edit);
                rec.acl_since.insert(author.to_string(), v.clone());
                ctx.created.insert(rid.to_string());
            } else {
                if st.records.get(rid).and_then(|r| r.coll) != Some(coll) {
                    return Err("record type changed");
                }
                if my_level < Level::Edit {
                    return Err("edit without access");
                }
                rely(st, v, ctx, Need::Level(rid.to_string(), Level::Edit))?;
            }
            let rec = st.records.get_mut(rid).expect("created or checked above");
            let was_new = creating || rec.is_deleted();
            // An edit made after seeing the delete brings the record back.
            if rec.deleted.as_ref().is_some_and(|d| v.has_seen(d)) {
                rec.deleted = None;
            }
            for (field, value) in fields {
                let cs = rec.fields.entry(field).or_default();
                cs.retain(|c| !v.has_seen(&c.version));
                cs.push(Contender { value, version: v.clone() });
            }
            let (id, name) = (rid.to_string(), rec.name());
            let what = match section {
                Section::Secret => ActivityKind::SecretChanged { coll, id, name },
                Section::Meta if was_new => ActivityKind::Added { coll, id, name },
                Section::Meta => ActivityKind::Changed { coll, id, name },
            };
            // Values set while creating are part of "added".
            if !(section == Section::Secret && creating_entry) {
                st.activity.push(Activity { author: author.to_string(), at, what });
            }
        }
        RecordOp::Delete => {
            if !st.records.get(rid).is_some_and(|r| r.coll.is_some()) {
                return Err("unknown record");
            }
            if my_level < Level::Edit {
                return Err("delete without access");
            }
            rely(st, v, ctx, Need::Level(rid.to_string(), Level::Edit))?;
            let rec = st.records.get_mut(rid).expect("checked above");
            // Values are kept (hidden while deleted) so an undo or "keep" can restore them.
            rec.deleted = Some(v.clone());
            let (coll, name) = (rec.coll.unwrap(), rec.name());
            st.activity.push(Activity { author: author.to_string(), at, what: ActivityKind::Deleted { coll, id: rid.to_string(), name } });
        }
        RecordOp::Grant { member, level, cutoff: _ } => {
            let rec = st.records.get(rid).filter(|r| r.coll.is_some()).ok_or("unknown record")?;
            let coll = rec.coll.unwrap();
            let level = level.normalize(coll);
            let target_role = st.role_of(&member).ok_or("access for a non-member")?;
            let current = st.level_of(&member, rid);
            let by_creator = creating_entry && rec.creator.as_deref() == Some(author);
            if by_creator {
                rely(st, v, ctx, Need::Member)?;
            } else {
                if !role.can_manage() {
                    return Err("access changed by a non-admin");
                }
                let reach = level.max(current);
                if my_level < reach {
                    return Err("access beyond the granter's own");
                }
                let restricting_admin = level < current && target_role.can_manage();
                if restricting_admin && role != Role::Owner {
                    return Err("only owners restrict admins");
                }
                rely(st, v, ctx, Need::Role(if restricting_admin { Role::Owner } else { Role::Admin }))?;
                rely(st, v, ctx, Need::Level(rid.to_string(), reach))?;
                if level < current {
                    note_restriction(st, role, &member, v, ctx);
                }
            }
            let rec = st.records.get_mut(rid).expect("checked above");
            if level == Level::None {
                rec.acl.remove(&member);
                rec.acl_since.remove(&member);
            } else {
                rec.acl.insert(member.clone(), level);
                if level != current {
                    rec.acl_since.insert(member.clone(), v.clone());
                }
            }
            // A grant comes with the current keys up to its level.
            for (s, g) in rec.gens.iter_mut() {
                if level >= s.level() {
                    g.holders.insert(member.clone());
                }
            }
            let name = rec.name();
            if level < current {
                let rid_owned = rid.to_string();
                restrict(st, &member, v, |n| !matches!(n, Need::Level(r, min) if *r == rid_owned && level < *min));
            }
            if !by_creator {
                let who = st.member_name(&member);
                st.activity.push(Activity { author: author.to_string(), at, what: ActivityKind::AccessChanged { coll, id: rid.to_string(), name, member: who, level } });
            }
        }
        RecordOp::Rotate { section: s, generation, kid, holders, proof } => {
            let rec = st.records.get(rid).filter(|r| r.coll.is_some()).ok_or("unknown record")?;
            let by_creator = creating_entry && rec.creator.as_deref() == Some(author);
            let allowed = by_creator || my_level >= Level::Edit || (role.can_manage() && my_level >= s.level());
            if !allowed {
                return Err("key change without access");
            }
            next_generation(rec.gens.get(&s).map(|g| g.generation), generation)?;
            rely(st, v, ctx, if by_creator { Need::Member } else { Need::Level(rid.to_string(), s.level()) })?;
            *st.kid_uses.entry(kid.clone()).or_default() += 1;
            let rec = st.records.get_mut(rid).expect("checked above");
            let g = Gen { generation, kid, holders: holders.into_iter().collect(), proof };
            rec.history.entry(s).or_default().push(g.clone());
            rec.gens.insert(s, g);
        }
        RecordOp::Share { member, section: s, generation } => {
            if my_level < s.level() {
                return Err("sharing a key without access");
            }
            if st.level_of(&member, rid) < s.level() {
                return Err("key for someone without access");
            }
            rely(st, v, ctx, Need::Level(rid.to_string(), s.level()))?;
            if let Some(g) = st.records.get_mut(rid).and_then(|r| r.gens.get_mut(&s)).filter(|g| g.generation == generation) {
                g.holders.insert(member);
            }
        }
    }
    Ok(())
}
