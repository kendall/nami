//! NixOS settings that have a place on any Linux: kernel and device settings as /etc
//! drop-ins, system-wide environment variables, and what `programs.*` modules add.

use serde_yaml::{Mapping, Value};

use super::Reader;
use crate::nix::expr::Val;

pub const SYSCTL: &str = "/etc/sysctl.d/60-nami.conf";
pub const MODULES_LOAD: &str = "/etc/modules-load.d/60-nami.conf";
pub const MODPROBE: &str = "/etc/modprobe.d/60-nami.conf";
pub const TMPFILES: &str = "/etc/tmpfiles.d/60-nami.conf";
pub const SSH_CONFIG: &str = "/etc/ssh/ssh_config.d/60-nami.conf";
pub const SSH_KNOWN_HOSTS: &str = "/etc/ssh/ssh_known_hosts";
pub const SYSUSERS: &str = "/etc/sysusers.d/60-nami.conf";
pub const UDEV_RULES: &str = "/etc/udev/rules.d/99-nami.rules";
pub const ENVIRONMENT_D: &str = "/etc/environment.d/61-nami-env.conf"; // 60-nami.conf is the installer's
pub const PROFILE_D: &str = "/etc/profile.d/nami-env.sh";

/// Compositors and desktops whose NixOS module also registers a login session: login screens
/// list sessions from /usr/share/{wayland-,x}sessions.
const SESSIONS: &[&str] = &["niri", "hyprland", "sway", "river", "wayfire", "labwc", "miracle-wm", "cosmic", "uwsm", "i3", "qtile"];

/// NixOS `programs.<name>` modules: packages they add besides their own, and a user unit
/// they start.
struct Program {
    name: &'static str,
    packages: &'static [&'static str],
    /// (unit, package) enabled for every user unless `systemd.enable = false`.
    user_unit: Option<(&'static str, &'static str)>,
    flags: &'static [(&'static str, &'static str)],
    /// Options with nothing to convert (built in, or the module's internals).
    quiet: &'static [&'static str],
}

const PROGRAMS: &[Program] = &[
    Program {
        name: "dms-shell",
        packages: &["quickshell", "matugen", "cava"],
        user_unit: Some(("dms", "dux-shell")),
        flags: &[("enableSystemMonitoring", "dux-gop"), ("enableClipboardPaste", "wtype"), ("enableCalendarEvents", "khal")],
        quiet: &["systemd", "enableVPN", "enableDynamicTheming", "enableAudioWavelength", "enableBrightnessControl", "enableColorPicker", "enableSystemSound", "enableClipboard", "quickshell"],
    },
    Program { name: "hyprland", packages: &["xdg-desktop-portal-hyprland"], user_unit: None, flags: &[], quiet: &["xwayland", "withUWSM", "portalPackage"] },
    Program { name: "sway", packages: &["swaylock", "swayidle", "foot", "wmenu", "grim", "brightnessctl"], user_unit: None, flags: &[], quiet: &["wrapperFeatures", "xwayland"] },
    Program { name: "niri", packages: &["xdg-desktop-portal-gnome"], user_unit: None, flags: &[], quiet: &[] },
    Program { name: "thunar", packages: &[], user_unit: None, flags: &[], quiet: &[] },
    Program { name: "steam", packages: &[], user_unit: None, flags: &[], quiet: &["remotePlay", "dedicatedServer", "localNetworkGameTransfers", "gamescopeSession", "extest", "protontricks"] },
];

