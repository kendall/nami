//! A NixOS service module as what it makes: its settings are only an input to the units, accounts,
//! folders and files it writes, and those nami can have as they are. eval.nix's `module` reads them
//! from the evaluated configuration; here store paths become nami's packages, and a config file
//! only Nix has becomes one in /etc. All of a module comes over, or none of it.

use std::collections::BTreeMap;

use serde_json::Value as J;
use serde_yaml::{Mapping, Value};

use super::evaluated::Conv;
use super::{nixos, Custom, Found, Reader, BASICS};
use crate::nix::expr::Val;

/// What eval.nix's `module` gives for one service.
#[derive(Debug, Clone, Default)]
pub struct Module {
    pub made: J,
    pub drvs: Vec<String>,
    /// Not turned on by anything.
    pub off: bool,
    /// Parts of the system it sets up that nami has no place for.
    pub also: Vec<String>,
}

/// A service of systemd's or NetworkManager's own, which a distribution has without a package of
/// nami's: its settings can be a drop-in anywhere.
pub fn on_every_system(name: &str) -> bool {
    !name.contains('@') && (name.starts_with("systemd-") || name.starts_with("NetworkManager"))
}

const COMMANDS: &[&str] = &["ExecStart", "ExecStartPre", "ExecStartPost", "ExecStop", "ExecStopPost", "ExecReload", "ExecCondition"];

/// What a module comes to, before all of it is known to be exact.
#[derive(Default)]
struct Made {
    services: Vec<(String, Value)>,
    files: BTreeMap<String, String>,
    packages: Vec<String>,
    accounts: Vec<String>,
    tmpfiles: Vec<String>,
    modules: Vec<String>,
    sysctl: Vec<String>,
    udev: Vec<String>,
}

fn strs(v: &J) -> Option<Vec<String>> {
    match v {
        J::String(s) => Some(vec![s.clone()]),
        J::Number(n) => Some(vec![n.to_string()]),
        J::Bool(b) => Some(vec![if *b { "yes" } else { "no" }.into()]),
        J::Array(a) => a.iter().map(|x| strs(x).filter(|s| s.len() == 1)).collect::<Option<Vec<_>>>().map(|l| l.concat()),
        _ => None,
    }
}

/// The first store path in `s`: itself, and its name.
fn store_path(s: &str) -> Option<(&str, &str)> {
    let i = s.find("/nix/store/")?;
    let end = s[i..].find(|c: char| c.is_whitespace() || "\"'`;:,)(|&<>$".contains(c)).map_or(s.len(), |e| i + e);
    let path = &s[i..end];
    let base = path["/nix/store/".len()..].split('/').next().unwrap_or_default();
    Some((path, base.get(33..).unwrap_or(base)))
}

impl Made {
    /// Text with its store paths as nami has them: a package's file, or a generated one put in
    /// /etc/<service>.
    fn text(&mut self, conv: &mut Conv, service: &str, s: &str, depth: usize) -> Result<String, String> {
        let (mut out, mut rest) = (String::new(), s);
        while let Some((path, name)) = store_path(rest) {
            let at = rest.find(path).unwrap_or(0);
            let known = conv.texts.get(path).cloned();
            match known {
                Some(t) if depth < 5 && !t.starts_with("#!") => {
                    let t = self.text(conv, service, &t, depth + 1)?;
                    out += &rest[..at];
                    out += &self.file(service, name, t)?;
                }
                _ => {
                    // Up to the end of this path, for Conv to name.
                    let one = conv.val(&J::String(path.to_string()), &mut Vec::new());
                    match one {
                        Val::Str(p, true) => {
                            out += &rest[..at];
                            out += &p;
                        }
                        Val::Path(_) => {
                            out += &rest[..at];
                            out += &conv.own(path).ok_or_else(|| format!("{name} is a file only Nix has"))?;
                        }
                        _ => return Err(match super::inputs::stand_in(path) {
                            Some(input) => format!("it needs the input {input}, which couldn't be fetched"),
                            None => format!("{name} is something only Nix builds"),
                        }),
                    }
                }
            }
            rest = &rest[at + path.len()..];
        }
        Ok(out + rest)
    }

