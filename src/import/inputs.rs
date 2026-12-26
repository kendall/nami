//! A flake's inputs from its lock file (call.nix): which of them couldn't be fetched, from what Nix
//! said, and what the flake's files take from one, for its stand-in.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value as J;

use super::evaluated::nix_string;

pub const CALL: &str = include_str!("call.nix");

/// How call.nix's error for a value of a stand-in starts, and the name of the file in place of its
/// folder.
const NEEDS: &str = "it needs the input ";
const NOT_FETCHED: &str = "nami-not-fetched-";

#[derive(Debug, Default)]
pub struct Inputs {
    /// flake.lock; None without one: Nix calls the flake itself.
    lock: Option<J>,
    /// Where the flake is in `src`.
    dir: String,
    /// The locked copy: its store path and hash.
    src: (String, String),
    /// Lock nodes not to fetch as a GitHub archive.
    plain: BTreeSet<String>,
    /// Lock nodes that can't be fetched, and why.
    gone: BTreeMap<String, String>,
    used: BTreeMap<String, BTreeSet<Vec<String>>>,
    /// What a computed name in them may be: the names of the flake's folders and files.
    names: BTreeSet<String>,
    lenient: bool,
}

impl Inputs {
    /// `root`: the flake's repo on disk, `dir` the flake's folder in it, `src` its locked copy.
    pub fn new(root: &Path, dir: &str, src: (String, String)) -> Inputs {
        let lock = std::fs::read(root.join(dir).join("flake.lock")).ok().and_then(|b| serde_json::from_slice::<J>(&b).ok()).filter(|l| l["nodes"].is_object() && l["root"].is_string() && l["version"].as_i64().is_some_and(|v| v >= 5));
        Inputs { lock, dir: dir.into(), src, ..Default::default() }
    }

    /// The flake as an expression for eval.nix.
    pub fn flake(&self) -> String {
        let (path, hash) = &self.src;
        if self.lock.is_none() {
            let dir = if self.dir.is_empty() { String::new() } else { format!("dir={}&", self.dir) };
            return nix_string(&format!("path:{path}?{dir}narHash={hash}"));
        }
        let list = |l: &[String]| format!("[ {} ]", l.iter().map(|s| nix_string(s)).collect::<Vec<_>>().join(" "));
        let gone: String = self
            .gone
            .keys()
            .map(|k| {
                let used: Vec<String> = self.used.get(k).into_iter().flatten().map(|p| list(p)).collect();
                format!("{} = {{ name = {}; used = [ {} ]; }}; ", nix_string(k), nix_string(&self.name(k)), used.join(" "))
            })
            .collect();
        let plain = list(&self.plain.iter().cloned().collect::<Vec<_>>());
        let names = list(&self.names.iter().cloned().collect::<Vec<_>>());
        format!("((\n{CALL}\n) {{ src = {{ type = \"path\"; path = {}; narHash = {}; }}; dir = {}; gone = {{ {gone}}}; names = {names}; lenient = {}; plain = {plain}; }})", nix_string(path), nix_string(hash), nix_string(&self.dir), self.lenient)
    }

    /// Gives stand-ins empty values from now on. False: they had them, or there are none.
    pub fn lenient(&mut self) -> bool {
        !self.gone.is_empty() && !std::mem::replace(&mut self.lenient, true)
    }

    /// The locked copy, of the flake as it's now.
    pub fn relocked(&mut self, src: (String, String)) {
        self.src = src;
    }

    /// Calls the flake as Nix does, when its lock file is older than its flake.nix. False: it did.
    pub fn without_lock(&mut self) -> bool {
        self.lock.take().is_some()
    }

    /// A node as the flake's own inputs call it.
    fn name(&self, node: &str) -> String {
        let root = self.lock.as_ref().and_then(|l| l["nodes"][l["root"].as_str()?]["inputs"].as_object());
        root.and_then(|m| m.iter().find(|(_, v)| v.as_str() == Some(node))).map_or(node, |(k, _)| k).to_string()
    }

