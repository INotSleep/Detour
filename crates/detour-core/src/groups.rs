//! Groups inside groups. A group's name is its whole path, `ORG 1 / Firewalls / External`: a
//! version that doesn't know groups inside groups shows it as one group with a long name, and
//! every import from other clients has written folders this way from the start.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::model::{Group, GroupPrefs};

/// Between the names of a path. A slash without spaces is part of a name (`TCP/IP`).
pub const SEPARATOR: &str = " / ";

/// A group and those it is in, from the nearest: `a / b / c`, `a / b`, `a`. Nothing for no group.
pub fn up(name: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(name).filter(|n| !n.is_empty()), |n| n.rsplit_once(SEPARATOR).map(|(above, _)| above).filter(|n| !n.is_empty()))
}

/// The group a group is in; nothing at the top.
pub fn parent(name: &str) -> &str {
    up(name).nth(1).unwrap_or_default()
}

/// A group's own name, without those it is in.
pub fn leaf(name: &str) -> &str {
    let above = parent(name);
    if above.is_empty() { name } else { &name[above.len() + SEPARATOR.len()..] }
}

/// The name of the group `leaf` in `parent`.
pub fn joined(parent: &str, leaf: &str) -> String {
    if parent.is_empty() { leaf.to_string() } else { format!("{parent}{SEPARATOR}{leaf}") }
}

/// Whether `name` is `group` or a group inside it.
pub fn within(name: &str, group: &str) -> bool {
    name.strip_prefix(group).is_some_and(|rest| rest.is_empty() || rest.starts_with(SEPARATOR))
}

/// `name` after the group `from` became `to`.
pub fn rebased(name: &str, from: &str, to: &str) -> String {
    if within(name, from) { format!("{to}{}", &name[from.len()..]) } else { name.to_string() }
}

/// A path as typed, tidied: no empty names in it, one space around each slash that parts them.
pub fn clean(typed: &str) -> String {
    let mut names = vec![String::new()];
    let chars: Vec<char> = typed.trim().chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let apart = |at: Option<&char>| at.is_none_or(|c| c.is_whitespace());
        // At an end a slash parts nothing from something: it is dropped the same way.
        if *c == '/' && chars.len() > 1 && apart(i.checked_sub(1).and_then(|p| chars.get(p))) && apart(chars.get(i + 1)) {
            names.push(String::new());
        } else {
            names.last_mut().expect("never empty").push(*c);
        }
    }
    names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(SEPARATOR)
}

/// Whether there is such a group: named, or only groups inside it are. Case aside, as people read names.
pub fn exists<'a>(names: impl IntoIterator<Item = &'a str>, name: &str) -> bool {
    let name = name.to_lowercase();
    names.into_iter().any(|n| within(&n.to_lowercase(), &name))
}

/// The new names of the groups inside `name` when it is removed: they move one level up. One that
/// has a namesake there gets a number: joined with it, its hosts would log in the way of the other.
pub fn lifted(names: &[String], name: &str) -> HashMap<String, String> {
    let above = parent(name);
    let rest: Vec<&str> = names.iter().map(String::as_str).filter(|n| !within(n, name)).collect();
    // The groups right inside it, and where they go.
    let mut moved: Vec<(&str, String)> = Vec::new();
    let mut out = HashMap::new();
    for n in names.iter().filter(|n| within(n, name) && *n != name) {
        let child = up(n).find(|g| parent(g) == name).unwrap_or(n);
        if !moved.iter().any(|(c, _)| *c == child) {
            let to = joined(above, leaf(child));
            let taken = |free: &str| exists(rest.iter().copied().chain(moved.iter().map(|(_, t)| t.as_str())), free);
            let free = std::iter::once(to.clone()).chain((2..).map(|i| format!("{to} {i}"))).find(|f| !taken(f)).expect("there is always a number");
            moved.push((child, free));
        }
        let (child, to) = moved.iter().find(|(c, _)| *c == child).expect("just added");
        out.insert(n.clone(), rebased(n, child, to));
    }
    out
}

/// A group in the tree of groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    /// How many groups it is inside.
    pub depth: usize,
    /// Only groups inside it name it: it has no hosts or record of its own.
    pub implied: bool,
}

/// Groups as a tree, each followed by those inside it; of one level, in the order they are listed.
pub fn tree(listed: &[String]) -> Vec<Branch> {
    // A group stands where it is listed; one that isn't, where the first group inside it is.
    let mut place: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, n) in listed.iter().enumerate() {
        for above in up(n) {
            place.entry(above).or_insert(i);
        }
    }
    for (i, n) in listed.iter().enumerate() {
        place.insert(n, i);
    }
    fn add(out: &mut Vec<Branch>, place: &BTreeMap<&str, usize>, listed: &[String], of: &str, depth: usize) {
        let mut inside: Vec<(&str, usize)> = place.iter().filter(|(n, _)| parent(n) == of).map(|(n, i)| (*n, *i)).collect();
        inside.sort_by_key(|(_, i)| *i);
        for (name, _) in inside {
            out.push(Branch { name: name.to_string(), depth, implied: !listed.iter().any(|l| l == name) });
            add(out, place, listed, name, depth + 1);
        }
    }
    let mut out = Vec::new();
    add(&mut out, &place, listed, "", 0);
    out
}

