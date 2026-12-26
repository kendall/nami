//! Packages a flake makes itself, as package folders next to the nami file: a script
//! (writeShellApplication, writeShellScriptBin) as itself, and a nixpkgs package with patches added
//! as one that extends the catalog's. Any other change to a package is listed.

use std::path::Path;

use serde_json::Value as J;

use super::evaluated::Conv;
use super::Found;
use crate::nix::expr::Val;

/// Where package folders go, next to the nami file.
pub const DIR: &str = "packages";

/// A package folder: its name, and its files.
#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub name: String,
    pub files: Vec<(String, Vec<u8>)>,
}

impl Folder {
    pub fn entry(&self) -> String {
        format!("./{DIR}/{}", self.name)
    }
}

fn valid_name(n: &str) -> bool {
    n.starts_with(|c: char| c.is_ascii_alphanumeric()) && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c))
}

fn word(s: &str) -> String {
    if s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) { s.to_string() } else { format!("\"{s}\"") }
}

/// `text` as a program called `name`. The packages it runs are listed where it is.
pub fn script(name: &str, text: &str) -> Option<Folder> {
    if !valid_name(name) {
        return None;
    }
    let text = if text.starts_with("#!") { text.to_string() } else { format!("#!/usr/bin/env bash\n{text}") };
    let file = format!("package {} {{\n\tversion 1.0\n\tsource ./src\n\tinstall `\n\t\tinstall -Dm755 {name} $out/bin/{name}\n\t\t`\n}}\n", word(name));
    Some(Folder { name: name.into(), files: vec![("package.nami".into(), file.into_bytes()), (format!("src/{name}"), (text.trim_end().to_string() + "\n").into_bytes())] })
}

/// The catalog's `attr` with `patches`, files on disk, added to nixpkgs' own.
pub fn patched(attr: &str, patches: &[String]) -> Option<Folder> {
    if !valid_name(attr) || patches.is_empty() {
        return None;
    }
    let mut files = Vec::new();
    let mut list = String::new();
    for p in patches {
        let base = Path::new(p).file_name()?.to_str().filter(|n| valid_name(n))?;
        if files.iter().any(|(f, _)| f == base) {
            return None;
        }
        list += &format!("\t\t./{base}\n");
        files.push((base.to_string(), std::fs::read(p).ok()?));
    }
    let a = word(attr);
    let file = format!("from nixpkgs import {attr}\n\npackage {a} {{\n\textends {attr}\n\tpatches [\n{list}\t]\n}}\n");
    files.insert(0, ("package.nami".into(), file.into_bytes()));
    Some(Folder { name: attr.into(), files })
}

/// A script's text with nami's packages in place of store paths: its interpreter found by name, and
/// without the line that puts its packages first in PATH, as they're all in the profile. None: it
/// has something only Nix builds.
pub fn script_text(conv: &mut Conv, text: &str) -> Option<String> {
    let (first, body) = text.split_once('\n')?;
    let shebang = first.strip_prefix("#!")?.trim();
    let (interpreter, flags) = shebang.split_once(' ').map_or((shebang, ""), |(i, f)| (i, f.trim()));
    let program = interpreter.rsplit('/').next()?;
    let first = match (interpreter.starts_with("/nix/store/"), flags) {
        (false, _) => first.to_string(),
        (true, "") => format!("#!/usr/bin/env {program}"),
        (true, f) => format!("#!/usr/bin/env -S {program} {f}"),
    };
    // Its interpreter, when not every system has it.
    if interpreter.starts_with("/nix/store/") && !matches!(program, "bash" | "sh") {
        exact(conv, interpreter)?;
    }
    let mut out = first + "\n";
    for line in body.lines() {
        let path = line.strip_prefix("export PATH=\"").and_then(|l| l.strip_suffix("$PATH\"").or_else(|| l.strip_suffix('"')));
        match path.filter(|p| p.split(':').filter(|d| !d.is_empty()).all(|d| d.starts_with("/nix/store/") && d.ends_with("/bin"))) {
            Some(dirs) => {
                for d in dirs.split(':').filter(|d| !d.is_empty()) {
                    exact(conv, d)?;
                }
            }
            None => {
                out += &exact(conv, line)?;
                out.push('\n');
            }
        }
    }
    Some(out)
}

fn exact(conv: &mut Conv, s: &str) -> Option<String> {
    match conv.val(&J::String(s.to_string()), &mut Vec::new()) {
        Val::Str(s, true) => Some(s),
        _ => None,
    }
}