    /// Takes note of the input Nix couldn't fetch, from all it `said`. False: it isn't about one.
    pub fn failed(&mut self, said: &str, why: &str, root: &Path) -> bool {
        let Some(nodes) = self.lock.as_ref().and_then(|l| l["nodes"].as_object()) else { return false };
        let fetching = said.lines().filter_map(|l| l.split_once("while fetching the input '")).map(|(_, r)| r.split_once('\'').map_or(r, |(r, _)| r)).next_back();
        // (Asked for a second time, it says only why.)
        let which = fetching.unwrap_or(why);
        let is = |n: &J| {
            let l = &n["locked"];
            let s = |k: &str| l[k].as_str().filter(|s| !s.is_empty());
            match s("rev") {
                Some(rev) if which.contains(rev) => true,
                _ => s("url").or(s("path")).is_some_and(|u| which.contains(u.trim_start_matches("file://"))),
            }
        };
        let Some(node) = nodes.iter().find(|(k, n)| !self.gone.contains_key(*k) && is(n)).map(|(k, _)| k.clone()) else { return false };
        // An archive of a git input: the input itself next.
        if which.starts_with("github:") && nodes[&node]["locked"]["type"] == "git" && self.plain.insert(node.clone()) {
            return true;
        }
        let used = uses(root, &self.name(&node));
        if used.iter().flatten().any(|n| n == "*") && self.names.is_empty() {
            // A computer's or a person's, most often: as its folder or file is called.
            self.names = nix_files(root).iter().filter_map(|f| f.strip_prefix(root).ok()).flat_map(|f| f.components().map(|c| c.as_os_str().to_string_lossy().trim_end_matches(".nix").to_string()).collect::<Vec<_>>()).collect();
        }
        self.used.insert(node.clone(), used);
        self.gone.insert(node, why.to_string());
        true
    }

    /// The inputs left out: their name, address and why.
    pub fn gone(&self) -> Vec<(String, String, String)> {
        self.gone
            .iter()
            .map(|(k, why)| {
                let l = self.lock.as_ref().map(|l| l["nodes"][k]["locked"].clone()).unwrap_or_default();
                let s = |k: &str| l[k].as_str().unwrap_or_default().to_string();
                let at = if l["owner"].is_string() { format!("{}:{}/{}", s("type"), s("owner"), s("repo")) } else { s("url") + &s("path") };
                (self.name(k), at, why.clone())
            })
            .collect()
    }
}

/// The input an error, or a path, is about, if a stand-in is behind it.
pub fn stand_in(text: &str) -> Option<&str> {
    let after = |mark: &str, end: &[char]| text.split_once(mark).map(|(_, r)| r.split(end).next().unwrap_or(r)).filter(|n| !n.is_empty());
    after(NEEDS, &[',']).or_else(|| after(NOT_FETCHED, &['/', '\'', '"', ' ']))
}

/// What a flake takes from the computer itself, which reading it doesn't allow, from Nix's error: a
/// file by its whole path (/etc/nixos/hardware-configuration.nix), or the computer's kind.
pub fn impure(why: &str) -> Option<&str> {
    if why.contains("attribute 'currentSystem' missing") {
        return Some("builtins.currentSystem");
    }
    why.split_once("access to absolute path '").filter(|(_, r)| r.contains("pure eval")).and_then(|(_, r)| r.split_once('\'')).map(|(p, _)| p)
}