/// Keeps this person's own settings of groups (`<vault>/team:<name>`) with their groups when
/// those are renamed, here or by someone else: settings remember their group's record and go to
/// its new name. They stay where they are while the old name is still used, or when the new one
/// has settings already. True when something changed.
pub fn follow(prefs: &mut BTreeMap<String, GroupPrefs>, vault: &str, groups: &[Group], hosts: &HashMap<String, String>) -> bool {
    let prefix = format!("{vault}/team:");
    let used = |name: &str| groups.iter().any(|g| g.name == name) || hosts.values().any(|g| g == name);
    let mut changed = false;
    for key in prefs.keys().filter(|k| k.starts_with(&prefix)).cloned().collect::<Vec<_>>() {
        let name = &key[prefix.len()..];
        let Some(p) = prefs.get_mut(&key) else { continue };
        match p.group.as_ref().and_then(|id| groups.iter().find(|g| &g.id == id)) {
            Some(g) if g.name == name => {}
            Some(g) => {
                let to = format!("{prefix}{}", g.name);
                if !g.name.is_empty() && !used(name) && !prefs.contains_key(&to) {
                    let p = prefs.remove(&key).expect("just found");
                    prefs.insert(to, p);
                    changed = true;
                }
            }
            // Not known yet, or its record is gone. Of two groups with one name neither is taken.
            None => {
                let mut named = groups.iter().filter(|g| g.name == name);
                if let (Some(g), None) = (named.next(), named.next()) {
                    p.group = Some(g.id.clone());
                    changed = true;
                }
            }
        }
    }
    changed
}

