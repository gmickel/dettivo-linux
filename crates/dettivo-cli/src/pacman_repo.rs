//! The signed pacman repository `dettivo setup omarchy` offers (ADR 0113):
//! with `[dettivo]` in `/etc/pacman.conf`, `pacman -Syu` updates Dettivo.
//! The step reports the repository as configured, offers to add it on a
//! terminal (each `sudo` command shown, nothing run without a yes), and
//! otherwise names the installer that adds it. Adding it checks the
//! published key's fingerprint before pacman trusts it; it never runs
//! `pacman -Syu` itself.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::Cli;
use crate::omarchy::on_path;

/// Where the repositories are served.
pub const BASE: &str = "https://pkg.dettivo.dev";
/// The release key's master fingerprint, as `install.sh` pins it.
pub const FINGERPRINT: &str = "1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB";
/// The system pacman configuration.
const PACMAN_CONF: &str = "/etc/pacman.conf";

/// The section the repository adds; `$arch` is pacman's.
pub fn block() -> String {
    format!("[dettivo]\nSigLevel = Required DatabaseRequired\nServer = {BASE}/arch/$arch\n")
}

/// Whether `conf`, or a file it includes, has a `[dettivo]` section.
pub fn configured(conf: &Path) -> bool {
    configured_in(conf, 2)
}

fn configured_in(conf: &Path, depth: u8) -> bool {
    let Ok(text) = std::fs::read_to_string(conf) else {
        return false;
    };
    text.lines().map(str::trim).any(|line| {
        if line == "[dettivo]" {
            return true;
        }
        let Some(target) = line
            .strip_prefix("Include")
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix('='))
        else {
            return false;
        };
        depth > 0
            && included(target.trim())
                .iter()
                .any(|path| configured_in(path, depth - 1))
    })
}

/// The files an `Include` names: one path, or a `*` pattern in its last
/// component.
fn included(pattern: &str) -> Vec<PathBuf> {
    let path = Path::new(pattern);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let Some((prefix, suffix)) = name.split_once('*') else {
        return vec![path.to_path_buf()];
    };
    let dir = path.parent().unwrap_or(Path::new("/"));
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.len() >= prefix.len() + suffix.len()
                    && n.starts_with(prefix)
                    && n.ends_with(suffix)
            })
        })
        .collect();
    found.sort();
    found
}

/// The master fingerprint in `gpg --with-colons --show-keys` output.
pub fn fingerprint_of(colons: &str) -> Option<String> {
    colons
        .lines()
        .find_map(|line| line.strip_prefix("fpr:"))
        .and_then(|rest| rest.split(':').nth(8))
        .filter(|f| !f.is_empty())
        .map(str::to_string)
}

/// The `repo` step of `dettivo setup omarchy`.
pub fn step(cli: &Cli) -> Value {
    if !on_path("pacman") {
        return json!({ "state": "skipped", "detail": "pacman is not on PATH; the signed repository is for Arch" });
    }
    if configured(Path::new(PACMAN_CONF)) {
        return json!({ "state": "ok", "detail": "the signed [dettivo] repository is configured; pacman -Syu updates Dettivo" });
    }
    let hint = format!(
        "the signed repository is not configured, so pacman -Syu does not update Dettivo; `curl -fsSL {BASE}/install.sh | sh` adds it (docs/install.md)"
    );
    let interactive = !cli.json
        && !cli.quiet
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal();
    if !interactive {
        return json!({ "state": "skipped", "detail": hint });
    }
    let sudo = if is_root() { "" } else { "sudo " };
    eprintln!(
        "\nDettivo has a signed pacman repository, so pacman -Syu updates it. Adding it appends\n\n{}\nto {PACMAN_CONF} and trusts the key {FINGERPRINT} after checking it. It runs:\n  {sudo}pacman-key --add <key>\n  {sudo}pacman-key --lsign-key {FINGERPRINT}\n  {sudo}tee -a {PACMAN_CONF}",
        block()
    );
    eprint!("Add it now? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    if !matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
        return json!({ "state": "skipped", "detail": format!("declined; {hint}") });
    }
    match add(sudo) {
        Ok(()) => {
            json!({ "state": "ok", "detail": "added the signed [dettivo] repository; pacman -Syu now updates Dettivo" })
        }
        Err(why) => json!({ "state": "failed", "detail": why }),
    }
}

fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
}