impl Reader {
    /// NixOS `programs.<name>`: what its module does besides installing the package. True:
    /// the option is handled.
    pub(super) fn nixos_program_option(&mut self, name: &str, k: &str, v: &Val) -> bool {
        let what = format!("programs.{name}.{k}");
        let on = matches!(v, Val::Bool(true));
        if let Some(p) = PROGRAMS.iter().find(|p| p.name == name) {
            if let Some((_, pkg)) = p.flags.iter().find(|(f, _)| *f == k) {
                if on {
                    self.found.package(pkg, &what);
                }
                return true;
            }
            if p.quiet.contains(&k) {
                return true;
            }
        }
        match (name, k) {
            (_, "openFirewall") => {
                if on {
                    self.found.skip(what, "nami doesn't manage the firewall: open its ports with the distro's firewall tool (ufw, firewalld)");
                }
            }
            ("firefox", "policies") => match self.ev.to_yaml(v) {
                Ok(p) => {
                    let policies = Value::Mapping(Mapping::from_iter([(Value::String("policies".into()), p)]));
                    self.found.etc_files.entry("/etc/firefox/policies/policies.json".into()).or_insert(policies);
                }
                Err(why) => self.found.skip(what, why),
            },
            ("chromium", "extraOpts") => match self.ev.to_yaml(v) {
                Ok(p) => {
                    self.found.etc_files.entry("/etc/chromium/policies/managed/nami.json".into()).or_insert(p);
                }
                Err(why) => self.found.skip(what, why),
            },
            ("git", "config") => match self.ev.to_yaml(v) {
                // A list of sets is NixOS's way to order sections; one set is the usual.
                Ok(c @ Value::Mapping(_)) => {
                    self.found.etc_files.entry("/etc/gitconfig".into()).or_insert(c);
                }
                Ok(Value::Sequence(list)) => {
                    let mut all = Mapping::new();
                    for item in list {
                        if let Value::Mapping(m) = item {
                            super::merge_yaml(&mut all, m);
                        }
                    }
                    self.found.etc_files.entry("/etc/gitconfig".into()).or_insert(Value::Mapping(all));
                }
                Ok(_) => self.found.skip(what, "not a set of settings"),
                Err(why) => self.found.skip(what, why),
            },
            ("tmux", "extraConfig") => match v {
                Val::Str(text, true) => {
                    self.found.etc_files.entry("/etc/tmux.conf".into()).or_insert(Value::String(text.clone()));
                }
                _ => self.found.skip(what, "refers to values only Nix knows"),
            },
            ("ssh", "extraConfig") => match v {
                Val::Str(text, true) => {
                    self.found.etc_files.entry(SSH_CONFIG.into()).or_insert(Value::String(text.clone()));
                    self.found.warn(format!("{SSH_CONFIG}: ssh reads it only if /etc/ssh/ssh_config has `Include /etc/ssh/ssh_config.d/*.conf` (Debian, Ubuntu, Fedora, Arch and macOS have it)"));
                }
                _ => self.found.skip(what, "refers to values only Nix knows"),
            },
            ("ssh", "knownHosts") => {
                let mut lines = String::new();
                for (host, t) in self.attrs(v) {
                    let h = self.force(&t);
                    let get = |r: &Self, k: &str| r.ev.select(&h, k).filter(|v| !matches!(v, Val::Null));
                    let key = match (get(self, "publicKey"), get(self, "publicKeyFile")) {
                        (Some(Val::Str(k, true)), _) => Some(k),
                        (_, Some(Val::Path(p))) => std::fs::read_to_string(p).ok(),
                        _ => None,
                    };
                    let names = get(self, "hostNames").and_then(|n| self.strs(&n)).unwrap_or_else(|| vec![host.clone()]);
                    let more = get(self, "extraHostNames").and_then(|n| self.strs(&n)).unwrap_or_default();
                    let Some(key) = key else {
                        self.found.skip(format!("{what}.{host}"), "its public key isn't readable");
                        continue;
                    };
                    let ca = if matches!(get(self, "certAuthority"), Some(Val::Bool(true))) { "@cert-authority " } else { "" };
                    lines += &format!("{ca}{} {}\n", [names, more].concat().join(","), key.trim());
                }
                if !lines.is_empty() {
                    self.found.etc_files.entry(SSH_KNOWN_HOSTS.into()).or_insert(Value::String(lines));
                }
            }
            ("zsh" | "bash" | "fish", _) => self.found.skip(what, format!("{name} set up for every user: put it in each person's user.nami, under shell.{name}")),
            _ => return false,
        }
        true
    }