    fn file(&mut self, service: &str, name: &str, text: String) -> Result<String, String> {
        // A format nami writes itself is settings; one it can't read whole stays text, by another name.
        let settings = |p: &str, t: &str| crate::drift::parse(p, t).ok().flatten().is_some_and(|v| crate::home::render(p, &v).ok().and_then(|again| crate::drift::parse(p, &again).ok().flatten()).is_some_and(|again| crate::drift::same(&v, &again)));
        let mut path = format!("/etc/{service}/{name}");
        if crate::home::settings_only(&path) && !settings(&path, &text) {
            path += ".conf";
        }
        crate::etc::check_path(&path).map_err(|e| e.to_string())?;
        if self.files.get(&path).is_some_and(|t| *t != text) {
            return Err(format!("two different files called {name}"));
        }
        self.files.insert(path.clone(), text);
        Ok(path)
    }

    /// A command line; a script Nix generated for it as itself.
    fn command(&mut self, conv: &mut Conv, service: &str, line: &str) -> Result<Command, String> {
        let cmd = line.trim_start_matches(['-', '@', '+', '!', ':', '|']);
        let prefix = &line[..line.len() - cmd.len()];
        let program = cmd.split_whitespace().next().unwrap_or_default();
        if let Some(t) = conv.texts.get(program).filter(|t| t.starts_with("#!")).cloned() {
            let (first, body) = t.split_once('\n').unwrap_or((&t, ""));
            let mut words = first.trim_start_matches("#!").split_whitespace();
            let shell = words.next().and_then(|w| w.rsplit('/').next()).unwrap_or_default();
            let flags: Vec<&str> = words.collect();
            if !matches!(shell, "bash" | "sh") || cmd.trim() != program {
                return Err(format!("{} is a script nami can't take whole", store_path(program).map_or(program, |(_, n)| n)));
            }
            let body = self.text(conv, service, body, 1)?;
            // nami runs a script with bash -e.
            let body = match flags.as_slice() {
                [] => format!("set +e\n{body}"),
                ["-e"] => body,
                _ => return Err(format!("a script with {first}")),
            };
            return Ok(Command::Script(prefix.to_string(), body.trim_start_matches('\n').to_string()));
        }
        Ok(Command::Line(prefix.to_string() + &self.text(conv, service, cmd, 0)?))
    }