/// Writes `what` out of the .nix files of the flake's copy in `dir`: the computer's kind as itself,
/// and a file as a copy of it in the flake, one that says nothing if it isn't there (or is the
/// hardware's). False: it isn't in them.
pub fn without_impure(dir: &Path, what: &str) -> bool {
    let by = |file: &Path| -> String {
        if !what.starts_with('/') {
            return nix_string(crate::nix::expr::SYSTEM);
        }
        let up = file.strip_prefix(dir).map_or(0, |r| r.components().count().saturating_sub(1));
        format!("(./. + \"/{}{OUTSIDE}{what}\")", "../".repeat(up))
    };
    let mut any = false;
    for f in nix_files(dir) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(i) = rest.find(what) {
            let (before, after) = (&rest[..i], &rest[i + what.len()..]);
            // A path of its own, not part of a longer one or in a string.
            let alone = before.chars().next_back().is_none_or(|c| c.is_whitespace() || "([{=;".contains(c)) && after.chars().next().is_none_or(|c| c.is_whitespace() || ")]};,.".contains(c));
            out += before;
            out += &if alone { by(&f) } else { what.to_string() };
            any |= alone;
            rest = after;
        }
        out += rest;
        if out != text && std::fs::write(&f, out).is_err() {
            return false;
        }
    }
    if any && what.starts_with('/') {
        let to = dir.join(format!("{OUTSIDE}{what}"));
        let own = std::fs::read_to_string(what).ok().filter(|_| !what.ends_with("hardware-configuration.nix"));
        let text = own.unwrap_or_else(|| if what.ends_with(".nix") { "{ ... }: { }\n".into() } else { String::new() });
        return std::fs::create_dir_all(to.parent().unwrap_or(dir)).and_then(|()| std::fs::write(&to, text)).is_ok();
    }
    any
}

/// The folder in a flake's copy for the files it took from elsewhere on the computer.
const OUTSIDE: &str = "nami-outside";

fn nix_files(root: &Path) -> Vec<std::path::PathBuf> {
    let (mut out, mut todo) = (Vec::new(), vec![root.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() && e.file_name() != ".git" {
                todo.push(e.path());
            } else if kind.is_file() && e.path().extension().is_some_and(|x| x == "nix") {
                out.push(e.path());
            }
        }
    }
    out
}

/// What the .nix files under `root` take from the input `name`: `inputs.name.a.b` is [a, b], and a
/// computed name is "*".
fn uses(root: &Path, name: &str) -> BTreeSet<Vec<String>> {
    let mut out = BTreeSet::new();
    for f in nix_files(root) {
        if let Ok(text) = std::fs::read_to_string(f) {
            uses_in(&text, name, &mut out);
        }
    }
    out
}