    pub(super) fn nixos_program_extras(&mut self, name: &str, m: &std::collections::BTreeMap<String, crate::nix::expr::Thunk>) {
        let what = format!("programs.{name}");
        if SESSIONS.contains(&name) {
            self.found.warn(format!(
                "{what}: the login screen lists sessions from /usr/share/wayland-sessions, so it only offers {name} if the distro's own {name} package is installed (nami's works once you're in it)"
            ));
        }
        let Some(p) = PROGRAMS.iter().find(|p| p.name == name) else { return };
        for pkg in p.packages {
            self.found.package(pkg, &format!("{what}.enable"));
        }
        if let Some((unit, pkg)) = p.user_unit {
            let systemd = m.get("systemd").map(|t| self.force(t));
            let off = systemd.as_ref().and_then(|s| self.ev.select(s, "enable")).is_some_and(|e| matches!(e, Val::Bool(false)));
            if !off {
                let value = Value::Mapping(Mapping::from_iter([(Value::String("package".into()), Value::String(pkg.into()))]));
                self.add_service(unit, value, &what, true);
            }
        }
    }

    /// A key of system.nami for the computer itself, which another distribution sets its own way.
    fn os_key(&mut self, key: &str, value: String, elsewhere: &str) {
        self.found.elsewhere.push((key.into(), format!("{elsewhere} {value}")));
        self.found.top.push((vec![key.into()], Value::String(value)));
    }

    /// NixOS settings for the OS itself (timezone, hostname, locale, keymap). False: nothing to say.
    pub(super) fn nixos_os(&mut self, k: &str, v: &Val) -> bool {
        let get = |r: &Self, path: &[&str]| {
            let mut cur = v.clone();
            for p in path {
                cur = r.ev.select(&cur, p)?;
            }
            Some(cur)
        };
        let text = |r: &Self, path: &[&str]| get(r, path).and_then(|v| v.str().map(String::from)).filter(|s| !s.is_empty());
        let before = self.found.top.len();
        match k {
            "time" => {
                if let Some(tz) = text(self, &["timeZone"]) {
                    self.os_key("timezone", tz, "sudo timedatectl set-timezone");
                }
            }
            "networking" => {
                if let Some(h) = text(self, &["hostName"]) {
                    self.os_key("hostname", h, "sudo hostnamectl set-hostname");
                }
            }
            "i18n" => {
                if let Some(l) = text(self, &["defaultLocale"]) {
                    self.os_key("language", l, "sudo localectl set-locale");
                }
            }
            _ => {}
        }
        let mut said = self.found.top.len() > before;
        let mut hint = |r: &mut Self, what: &str, why: String| {
            r.found.skip(what, why);
            said = true;
        };
        match k {
            "time" => {
                if matches!(get(self, &["hardwareClockInLocalTime"]), Some(Val::Bool(true))) {
                    hint(self, "time.hardwareClockInLocalTime", "the distro's: `sudo timedatectl set-local-rtc 1`".into());
                }
            }
            "networking" => {
                if let Some(hosts) = text(self, &["extraHosts"]) {
                    hint(self, "networking.extraHosts", format!("/etc/hosts is the distro's: add these lines to it: {}", hosts.trim().replace('\n', "; ")));
                }
                if let Some(f) = get(self, &["firewall"]) {
                    self.firewall(&f);
                }
                let rest: Vec<String> = self.attrs(v).into_iter().map(|(k, _)| k).filter(|k| !["hostName", "extraHosts", "firewall", "hostId"].contains(&k.as_str())).collect();
                if !rest.is_empty() {
                    hint(self, "networking", format!("{}: networking is the distro's (NetworkManager on most desktops)", rest.join(", ")));
                }
            }
            "i18n" => {
                let mut vars: Vec<String> = Vec::new();
                for (lc, t) in get(self, &["extraLocaleSettings"]).map(|e| self.attrs(&e)).unwrap_or_default() {
                    if let Some(l) = self.force(&t).str() {
                        vars.push(format!("{lc}={l}"));
                    }
                }
                if !vars.is_empty() {
                    hint(self, "i18n.extraLocaleSettings", format!("the distro's: set it once with `sudo localectl set-locale {}` (the locales have to be generated: locale-gen on Debian and Arch)", vars.join(" ")));
                }
                if get(self, &["inputMethod"]).is_some() {
                    hint(self, "i18n.inputMethod", "the distro's input method framework (ibus, fcitx5): install and pick it in its settings".into());
                }
            }
            "console" => {
                if let Some(km) = text(self, &["keyMap"]) {
                    hint(self, "console.keyMap", format!("the distro's: `sudo localectl set-keymap {km}`"));
                }
            }
            _ => {}
        }
        said
    }