    fn unit(&mut self, conv: &mut Conv, service: &str, u: &J, timer: &J, socket: &J) -> Result<Value, String> {
        let mut c = Custom::default();
        // Settings for a unit something else makes: no command of its own.
        let change = u["serviceConfig"]["ExecStart"].is_null();
        let sections = |k: &str| u[k].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.clone())).collect::<Vec<_>>();
        // (X-Restart-Triggers and the like are how NixOS restarts it when its files change.)
        for (k, v) in sections("unitConfig").into_iter().filter(|(k, _)| !k.starts_with("X-")) {
            let vals = strs(&v).ok_or_else(|| format!("its {k} doesn't evaluate"))?;
            let vals = vals.iter().map(|s| self.text(conv, service, s, 0)).collect::<Result<Vec<_>, _>>()?;
            match k.as_str() {
                "Description" => c.description = Some(vals.join(" ")),
                "After" => c.after = vals.iter().flat_map(|v| v.split_whitespace()).map(String::from).collect(),
                // nami's `after network-online.target` wants it too.
                "Wants" => {
                    let rest: Vec<String> = vals.iter().flat_map(|v| v.split_whitespace()).filter(|w| *w != "network-online.target").map(String::from).collect();
                    c.raw("Unit", "Wants", rest);
                }
                _ => c.raw("Unit", &k, vals),
            }
        }
        for (k, v) in sections("serviceConfig") {
            let vals = strs(&v).ok_or_else(|| format!("its {k} doesn't evaluate"))?;
            if COMMANDS.contains(&k.as_str()) {
                let lines: Vec<&String> = vals.iter().filter(|l| !l.is_empty()).collect();
                for line in &lines {
                    match self.command(conv, service, line)? {
                        Command::Script(p, body) if k == "ExecStart" && p.is_empty() && lines.len() == 1 => c.script = Some(body),
                        Command::Line(l) if k == "ExecStart" && lines.len() == 1 && !l.starts_with(['-', '@', '+', '!', ':', '|']) && !l.contains('%') => c.run = Some(l),
                        _ if k == "ExecStart" => return Err("it has more than one ExecStart, or one with a prefix or a % specifier".into()),
                        Command::Script(p, body) => c.raw("Service", &k, vec![p + &crate::services::script_exec(&body)]),
                        Command::Line(l) => c.raw("Service", &k, vec![l]),
                    }
                }
                continue;
            }
            let vals = vals.iter().map(|s| self.text(conv, service, s, 0)).collect::<Result<Vec<_>, _>>()?;
            match (k.as_str(), vals.as_slice()) {
                ("User", [u]) => c.user = Some(u.clone()),
                ("Restart", [r]) => c.restart = Some(r.clone()),
                ("WorkingDirectory", [d]) if d.starts_with('/') => c.dir = Some(d.clone()),
                ("Type", [t]) if t == "simple" || t == "exec" => {}
                ("DynamicUser", [d]) if d == "no" => {}
                _ => c.raw("Service", &k, vals),
            }
        }
        for (k, v) in sections("environment") {
            let v = v.as_str().ok_or_else(|| format!("its {k} doesn't evaluate"))?;
            let v = self.text(conv, service, v, 0)?;
            c.env.insert(k, v);
        }
        for p in u["path"].as_array().into_iter().flatten() {
            match conv.val(p, &mut Vec::new()) {
                Val::Pkg(p) if BASICS.contains(&p.as_str()) => {}
                Val::Pkg(p) if conv.catalog.is_none_or(|c| c.has(&p)) => self.packages.push(p),
                Val::Pkg(p) => return Err(format!("{p}, which it runs, isn't in the catalog")),
                _ => return Err("its path has more than packages".into()),
            }
        }
        // As root, unless it says otherwise: nami's default is a fresh user.
        let dynamic = c.raw.get("Service").is_some_and(|s| s.contains_key("DynamicUser"));
        if c.user.is_none() && !dynamic && !change {
            c.user = Some("root".into());
        }
        let mut start = strs(&u["startAt"]).unwrap_or_default();
        for (k, v) in timer["timerConfig"].as_object().into_iter().flatten().filter(|(k, _)| *k != "Unit") {
            let vals = strs(v).ok_or_else(|| format!("its timer's {k} doesn't evaluate"))?;
            match k.as_str() {
                "OnCalendar" => start = vals,
                _ => c.raw("Timer", k, vals),
            }
        }
        if !timer.is_null() && start.is_empty() && !c.raw.get("Timer").is_some_and(|t| t.keys().any(|k| k.starts_with("On"))) {
            return Err("its timer has no time".into());
        }
        if !socket.is_null() {
            for (from, to) in [("listenStreams", "ListenStream"), ("listenDatagrams", "ListenDatagram")].into_iter().filter(|(k, _)| !socket[k].is_null()) {
                let vals = strs(&socket[from]).ok_or("its socket doesn't evaluate")?;
                c.raw("Socket", to, vals.iter().map(|s| self.text(conv, service, s, 0)).collect::<Result<Vec<_>, _>>()?);
            }
            for (k, v) in socket["socketConfig"].as_object().into_iter().flatten().filter(|(k, _)| *k != "Service") {
                let vals = strs(v).ok_or_else(|| format!("its socket's {k} doesn't evaluate"))?;
                c.raw("Socket", k, vals.iter().map(|s| self.text(conv, service, s, 0)).collect::<Result<Vec<_>, _>>()?);
            }
            if strs(&socket["wantedBy"]).unwrap_or_default() != ["sockets.target"] {
                return Err("its socket isn't started with the computer's others (sockets.target)".into());
            }
        }
        c.at = start.first().cloned();
        c.raw("Timer", "OnCalendar", start.into_iter().skip(1).collect());
        c.raw("Install", "RequiredBy", strs(&u["requiredBy"]).unwrap_or_default());
        let wanted = strs(&u["wantedBy"]).unwrap_or_default();
        if change {
            return c.change();
        }
        if !socket.is_null() {
            c.raw("Install", "WantedBy", wanted);
        } else if wanted.is_empty() && c.at.is_none() && timer.is_null() && u["requiredBy"].is_null() {
            c.enable = Some(false);
        } else if !wanted.iter().all(|t| t == "multi-user.target" || t == "graphical.target") {
            c.raw("Install", "WantedBy", wanted);
        }
        c.value()
    }

    fn accounts(&mut self, made: &J) {
        for (g, _) in made["groups"].as_object().into_iter().flatten() {
            self.accounts.push(format!("g {g} -"));
        }
        for (name, u) in made["users"].as_object().into_iter().flatten() {
            let text = |k: &str| u[k].as_str().unwrap_or_default().replace('"', "'");
            let home = text("home");
            self.accounts.push(format!("u {name} - \"{}\" {}", text("description"), if home.is_empty() { "-" } else { &home }));
            let group = text("group");
            for g in strs(&u["extraGroups"]).unwrap_or_default().into_iter().chain((!group.is_empty() && group != *name).then_some(group)) {
                self.accounts.push(format!("m {name} {g}"));
            }
        }
        for (g, v) in made["groups"].as_object().into_iter().flatten() {
            self.accounts.extend(strs(&v["members"]).unwrap_or_default().iter().map(|m| format!("m {m} {g}")));
        }
    }

    fn put(self, found: &mut Found) {
        let add = |found: &mut Found, path: &str, lines: Vec<String>| {
            if lines.is_empty() {
                return;
            }
            if let Value::String(s) = found.etc_files.entry(path.into()).or_insert(Value::String(String::new())) {
                for l in lines.into_iter().filter(|l| !s.lines().any(|have| have == l)).collect::<Vec<_>>() {
                    s.push_str(&l);
                    s.push('\n');
                }
            }
        };
        add(found, nixos::SYSUSERS, self.accounts);
        add(found, nixos::TMPFILES, self.tmpfiles);
        add(found, nixos::MODULES_LOAD, self.modules);
        add(found, nixos::SYSCTL, self.sysctl);
        add(found, nixos::UDEV_RULES, self.udev);
        for (p, t) in self.files {
            found.etc_files.entry(p).or_insert(Value::String(t));
        }
        for (n, v) in self.services {
            found.services.entry(n).or_insert(v);
        }
    }
}