/// The same for a group without a record, which only its hosts name: it was renamed by this edit
/// when all of them went to one new name and nobody else is there. `before` and `after` are the
/// hosts' groups by id.
pub fn follow_hosts(prefs: &mut BTreeMap<String, GroupPrefs>, vault: &str, groups_before: &[Group], before: &HashMap<String, String>, after: &HashMap<String, String>) -> bool {
    let prefix = format!("{vault}/team:");
    let mut changed = false;
    for key in prefs.keys().filter(|k| k.starts_with(&prefix)).cloned().collect::<Vec<_>>() {
        let name = &key[prefix.len()..];
        let was: HashSet<&String> = before.iter().filter(|(_, g)| *g == name).map(|(id, _)| id).collect();
        let now: HashSet<&String> = was.iter().filter_map(|id| after.get(*id)).collect();
        let [to] = now.into_iter().collect::<Vec<_>>()[..] else { continue };
        let there_before = |n: &str| groups_before.iter().any(|g| g.name == n);
        if to.is_empty()
            || to == name
            || there_before(name)
            || there_before(to)
            || before.values().any(|g| g == to)
            || after.iter().any(|(id, g)| g == name || (g == to && !was.contains(id)))
        {
            continue;
        }
        let to = format!("{prefix}{to}");
        if !prefs.contains_key(&to)
            && let Some(p) = prefs.remove(&key)
        {
            prefs.insert(to, p);
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: &str, name: &str) -> Group {
        Group { id: id.into(), name: name.into(), order: 1.0, proxy_id: None, jump_host_id: None }
    }
    fn hosts(list: &[(&str, &str)]) -> HashMap<String, String> {
        list.iter().map(|(id, g)| (id.to_string(), g.to_string())).collect()
    }
    fn prefs(names: &[&str]) -> BTreeMap<String, GroupPrefs> {
        names.iter().map(|n| (format!("t/team:{n}"), GroupPrefs { user: Some(n.to_string()), ..Default::default() })).collect()
    }
    fn names(p: &BTreeMap<String, GroupPrefs>) -> Vec<&str> {
        p.keys().map(|k| k.strip_prefix("t/team:").unwrap()).collect()
    }

    #[test]
    fn a_path_goes_up_to_its_first_name() {
        assert_eq!(up("a / b / c").collect::<Vec<_>>(), ["a / b / c", "a / b", "a"]);
        assert_eq!(up("TCP/IP").collect::<Vec<_>>(), ["TCP/IP"]);
        assert_eq!(up("").count(), 0);
        assert_eq!(up(" / b").collect::<Vec<_>>(), [" / b"]);
    }

    #[test]
    fn names_of_a_path() {
        assert_eq!((parent("a / b / c"), leaf("a / b / c"), parent("a"), leaf("a")), ("a / b", "c", "", "a"));
        assert!(within("a / b", "a") && within("a", "a") && !within("ab", "a") && !within("a", "a / b"));
        assert_eq!((rebased("a / b", "a", "x / y"), rebased("ab", "a", "x")), ("x / y / b".into(), "ab".into()));
        for (typed, tidy) in [("A / B", "A / B"), (" A  /  B ", "A / B"), ("TCP/IP", "TCP/IP"), ("A /", "A"), ("/ A", "A"), ("A / / B", "A / B"), ("  ", ""), ("A\t/ B", "A / B"), ("/", "/")] {
            assert_eq!(clean(typed), tidy, "{typed:?}");
        }
        assert!(exists(["Work / Prod"], "work") && !exists(["Works"], "work"));
    }

    #[test]
    fn groups_as_a_tree() {
        let shown = |l: &[&str]| tree(&l.iter().map(|n| n.to_string()).collect::<Vec<_>>()).iter().map(|b| format!("{}{}{}", "-".repeat(b.depth), leaf(&b.name), if b.implied { "?" } else { "" })).collect::<Vec<_>>().join(" ");
        assert_eq!(shown(&["A / B", "A / C / D", "Z"]), "A? -B -C? --D Z");
        assert_eq!(shown(&["A / B", "Q", "A", "A / A"]), "Q A -B -A");
        assert_eq!(shown(&["X / 1", "Q", "X / 2"]), "X? -1 -2 Q");
    }

    #[test]
    fn groups_inside_a_removed_one_go_up_and_never_into_a_namesake() {
        let names = |l: &[&str]| l.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let up = lifted(&names(&["a", "a / b", "a / b / c", "ab", "a / d"]), "a");
        assert_eq!(up, [("a / b", "b"), ("a / b / c", "b / c"), ("a / d", "d")].map(|(f, t)| (f.to_string(), t.to_string())).into());
        let up = lifted(&names(&["x / a", "x / a / b", "x / a / b / e", "x / B", "x / b 2 / z"]), "x / a");
        assert_eq!((up["x / a / b"].as_str(), up["x / a / b / e"].as_str()), ("x / b 3", "x / b 3 / e"));
    }

    #[test]
    fn settings_follow_a_renamed_group_and_those_in_it() {
        let mut p = prefs(&["a", "a / b", "other"]);
        let h = hosts(&[("1", "a"), ("2", "a / b")]);
        assert!(follow(&mut p, "t", &[group("g1", "a"), group("g2", "a / b")], &h));
        assert!(!follow(&mut p, "t", &[group("g1", "a"), group("g2", "a / b")], &h));
        let h = hosts(&[("1", "x"), ("2", "x / b")]);
        assert!(follow(&mut p, "t", &[group("g1", "x"), group("g2", "x / b")], &h));
        assert_eq!(names(&p), ["other", "x", "x / b"]);
        assert_eq!(p["t/team:x"].user.as_deref(), Some("a"));
        // Another vault's groups are not these.
        assert!(!follow(&mut p, "u", &[group("g1", "y")], &h));
    }

    #[test]
    fn settings_stay_while_the_old_name_is_used_or_the_new_one_has_its_own() {
        let mut p = prefs(&["a"]);
        follow(&mut p, "t", &[group("g1", "a")], &hosts(&[]));
        assert!(!follow(&mut p, "t", &[group("g1", "x")], &hosts(&[("1", "a")])));
        assert!(!follow(&mut p, "t", &[group("g1", "x"), group("g2", "a")], &hosts(&[])));
        p.extend(prefs(&["x"]));
        follow(&mut p, "t", &[group("g1", "x")], &hosts(&[]));
        assert_eq!((names(&p), p["t/team:x"].user.as_deref()), (vec!["a", "x"], Some("x")));
        // Two groups of one name: neither is taken for the one the settings are for.
        let mut p = prefs(&["a"]);
        assert!(!follow(&mut p, "t", &[group("g1", "a"), group("g2", "a")], &hosts(&[])));
    }

    #[test]
    fn a_group_only_its_hosts_name_is_followed_too() {
        let was = hosts(&[("1", "a"), ("2", "a"), ("3", "b")]);
        let go = |after: &[(&str, &str)], records: &[Group]| {
            let mut p = prefs(&["a"]);
            follow_hosts(&mut p, "t", records, &was, &hosts(after));
            names(&p)[0].to_string()
        };
        assert_eq!(go(&[("1", "x"), ("2", "x"), ("3", "b")], &[]), "x");
        assert_eq!(go(&[("2", "x"), ("3", "b")], &[]), "x", "one was deleted in the same edit");
        // Some stayed, they parted, went to a group there is, to none, or a new host came along:
        // the settings (a password among them) must not reach a host they weren't for.
        for after in [&[("1", "x"), ("2", "a")][..], &[("1", "x"), ("2", "y")], &[("1", "b"), ("2", "b"), ("3", "b")], &[("1", ""), ("2", "")], &[("1", "x"), ("2", "x"), ("9", "x")]] {
            assert_eq!(go(after, &[]), "a", "{after:?}");
        }
        assert_eq!(go(&[("1", "x"), ("2", "x")], &[group("g", "a")]), "a", "its record tells");
    }
}