fn uses_in(text: &str, name: &str, out: &mut BTreeSet<Vec<String>>) {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '\'');
    for (i, _) in text.match_indices(name) {
        if text[..i].chars().next_back().is_some_and(word) {
            continue;
        }
        let mut rest = &text[i + name.len()..];
        let mut path = Vec::new();
        while let Some(r) = rest.strip_prefix('.') {
            if let Some(q) = r.strip_prefix('"').and_then(|q| q.split_once('"')).filter(|(q, _)| !q.contains("${")) {
                path.push(q.0.to_string());
                rest = q.1;
            } else if let Some(q) = r.strip_prefix("${").and_then(|q| q.split_once('}')) {
                path.push("*".into());
                rest = q.1;
            } else {
                let end = r.find(|c| !word(c)).unwrap_or(r.len());
                if end == 0 {
                    break;
                }
                path.push(r[..end].to_string());
                rest = &r[end..];
            }
        }
        // `secrets.nix` is a file's name.
        if !path.is_empty() && path != ["nix"] {
            out.insert(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(lock: J) -> Inputs {
        Inputs { lock: Some(lock), src: ("/nix/store/x".into(), "sha256-x".into()), ..Default::default() }
    }

    #[test]
    fn what_the_files_take_from_an_input() {
        let mut out = BTreeSet::new();
        uses_in("imports = [ inputs.mine.nixosModules.default ]; x = mine.packages.${pkgs.system}.tool; y = \"${mine}/a.age\"; not-mine.z; ./mine.nix; mine.\"a b\".c", "mine", &mut out);
        let want: BTreeSet<Vec<String>> = [vec!["nixosModules", "default"], vec!["packages", "*", "tool"], vec!["a b", "c"]].into_iter().map(|p| p.into_iter().map(String::from).collect()).collect();
        assert_eq!(out, want);
    }

    #[test]
    fn the_input_an_error_is_about() {
        let lock = serde_json::json!({ "version": 7, "root": "root", "nodes": {
            "root": { "inputs": { "secrets": "secrets_2", "nixpkgs": "nixpkgs" } },
            "secrets_2": { "locked": { "type": "git", "url": "ssh://git@example.org/ada/s", "rev": "aaaa", "narHash": "h" } },
            "nixpkgs": { "locked": { "type": "git", "url": "https://github.com/NixOS/nixpkgs", "rev": "bbbb", "narHash": "h" } },
            "here": { "locked": { "type": "path", "path": "/home/ada/x", "narHash": "h" } },
        }});
        let mut i = inputs(lock);
        let none = Path::new("/nonexistent");
        assert!(!i.failed("error: attribute 'x' missing", "", none));
        assert!(i.failed("… while fetching the input 'git+ssh://git@example.org/ada/s?rev=aaaa&shallow=1'\nerror: Failed", "Failed", none));
        assert_eq!(i.gone(), [("secrets".to_string(), "ssh://git@example.org/ada/s".to_string(), "Failed".to_string())]);
        // The archive first, then the repo itself, then it's gone.
        assert!(i.failed("… while fetching the input 'github:NixOS/nixpkgs/bbbb?narHash=h'", "mismatch", none));
        assert_eq!((i.gone().len(), i.plain.len()), (1, 1));
        assert!(i.failed("… while fetching the input 'git+https://github.com/NixOS/nixpkgs?rev=bbbb'", "no", none));
        assert!(i.failed("… while fetching the input 'path:/home/ada/x?narHash=h'", "not there", none));
        assert_eq!(i.gone().len(), 3);
        // (Asked again, Nix says only this.)
        assert!(inputs(i.lock.clone().unwrap()).failed("", "Git repository \"/home/ada/x\" does not exist.", none));
        // One that failed already isn't tried for ever.
        assert!(!i.failed("… while fetching the input 'path:/home/ada/x?narHash=h'", "not there", none));
        assert!(i.flake().contains("\"secrets_2\" = { name = \"secrets\"; used = [  ]; }"));
        assert!(i.lenient() && !i.lenient() && i.flake().contains("lenient = true"));
    }

    #[test]
    fn what_a_flake_takes_from_the_computer() {
        let why = "access to absolute path '/etc/nixos/hardware-configuration.nix' is forbidden in pure evaluation mode (use '--impure' to override)";
        let hw = "/etc/nixos/hardware-configuration.nix";
        assert_eq!((impure(why), impure("attribute 'currentSystem' missing"), impure("no")), (Some(hw), Some("builtins.currentSystem"), None));
        let dir = std::env::temp_dir().join(format!("nami-import-impure-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("hosts/a")).unwrap();
        std::fs::write(dir.join("hosts/a/default.nix"), format!("{{ imports = [ {hw} ]; x = \"see {hw}\"; s = builtins.currentSystem; }}")).unwrap();
        assert!(without_impure(&dir, hw) && without_impure(&dir, "builtins.currentSystem"));
        let text = std::fs::read_to_string(dir.join("hosts/a/default.nix")).unwrap();
        assert_eq!(text, format!("{{ imports = [ (./. + \"/../../nami-outside{hw}\") ]; x = \"see {hw}\"; s = \"{}\"; }}", crate::nix::expr::SYSTEM));
        assert_eq!(std::fs::read_to_string(dir.join(format!("nami-outside{hw}"))).unwrap(), "{ ... }: { }\n");
        assert!(!without_impure(&dir, "/etc/other.nix"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stand_in_behind_an_error() {
        assert_eq!(stand_in("it needs the input secrets, which couldn't be fetched"), Some("secrets"));
        assert_eq!(stand_in("path '/nix/store/abc-nami-not-fetched-secrets/x.nix' does not exist"), Some("secrets"));
        assert_eq!(stand_in("attribute 'x' missing"), None);
    }
}