/// Fetches the key, checks its fingerprint, then trusts it and adds the
/// section with each command printed before it runs.
fn add(sudo: &str) -> Result<(), String> {
    let work = std::env::temp_dir().join(format!("dettivo-repo-{}", std::process::id()));
    std::fs::create_dir_all(work.join("gnupg")).map_err(|e| format!("{}: {e}", work.display()))?;
    let result = add_in(&work, sudo);
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn add_in(work: &Path, sudo: &str) -> Result<(), String> {
    let key = work.join("KEY.gpg");
    let key_arg = key.to_string_lossy().into_owned();
    let url = format!("{BASE}/KEY.gpg");
    let fetched = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "-o", &key_arg, &url])
        .status();
    if !fetched.is_ok_and(|s| s.success()) {
        return Err(format!("{url} did not download"));
    }
    let shown = Command::new("gpg")
        .arg("--homedir")
        .arg(work.join("gnupg"))
        .args(["--with-colons", "--show-keys", &key_arg])
        .output()
        .map_err(|e| format!("gpg: {e}"))?;
    let have = fingerprint_of(&String::from_utf8_lossy(&shown.stdout));
    if have.as_deref() != Some(FINGERPRINT) {
        return Err(format!(
            "{url} is {}, not the release key {FINGERPRINT}; nothing was changed",
            have.unwrap_or_else(|| "not a key".into())
        ));
    }
    run(sudo, &["pacman-key", "--add", &key_arg], None)?;
    run(sudo, &["pacman-key", "--lsign-key", FINGERPRINT], None)?;
    run(
        sudo,
        &["tee", "-a", PACMAN_CONF],
        Some(&format!("\n{}", block())),
    )
}

/// Runs one command, through sudo unless root, on the terminal.
fn run(sudo: &str, args: &[&str], input: Option<&str>) -> Result<(), String> {
    eprintln!("+ {sudo}{}", args.join(" "));
    let mut command = if sudo.is_empty() {
        Command::new(args[0])
    } else {
        let mut c = Command::new("sudo");
        c.arg(args[0]);
        c
    };
    command.args(&args[1..]);
    if input.is_some() {
        command.stdin(Stdio::piped()).stdout(Stdio::null());
    }
    let mut child = command.spawn().map_err(|e| format!("{}: {e}", args[0]))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("{}: {e}", args[0]))?;
    }
    let status = child.wait().map_err(|e| format!("{}: {e}", args[0]))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("`{sudo}{}` failed with {status}", args.join(" ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_section_is_found_in_the_file_or_an_include() {
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("pacman.conf");
        std::fs::write(
            &conf,
            "[options]\n#[dettivo]\n[core]\nInclude = /etc/pacman.d/mirrorlist\n",
        )
        .unwrap();
        assert!(!configured(&conf), "a commented section is not one");
        std::fs::write(&conf, format!("[options]\n\n{}", block())).unwrap();
        assert!(configured(&conf));
        let repos = dir.path().join("repos");
        std::fs::create_dir(&repos).unwrap();
        std::fs::write(repos.join("10-dettivo.conf"), block()).unwrap();
        std::fs::write(
            &conf,
            format!("[options]\nInclude = {}/*.conf\n", repos.display()),
        )
        .unwrap();
        assert!(configured(&conf), "a section in an included file counts");
        std::fs::write(
            &conf,
            format!("[options]\nInclude = {}/*.list\n", repos.display()),
        )
        .unwrap();
        assert!(!configured(&conf));
        assert!(!configured(&dir.path().join("missing.conf")));
    }

    #[test]
    fn the_fingerprint_is_the_master_key_s_and_the_block_keeps_pacman_s_arch() {
        let colons = "pub:-:255:22:082ECD68BFF54DDB:1765065600:::-:::cC:::::ed25519:::0:\n\
                      fpr:::::::::1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB:\n\
                      sub:-:255:22:AAAABBBBCCCCDDDD:1765065600:1859673600:::::s:::::ed25519::\n\
                      fpr:::::::::0000000000000000000000000000AAAABBBBCCCCDDDD:\n";
        assert_eq!(fingerprint_of(colons).as_deref(), Some(FINGERPRINT));
        assert_eq!(fingerprint_of("pub:-:255:22:x\n"), None);
        assert_eq!(
            block(),
            "[dettivo]\nSigLevel = Required DatabaseRequired\nServer = https://pkg.dettivo.dev/arch/$arch\n"
        );
    }
}