    /// Its open ports, as nami's `firewall` package has them on namiOS and ufw elsewhere.
    fn firewall(&mut self, v: &Val) {
        let mut ports: Vec<String> = Vec::new();
        let mut rest: Vec<String> = Vec::new();
        for (k, t) in self.attrs(v) {
            let fv = self.force(&t);
            let proto = if k.contains("TCP") { "tcp" } else { "udp" };
            match k.as_str() {
                "allowedTCPPorts" | "allowedUDPPorts" => ports.extend(self.ev.list(&fv).iter().filter_map(|p| match p {
                    Val::Int(n) => Some(format!("{proto} {n}")),
                    _ => None,
                })),
                "allowedTCPPortRanges" | "allowedUDPPortRanges" => {
                    for r in self.ev.list(&fv) {
                        if let (Some(Val::Int(a)), Some(Val::Int(b))) = (self.ev.select(&r, "from"), self.ev.select(&r, "to")) {
                            ports.push(format!("{proto} {a}-{b}"));
                        }
                    }
                }
                "enable" => {
                    if matches!(fv, Val::Bool(false)) {
                        return;
                    }
                }
                _ => rest.push(k),
            }
        }
        if !ports.is_empty() {
            ports.dedup();
            let ufw: Vec<String> = ports.iter().filter_map(|p| p.split_once(' ')).map(|(proto, p)| format!("sudo ufw allow {}/{proto}", p.replace('-', ":"))).collect();
            let conf: Vec<String> = ports.iter().map(|p| format!("\"{p}\"")).collect();
            self.found.skip("networking.firewall", format!("open ports: on namiOS, `NixOS [{}]` under `allow` in /etc/firewall/firewall.conf; elsewhere `{}`", conf.join(" "), ufw.join(" && ")));
        }
        if !rest.is_empty() {
            self.found.skip("networking.firewall", format!("{}: the distribution's firewall has its own rules", rest.join(", ")));
        }
    }

    pub(super) fn xkb_hint(&mut self, xserver: &Val) {
        let Some(xkb) = self.ev.select(xserver, "xkb") else { return };
        let Some(layout) = self.ev.select(&xkb, "layout").and_then(|l| l.str().map(String::from)) else { return };
        let variant = self.ev.select(&xkb, "variant").and_then(|l| l.str().map(String::from)).unwrap_or_default();
        // `us,dk` with `intl,`: a variant for each layout.
        let variants: Vec<&str> = variant.split(',').collect();
        let keyboard: Vec<String> = layout.split(',').enumerate().map(|(i, l)| match variants.get(i).filter(|v| !v.is_empty()) {
            Some(v) => format!("{}({v})", l.trim()),
            None => l.trim().to_string(),
        }).collect();
        self.found.top.push((vec!["keyboard".into()], Value::String(keyboard.join(","))));
        self.found.elsewhere.push(("keyboard".into(), format!("sudo localectl set-x11-keymap {layout}{}", if variant.is_empty() { String::new() } else { format!(" \"\" {variant}") })));
        if let Some(o) = self.ev.select(&xkb, "options").and_then(|o| o.str().map(String::from)).filter(|o| !o.is_empty()) {
            self.found.skip("services.xserver.xkb.options", format!("{o}: set it in the desktop's keyboard settings"));
        }
    }