enum Command {
    Line(String),
    Script(String, String),
}

impl Reader {
    /// `services.<name>` as its module makes it. Err: why it isn't converted.
    pub(super) fn service_module(&mut self, name: &str, m: &Module, conv: &mut Conv) -> Result<(), String> {
        if m.off {
            return Err("settings for a service that isn't turned on here".into());
        }
        if !m.also.is_empty() {
            return Err(format!("its module also sets up {}", m.also.join(", ")));
        }
        let mut made = Made::default();
        let used = conv.used.len();
        for (n, u) in m.made["units"].as_object().into_iter().flatten() {
            if u["enable"] == J::Bool(false) {
                return Err(format!("its module turns off {n}.service"));
            }
            let change = u["serviceConfig"]["ExecStart"].is_null();
            if change && !on_every_system(n) {
                return Err(format!("its module changes {n}.service, another package's"));
            }
            // An instance is started by name; a template waits for one.
            let v = made.unit(conv, name, u, &m.made["timers"][n], &m.made["sockets"][n]).map_err(|why| if n == name { why } else { format!("{n}.service: {why}") })?;
            let n = &if change { format!("{n}.service") } else { n.clone() };
            if v.as_mapping().is_some_and(Mapping::is_empty) {
                continue;
            }
            crate::services::parse(n, &v).and_then(|s| crate::services::check_tier(&s, false)).map_err(|e| format!("{e:#}"))?;
            made.services.push((n.clone(), v));
        }
        if let Some((t, _)) = m.made["timers"].as_object().into_iter().flatten().find(|(t, _)| !made.services.iter().any(|(n, _)| n == *t)) {
            return Err(format!("its module also sets up {t}.timer"));
        }
        if let Some((t, _)) = m.made["sockets"].as_object().into_iter().flatten().find(|(t, _)| !made.services.iter().any(|(n, _)| n == *t)) {
            return Err(format!("its module also sets up {t}.socket"));
        }
        for (k, v) in m.made["sysctl"].as_object().into_iter().flatten().filter(|(_, v)| !v.is_null()) {
            let v = match v {
                J::Bool(b) => u8::from(*b).to_string(),
                v => strs(v).ok_or_else(|| format!("its {k} doesn't evaluate"))?.concat(),
            };
            made.sysctl.push(format!("{k} = {v}"));
        }
        for rules in strs(&m.made["udevRules"]).unwrap_or_default() {
            let rules = made.text(conv, name, &rules, 0)?;
            made.udev.extend(rules.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from));
        }
        let polkit = strs(&m.made["polkitRules"]).unwrap_or_default().concat();
        if !polkit.trim().is_empty() {
            let rules = made.text(conv, name, &polkit, 0)?;
            made.files.insert(format!("/etc/polkit-1/rules.d/60-nami-{name}.rules"), rules);
        }
        made.modules = strs(&m.made["kernelModules"]).unwrap_or_default();
        if made.services.is_empty() {
            return Err("its module writes no service of its own".into());
        }
        // One that waits for another of the module's settings nami doesn't have (a database).
        for (n, v) in &made.services {
            for need in ["Requires", "BindsTo", "Requisite"].iter().filter_map(|k| v["systemd"]["Unit"].get(k)) {
                for unit in serde_yaml::from_value::<Vec<String>>(need.clone()).unwrap_or_else(|_| need.as_str().map(|s| vec![s.into()]).unwrap_or_default()).iter().flat_map(|s| s.split_whitespace()) {
                    let ours = match unit.rsplit_once('.') {
                        Some((u, "service")) => made.services.iter().any(|(n, _)| n == u) || self.found.services.contains_key(u),
                        Some((u, "socket")) => made.services.iter().any(|(n, v)| n == u && !v["systemd"]["Socket"].is_null()),
                        Some((_, "path" | "timer")) => false,
                        _ => true,
                    };
                    if !ours {
                        return Err(format!("{n}.service needs {unit}, which isn't converted"));
                    }
                }
            }
        }
        for (path, e) in m.made["etc"].as_object().into_iter().flatten() {
            if e["enable"] == J::Bool(false) {
                continue;
            }
            let source = e["source"].as_str().unwrap_or_default();
            let Some(t) = conv.texts.get(source).cloned() else { return Err(format!("/etc/{path} is something only Nix builds")) };
            let t = made.text(conv, name, &t, 1)?;
            let to = crate::etc::check_path(&format!("/etc/{}", e["target"].as_str().unwrap_or(path))).map_err(|e| e.to_string())?;
            if crate::home::settings_only(&to) && !matches!(crate::drift::parse(&to, &t), Ok(Some(_))) {
                return Err(format!("{to} isn't a file nami can write as settings"));
            }
            made.files.insert(to, t);
        }
        made.accounts(&m.made);
        for rule in strs(&m.made["tmpfiles"]["rules"]).unwrap_or_default() {
            let rule = made.text(conv, name, &rule, 0)?;
            made.tmpfiles.push(rule);
        }
        if let Some(s) = m.made["tmpfiles"].get("settings").filter(|s| !s.is_null()) {
            let v = conv.val(s, &mut Vec::new());
            made.tmpfiles.extend(self.tmpfiles_settings(&v).ok_or("its folders refer to something only Nix builds")?);
        }
        for p in std::mem::take(&mut made.packages) {
            self.found.package(&p, &format!("services.{name}"));
        }
        for p in conv.used.split_off(used.min(conv.used.len())) {
            self.found.package(&p, &format!("{}services.{name}", super::FROM_PATH));
        }
        let users: Vec<&String> = m.made["users"].as_object().into_iter().flatten().map(|(n, _)| n).collect();
        if !users.is_empty() {
            let add: Vec<String> = users.iter().map(|u| format!("sudo useradd --system {u}")).collect();
            self.found.warn(format!("services.{name} runs with an account of its own, in {}: made as namiOS starts; on another distribution, before `nami apply`: `{}`", nixos::SYSUSERS, add.join(" && ")));
        }
        made.put(&mut self.found);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Catalog, Tier};
    use super::*;

    fn conv<'a>(catalog: &'a Catalog<'a>) -> Conv<'a> {
        Conv::new(Some(catalog), Tier::System)
    }

    fn h(name: &str) -> String {
        format!("/nix/store/{}-{name}", "0".repeat(32))
    }

    #[test]
    fn a_module_as_what_it_makes() {
        let catalog = Catalog::new(["grafana", "coreutils", "curl"]);
        let mut c = conv(&catalog);
        c.texts.insert(h("config.ini"), format!("[paths]\ndata = /var/lib/grafana\nplugins = {}/share/x\n", h("grafana-13.3.0")));
        c.texts.insert(h("unit-script-pre/bin/pre"), format!("#!{}/bin/bash -e\n{}/bin/curl example.org\n", h("bash-5.3"), h("curl-8.0")));
        let m = Module {
            made: serde_json::json!({
                "units": { "grafana": {
                    "enable": true, "wantedBy": ["multi-user.target"],
                    "path": [{ "__pkg": { "name": "coreutils-9.12", "pname": "coreutils" } }],
                    "unitConfig": { "Description": "Grafana", "After": "network-online.target", "Wants": "network-online.target" },
                    "serviceConfig": { "User": "grafana", "ExecStart": format!("{}/bin/grafana server -config {}", h("grafana-13.3.0"), h("config.ini")), "ExecStartPre": [h("unit-script-pre/bin/pre")], "UMask": "0027", "CapabilityBoundingSet": [""] },
                } },
                "users": { "grafana": { "description": "Grafana user", "group": "grafana", "home": "/var/lib/grafana" } },
                "groups": { "grafana": {} }, "etc": {}, "sysctl": { "net.core.somaxconn": 512 }, "udevRules": ["\n  KERNEL==\"x\"\n"], "polkitRules": ["polkit.x;"], "tmpfiles": { "rules": ["d /var/lib/grafana 0750 grafana grafana -"] },
            }),
            ..Default::default()
        };
        let mut r = Reader::new(Some(Tier::System));
        r.service_module("grafana", &m, &mut c).unwrap();
        let s = &r.found.services["grafana"];
        assert_eq!((s["run"].as_str(), s["user"].as_str(), s["description"].as_str()), (Some("grafana server -config /etc/grafana/config.ini"), Some("grafana"), Some("Grafana")), "{s:?}");
        assert_eq!(s["systemd"]["Service"]["ExecStartPre"], "/usr/bin/env bash -e -c \"curl example.org\\n\"");
        assert_eq!(s["systemd"]["Service"]["CapabilityBoundingSet"], "");
        assert_eq!(s["after"][0], "network-online.target");
        assert!(r.found.etc_files["/etc/grafana/config.ini"].as_str().unwrap().contains("plugins = /nix/var/nami/profiles/default/share/x"));
        assert_eq!(r.found.etc_files[nixos::SYSUSERS], "g grafana -\nu grafana - \"Grafana user\" /var/lib/grafana\n");
        assert_eq!((&r.found.etc_files[nixos::SYSCTL], &r.found.etc_files[nixos::UDEV_RULES]), (&Value::from("net.core.somaxconn = 512\n"), &Value::from("KERNEL==\"x\"\n")));
        assert_eq!(r.found.etc_files["/etc/polkit-1/rules.d/60-nami-grafana.rules"], "polkit.x;");
        assert_eq!(r.found.etc_files[nixos::TMPFILES], "d /var/lib/grafana 0750 grafana grafana -\n");
        assert_eq!(r.found.packages.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["grafana", "curl"]);
    }

    #[test]
    fn a_module_that_isnt_exact_is_left_whole() {
        let catalog = Catalog::new(["hello"]);
        let mut c = conv(&catalog);
        let unit = |start: String| serde_json::json!({ "units": { "x": { "enable": true, "wantedBy": ["multi-user.target"], "serviceConfig": { "ExecStart": start, "User": "x" } } }, "users": { "x": {} } });
        let mut r = Reader::new(Some(Tier::System));
        let mut why = |made: J, also: Vec<String>| r.service_module("x", &Module { made, also, ..Default::default() }, &mut c).unwrap_err();
        assert_eq!(why(unit(h("mine-1.0/bin/mine")), Vec::new()), "mine-1.0 is something only Nix builds");
        assert_eq!(why(unit(h("hello-1.0/bin/hello")), vec!["systemd.paths".into()]), "its module also sets up systemd.paths");
        let mut needs = unit(h("hello-1.0/bin/hello"));
        needs["units"]["x"]["unitConfig"] = serde_json::json!({ "Requires": "postgresql.service" });
        assert_eq!(why(needs, Vec::new()), "x.service needs postgresql.service, which isn't converted");
        assert!(r.found.services.is_empty() && r.found.etc_files.is_empty() && r.found.packages.is_empty(), "{:?}", r.found);
    }

    #[test]
    fn sockets_startup_timers_and_changes() {
        let catalog = Catalog::new(["hello"]);
        let mut c = conv(&catalog);
        let exec = h("hello-1.0/bin/hello");
        let m = |made: J| Module { made, ..Default::default() };
        let mut r = Reader::new(Some(Tier::System));
        r.service_module("sock", &m(serde_json::json!({
            "units": { "sock": { "enable": true, "unitConfig": { "Requires": "sock.socket" }, "serviceConfig": { "ExecStart": exec } } },
            "sockets": { "sock": { "enable": true, "wantedBy": ["sockets.target"], "listenStreams": ["/run/sock"], "socketConfig": { "SocketMode": "0660" } } },
        })), &mut c).unwrap();
        let s = &r.found.services["sock"];
        assert_eq!((s["systemd"]["Socket"]["ListenStream"].as_str(), s["systemd"]["Socket"]["SocketMode"].as_str(), s.get("enable")), (Some("/run/sock"), Some("0660"), None), "{s:?}");
        r.service_module("tick", &m(serde_json::json!({
            "units": { "tick": { "enable": true, "serviceConfig": { "ExecStart": exec } } },
            "timers": { "tick": { "enable": true, "wantedBy": ["timers.target"], "timerConfig": { "OnBootSec": "5min" } } },
            "sockets": {},
        })), &mut c).unwrap();
        let s = &r.found.services["tick"];
        assert_eq!((s["systemd"]["Timer"]["OnBootSec"].as_str(), s.get("at"), s.get("enable")), (Some("5min"), None, None), "{s:?}");
        r.service_module("net", &m(serde_json::json!({
            "units": { "systemd-networkd": { "enable": true, "wantedBy": ["multi-user.target"], "serviceConfig": { "Restart": "always" }, "environment": { "A": "b" } } , "net": { "enable": true, "wantedBy": ["multi-user.target"], "serviceConfig": { "ExecStart": exec } } },
        })), &mut c).unwrap();
        let s = &r.found.services["systemd-networkd.service"];
        assert_eq!((s["restart"].as_str(), s["env"]["A"].as_str(), s.get("user"), s.get("enable")), (Some("always"), Some("b"), None, None), "{s:?}");
        let why = r.service_module("x", &m(serde_json::json!({ "units": { "tor": { "enable": true, "serviceConfig": { "Restart": "always" } } } })), &mut c).unwrap_err();
        assert_eq!(why, "its module changes tor.service, another package's");
    }
}