impl Found {
    pub(super) fn folder(&mut self, f: Folder) {
        if !self.folders.iter().any(|x| x.name == f.name) {
            self.folders.push(f);
        }
    }
}

/// Writes the folders under `dir`; one that's there already stays as it is.
pub fn write(folders: &[Folder], dir: &Path) -> std::io::Result<()> {
    for f in folders {
        // A name from someone else's configuration never leads out of the folder.
        if !std::iter::once(&f.name).chain(f.files.iter().map(|(rel, _)| rel)).all(|n| super::stays_inside(n)) {
            return Err(std::io::Error::other(format!("the package {:?} has a file outside its folder", f.name)));
        }
        let to = dir.join(DIR).join(&f.name);
        if to.exists() {
            continue;
        }
        for (rel, text) in &f.files {
            let p = to.join(rel);
            std::fs::create_dir_all(p.parent().unwrap_or(&to))?;
            std::fs::write(p, text)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Catalog, Tier};
    use super::*;

    #[test]
    fn a_package_stays_in_its_folder() {
        let dir = std::env::temp_dir().join(format!("nami-import-inside-{}", std::process::id()));
        for (name, file) in [("../out", "package.nami"), ("ok", "../../out"), ("ok", "/etc/x"), ("", "x")] {
            let f = Folder { name: name.into(), files: vec![(file.into(), b"x".to_vec())] };
            assert!(write(&[f], &dir).is_err(), "{name:?} {file:?}");
        }
        assert!(!dir.exists());
    }

    #[test]
    fn a_script_is_a_package() {
        let catalog = Catalog::new(["jq", "curl", "python3"]);
        let mut c = Conv::new(Some(&catalog), Tier::User);
        let h = "0".repeat(32);
        let text = format!("#!/nix/store/{h}-bash-5.3/bin/bash\nset -o errexit\nexport PATH=\"/nix/store/{h}-jq-1.8/bin:$PATH\"\n\n/nix/store/{h}-curl-8.0/bin/curl \"$1\" | jq .\n");
        let text = script_text(&mut c, &text).unwrap();
        assert_eq!(text, "#!/usr/bin/env bash\nset -o errexit\n\ncurl \"$1\" | jq .\n");
        assert_eq!(c.used, ["jq", "curl"]);
        assert!(script_text(&mut c, &format!("#!/bin/sh\n/nix/store/{h}-mine/bin/x\n")).is_none());
        assert_eq!(script_text(&mut c, &format!("#!/nix/store/{h}-python3-3.14/bin/python3 -u\nprint(1)\n")).unwrap(), "#!/usr/bin/env -S python3 -u\nprint(1)\n");

        // It's a package nami reads, and builds from the folder next to it.
        let dir = std::env::temp_dir().join(format!("nami-import-script-{}", std::process::id()));
        write(&[script("get", &text).unwrap()], &dir).unwrap();
        let at = dir.join("packages/get/package.nami");
        let problems = crate::config::check(&std::fs::read_to_string(&at).unwrap(), "package.nami", at.parent().unwrap(), None);
        assert!(problems.is_empty(), "{:?}", problems.iter().map(|d| &d.message).collect::<Vec<_>>());
        assert_eq!(std::fs::read_to_string(dir.join("packages/get/src/get")).unwrap(), text);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(script("a b", "x").is_none());
    }

    #[test]
    fn a_package_with_patches_extends_the_catalogs() {
        let dir = std::env::temp_dir().join(format!("nami-import-patch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("fix.patch");
        std::fs::write(&p, "--- a\n+++ b\n").unwrap();
        let f = patched("jq", &[p.display().to_string()]).unwrap();
        write(std::slice::from_ref(&f), &dir).unwrap();
        let at = dir.join("packages/jq/package.nami");
        let text = std::fs::read_to_string(&at).unwrap();
        assert_eq!(text, "from nixpkgs import jq\n\npackage jq {\n\textends jq\n\tpatches [\n\t\t./fix.patch\n\t]\n}\n");
        let problems = crate::config::check(&text, "package.nami", at.parent().unwrap(), None);
        assert!(problems.is_empty(), "{:?}", problems.iter().map(|d| &d.message).collect::<Vec<_>>());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(patched("jq", &["/nonexistent/x.patch".into()]).is_none());
    }
}