    /// The user units a `programs.<name>` module starts for everyone, as your own.
    pub(super) fn nixos_user_units(&mut self, name: &str, v: &Val) {
        let Some(p) = PROGRAMS.iter().find(|p| p.name == name) else { return };
        let Val::Attrs(m) = v else { return };
        if !matches!(m.get("enable").map(|t| self.force(t)), Some(Val::Bool(true))) {
            return;
        }
        if p.user_unit.is_some() {
            let packages = std::mem::take(&mut self.found.packages);
            self.nixos_program_extras(name, m);
            // Only the unit: the packages are the computer's.
            self.found.packages = packages;
        }
    }

    /// `boot.*`: kernel settings as /etc drop-ins. The bootloader, kernel and initrd are the distro's.
    pub(super) fn boot(&mut self, v: &Val) {
        for (k, t) in self.attrs(v) {
            let bv = self.force(&t);
            if matches!(bv, Val::Null) {
                continue;
            }
            let what = format!("boot.{k}");
            match k.as_str() {
                "kernel" => {
                    for (kk, t) in self.attrs(&bv) {
                        let kv = self.force(&t);
                        match kk.as_str() {
                            "sysctl" => {
                                let mut lines = String::new();
                                for (key, t) in self.attrs(&kv) {
                                    match self.force(&t) {
                                        Val::Str(s, true) => lines += &format!("{key} = {s}\n"),
                                        Val::Int(n) => lines += &format!("{key} = {n}\n"),
                                        Val::Bool(b) => lines += &format!("{key} = {}\n", u8::from(b)),
                                        Val::Null => {}
                                        _ => self.found.skip(format!("boot.kernel.sysctl.\"{key}\""), "refers to values only Nix knows"),
                                    }
                                }
                                if !lines.is_empty() {
                                    self.found.etc_files.entry(SYSCTL.into()).or_insert(Value::String(lines));
                                }
                            }
                            _ => self.found.skip(format!("boot.kernel.{kk}"), "the kernel is the distro's"),
                        }
                    }
                }
                "kernelModules" => match self.strs(&bv) {
                    Some(m) if !m.is_empty() => {
                        self.found.etc_files.entry(MODULES_LOAD.into()).or_insert(Value::String(m.join("\n") + "\n"));
                    }
                    Some(_) => {}
                    None => self.found.skip(what, "refers to values only Nix knows"),
                },
                "blacklistedKernelModules" | "extraModprobeConfig" => {
                    let text = match (k.as_str(), self.strs(&bv)) {
                        ("blacklistedKernelModules", Some(m)) => m.iter().map(|m| format!("blacklist {m}\n")).collect::<String>(),
                        ("extraModprobeConfig", Some(t)) => t.join("\n").trim_end().to_string() + "\n",
                        _ => {
                            self.found.skip(what, "refers to values only Nix knows");
                            continue;
                        }
                    };
                    let entry = self.found.etc_files.entry(MODPROBE.into()).or_insert(Value::String(String::new()));
                    if let Value::String(s) = entry {
                        if !s.is_empty() && !s.ends_with('\n') {
                            s.push('\n');
                        }
                        s.push_str(&text);
                    }
                }
                _ => self.found.skip(what, "the bootloader, kernel and initrd are the distro's"),
            }
        }
    }

