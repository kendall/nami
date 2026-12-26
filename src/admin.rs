//! How this computer's administrator runs a command. nami's messages are written with `sudo`;
//! before one is shown, it is said as it can be run here: a computer may have doas instead, or
//! neither, and root needs nothing in front.

use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Sudo,
    Doas,
    /// Logged in as root.
    Root,
    /// Neither sudo nor doas: a root shell.
    RootShell,
}

fn how_of(root: bool, came_by: Option<How>, has: impl Fn(&str) -> bool) -> How {
    match came_by {
        Some(h) => h,
        None if root => How::Root,
        None if has("sudo") => How::Sudo,
        None if has("doas") => How::Doas,
        None => How::RootShell,
    }
}

/// How the person reading this becomes root.
pub fn how() -> How {
    static HOW: std::sync::OnceLock<How> = std::sync::OnceLock::new();
    // The tests' words are the ones in the code, on any computer.
    if cfg!(test) {
        return How::Sudo;
    }
    *HOW.get_or_init(|| {
        let set = |k: &str| std::env::var(k).is_ok_and(|v| !v.is_empty());
        let came_by = if set("SUDO_USER") { Some(How::Sudo) } else if set("DOAS_USER") { Some(How::Doas) } else { None };
        // The daemon runs nami as root for someone who isn't.
        let root = crate::profile::is_root() && !set("NAMI_FOR");
        how_of(root, came_by, |name| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            std::env::split_paths(&path).chain(["/run/wrappers/bin", "/usr/bin", "/usr/local/bin"].map(Into::into)).any(|d| d.join(name).is_file())
        })
    })
}

/// A message with its `sudo` commands as this computer runs them.
pub fn said(text: &str) -> Cow<'_, str> {
    said_as(text, how())
}

fn said_as(text: &str, how: How) -> Cow<'_, str> {
    if how == How::Sudo || !text.contains("sudo nami ") {
        return Cow::Borrowed(text);
    }
    match how {
        How::Doas => Cow::Owned(text.replace("sudo nami ", "doas nami ")),
        How::Root => Cow::Owned(text.replace("sudo nami ", "nami ")),
        _ => Cow::Owned(text.replace("sudo nami ", "nami ") + " (as root)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_an_administrator_runs_a_command() {
        let has = |names: &'static [&'static str]| move |n: &str| names.contains(&n);
        assert_eq!(how_of(false, None, has(&["sudo", "doas"])), How::Sudo);
        assert_eq!(how_of(false, None, has(&["doas"])), How::Doas);
        assert_eq!(how_of(false, None, has(&[])), How::RootShell);
        assert_eq!(how_of(true, None, has(&["sudo"])), How::Root);
        assert_eq!(how_of(true, Some(How::Sudo), has(&["sudo"])), How::Sudo);
        assert_eq!(how_of(true, Some(How::Doas), has(&["doas"])), How::Doas);
    }

    #[test]
    fn commands_are_said_as_they_run_here() {
        let t = "  Undo with sudo nami undo";
        assert_eq!(said_as(t, How::Sudo), t);
        assert_eq!(said_as(t, How::Doas), "  Undo with doas nami undo");
        assert_eq!(said_as(t, How::Root), "  Undo with nami undo");
        assert_eq!(said_as(t, How::RootShell), "  Undo with nami undo (as root)");
        assert_eq!(said_as("Installed with sudo", How::RootShell), "Installed with sudo");
    }
}
