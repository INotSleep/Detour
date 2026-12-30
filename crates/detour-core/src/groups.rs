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