    /// `systemd.tmpfiles.settings`, group -> path -> type -> fields, as tmpfiles.d's lines.
    pub(super) fn tmpfiles_settings(&self, v: &Val) -> Option<Vec<String>> {
        let mut lines = Vec::new();
        for (_, t) in self.attrs(v) {
            for (path, t) in self.attrs(&self.force(&t)) {
                for (ty, t) in self.attrs(&self.force(&t)) {
                    let e = self.force(&t);
                    let field = |f: &str| match self.ev.select(&e, f) {
                        Some(Val::Str(s, true)) if !s.is_empty() => Some(s),
                        Some(Val::Int(n)) => Some(n.to_string()),
                        Some(Val::Null) | None => Some("-".into()),
                        Some(Val::Str(s, _)) if s.is_empty() => Some("-".into()),
                        _ => None,
                    };
                    let fields: Vec<String> = ["mode", "user", "group", "age", "argument"].iter().map(|f| field(f)).collect::<Option<_>>()?;
                    lines.push(format!("{ty} {path} {}", fields.join(" ")).trim_end_matches(" -").to_string());
                }
            }
        }
        Some(lines)
    }

    pub(super) fn tmpfiles(&mut self, v: &Val) {
        let mut lines: Vec<String> = Vec::new();
        for (k, t) in self.attrs(v) {
            let tv = self.force(&t);
            match k.as_str() {
                "rules" => match self.strs(&tv) {
                    Some(r) => lines.extend(r),
                    None => self.found.skip("systemd.tmpfiles.rules", "refers to values only Nix knows"),
                },
                "settings" => match self.tmpfiles_settings(&tv) {
                    Some(l) => lines.extend(l),
                    None => self.found.skip("systemd.tmpfiles.settings", "refers to values only Nix knows"),
                },
                "packages" => self.found.skip("systemd.tmpfiles.packages", "tmpfiles.d rules from packages: copy the ones you need into a `files` entry under /etc/tmpfiles.d"),
                _ => self.found.skip(format!("systemd.tmpfiles.{k}"), "no nami equivalent"),
            }
        }
        if !lines.is_empty() {
            self.found.etc_files.entry(TMPFILES.into()).or_insert(Value::String(lines.join("\n") + "\n"));
        }
    }

    pub(super) fn udev(&mut self, m: &std::collections::BTreeMap<String, crate::nix::expr::Thunk>) {
        for (k, t) in m {
            let v = self.force(t);
            match (k.as_str(), &v) {
                (_, Val::Null) => {}
                ("extraRules", Val::Str(rules, true)) => {
                    self.found.etc_files.entry(UDEV_RULES.into()).or_insert(Value::String(rules.clone()));
                }
                ("extraRules", _) => self.found.skip("services.udev.extraRules", "refers to values only Nix knows"),
                ("packages", _) => {
                    for item in self.ev.list(&v) {
                        if let Val::Pkg(p) = &item {
                            self.found.note(p, "installed for its udev rules, but udev only reads those in /etc and /usr: copy its lib/udev/rules.d files into `files`, under /etc/udev/rules.d");
                        }
                        self.package(item, "services.udev.packages", false);
                    }
                }
                ("enable", _) => {}
                _ => self.found.skip(format!("services.udev.{k}"), "part of the OS, which the distro sets up"),
            }
        }
    }
}

/// System-wide environment variables for desktop sessions (environment.d) and login shells
/// (profile.d).
pub fn env_files(env: &std::collections::BTreeMap<String, String>) -> [(&'static str, String); 2] {
    let mut envd = String::from("# from your nami file (imported from NixOS's environment.variables / sessionVariables)\n");
    let mut sh = envd.clone();
    for (k, v) in env {
        envd += &format!("{k}={v}\n");
        sh += &format!("export {k}={}\n", crate::home::env_sh(v));
    }
    [(ENVIRONMENT_D, envd), (PROFILE_D, sh)]
}
