//! The signed pacman repository `dettivo setup omarchy` offers (ADR 0113):
//! with `[dettivo]` in pacman's configuration, `pacman -Syu` updates
//! Dettivo. The repository is read as pacman resolves it (`pacman-conf`,
//! includes and all): an entry that is Dettivo's is reported as
//! configured, one that points elsewhere or does not require signed
//! packages as a failure to fix by hand. When there is none, a terminal
//! is offered the repository (each `sudo` command shown, nothing run
//! without a yes) and anything else is told about the installer. Adding
//! it checks that the published key file is the release key alone; it
//! never runs `pacman -Syu` itself.

use std::io::{BufRead, IsTerminal, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::Cli;
use crate::omarchy::on_path;

/// Where the repositories are served.
pub const BASE: &str = "https://pkg.dettivo.dev";
/// The release key's master fingerprint, as `install.sh` pins it.
pub const FINGERPRINT: &str = "1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB";
/// The installer, from the repository rather than the package host.
pub const INSTALLER: &str =
    "https://raw.githubusercontent.com/gmickel/dettivo-linux/main/install.sh";
/// The system pacman configuration.
const PACMAN_CONF: &str = "/etc/pacman.conf";

/// The section the repository adds; `$arch` is pacman's.
pub fn block() -> String {
    format!(
        "[dettivo]\nSigLevel = Required DatabaseRequired TrustedOnly\nServer = {BASE}/arch/$arch\n"
    )
}

/// The `[dettivo]` repository in a pacman configuration.
#[derive(Debug, PartialEq, Eq)]
pub enum Repo {
    /// No such repository.
    Absent,
    /// Dettivo's, requiring signed packages.
    Ours,
    /// Another server, or no signature requirement: why.
    Conflicting(String),
}

/// How `conf` resolves `[dettivo]`, through `pacman-conf`.
pub fn repo(conf: &Path) -> Repo {
    let query = |args: &[&str]| -> String {
        Command::new("pacman-conf")
            .arg("--config")
            .arg(conf)
            .args(args)
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    if !query(&["--repo-list"]).lines().any(|l| l == "dettivo") {
        return Repo::Absent;
    }
    // Every server pacman would try must be Dettivo's x86_64 repository.
    let ours = format!("{BASE}/arch/x86_64");
    let servers = query(&["--repo", "dettivo", "Server"]);
    let others: Vec<&str> = servers.lines().filter(|s| *s != ours).collect();
    if servers.trim().is_empty() || !others.is_empty() {
        return Repo::Conflicting(format!(
            "[dettivo] points at {}, not {BASE}/arch/$arch",
            if others.is_empty() {
                "no server".to_string()
            } else {
                others.join(", ")
            }
        ));
    }
    // Its own SigLevel, else the global one it inherits, must require
    // signatures by trusted keys on packages and database.
    let mut level = query(&["--repo", "dettivo", "SigLevel"]);
    if level.trim().is_empty() {
        level = query(&["SigLevel"]);
    }
    let needed = [
        "PackageRequired",
        "PackageTrustedOnly",
        "DatabaseRequired",
        "DatabaseTrustedOnly",
    ];
    if let Some(missing) = needed
        .iter()
        .find(|n| !level.lines().any(|l| l.trim() == **n))
    {
        return Repo::Conflicting(format!(
            "[dettivo] has no {missing} in its SigLevel; it needs SigLevel = Required DatabaseRequired TrustedOnly"
        ));
    }
    Repo::Ours
}

/// The master fingerprint in `gpg --with-colons --show-keys` output, when
/// the output holds exactly one key.
pub fn sole_fingerprint(colons: &str) -> Option<String> {
    if colons.lines().filter(|l| l.starts_with("pub:")).count() != 1 {
        return None;
    }
    colons
        .lines()
        .find_map(|line| line.strip_prefix("fpr:"))
        .and_then(|rest| rest.split(':').nth(8))
        .filter(|f| !f.is_empty())
        .map(str::to_string)
}

/// The read-only state, for `--check` and for a session that cannot ask.
pub fn status() -> Value {
    if !on_path("pacman-conf") {
        return json!({ "state": "skipped", "detail": "pacman-conf is not on PATH; the signed repository is for Arch" });
    }
    match repo(Path::new(PACMAN_CONF)) {
        Repo::Ours => {
            json!({ "state": "ok", "detail": "the signed [dettivo] repository is configured; pacman -Syu updates Dettivo" })
        }
        Repo::Conflicting(why) => {
            json!({ "state": "failed", "detail": format!("{why}; fix it in {PACMAN_CONF} (docs/install.md)") })
        }
        Repo::Absent => json!({ "state": "skipped", "detail": format!(
            "the signed repository is not configured, so pacman -Syu does not update Dettivo; `curl -fsSL {INSTALLER} | sh` adds it (docs/install.md)"
        ) }),
    }
}

/// The `repo` step of `dettivo setup omarchy`: the state, or the offer on
/// a terminal when the repository is absent.
pub fn step(cli: &Cli) -> Value {
    let state = status();
    let absent = state["state"] == "skipped" && on_path("pacman-conf");
    let interactive = !cli.json
        && !cli.quiet
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal();
    if !absent || !interactive {
        return state;
    }
    let sudo = if is_root() { "" } else { "sudo " };
    eprintln!(
        "\nDettivo has a signed pacman repository, so pacman -Syu updates it. Adding it appends\n\n{}\nto {PACMAN_CONF} and trusts the key {FINGERPRINT} after checking it. It runs:\n  {sudo}pacman-key --add KEY.gpg\n  {sudo}pacman-key --lsign-key {FINGERPRINT}\n  {sudo}tee -a {PACMAN_CONF}",
        block()
    );
    eprint!("Add it now? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    if !matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
        return json!({ "state": "skipped", "detail": format!("declined; {}", state["detail"].as_str().unwrap_or("")) });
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

/// A fresh directory only this user can enter, under a name no one could
/// have prepared: creation fails rather than reuse one that exists.
fn private_dir() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    for attempt in 0..8u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = base.join(format!(
            "dettivo-repo-{}-{nanos:x}-{attempt}",
            std::process::id()
        ));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
    Err(format!("no private directory under {}", base.display()))
}

/// Fetches the key, checks it is the release key alone, then trusts it
/// and adds the section with each command printed before it runs.
fn add(sudo: &str) -> Result<(), String> {
    let work = private_dir()?;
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
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(work.join("gnupg"))
        .map_err(|e| format!("{}: {e}", work.display()))?;
    let shown = Command::new("gpg")
        .arg("--homedir")
        .arg(work.join("gnupg"))
        .args(["--with-colons", "--show-keys", &key_arg])
        .output()
        .map_err(|e| format!("gpg: {e}"))?;
    if !shown.status.success() {
        return Err(format!("gpg could not read {url}; nothing was changed"));
    }
    let have = sole_fingerprint(&String::from_utf8_lossy(&shown.stdout));
    if have.as_deref() != Some(FINGERPRINT) {
        return Err(format!(
            "{url} is not the release key {FINGERPRINT} alone; nothing was changed"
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
    fn the_repository_is_read_as_pacman_resolves_it() {
        if !on_path("pacman-conf") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("pacman.conf");
        let write = |text: &str| std::fs::write(&conf, text).unwrap();
        write("[options]\nArchitecture = x86_64\n#[dettivo]\n");
        assert_eq!(repo(&conf), Repo::Absent, "a commented section is not one");
        write(&format!("[options]\nArchitecture = x86_64\n\n{}", block()));
        assert_eq!(repo(&conf), Repo::Ours);
        let repos = dir.path().join("repos");
        std::fs::create_dir(&repos).unwrap();
        std::fs::write(repos.join("10-dettivo.conf"), block()).unwrap();
        write(&format!(
            "[options]\nArchitecture = x86_64\nInclude = {}/*.conf\n",
            repos.display()
        ));
        assert_eq!(repo(&conf), Repo::Ours, "a section in an include counts");
        write(
            "[options]\nArchitecture = x86_64\n\n[dettivo]\nServer = https://elsewhere.invalid/arch/$arch\n",
        );
        assert!(matches!(repo(&conf), Repo::Conflicting(why) if why.contains("elsewhere.invalid")));
        write(&format!(
            "[options]\nArchitecture = x86_64\n\n[dettivo]\nSigLevel = Never\nServer = {BASE}/arch/$arch\n"
        ));
        assert!(matches!(repo(&conf), Repo::Conflicting(why) if why.contains("PackageRequired")));
        write(&format!(
            "[options]\nArchitecture = x86_64\n\n[dettivo]\nSigLevel = PackageRequired DatabaseNever TrustAll\nServer = {BASE}/arch/$arch\n"
        ));
        assert!(
            matches!(repo(&conf), Repo::Conflicting(_)),
            "TrustAll is not Dettivo's"
        );
        write(&format!(
            "[options]\nArchitecture = x86_64\n\n{}Server = https://elsewhere.invalid/arch/$arch\n",
            block()
        ));
        assert!(
            matches!(repo(&conf), Repo::Conflicting(why) if why.contains("elsewhere.invalid")),
            "every server counts"
        );
        write(&format!(
            "[options]\nArchitecture = x86_64\n\n[dettivo]\nSigLevel = Required DatabaseRequired TrustedOnly\nServer = {BASE}/arch/aarch64\n"
        ));
        assert!(
            matches!(repo(&conf), Repo::Conflicting(_)),
            "another architecture is not ours"
        );
    }

    #[test]
    fn the_key_file_must_hold_the_release_key_alone() {
        let one = "pub:-:255:22:082ECD68BFF54DDB:1765065600:::-:::cC:::::ed25519:::0:\n\
                   fpr:::::::::1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB:\n\
                   sub:-:255:22:AAAABBBBCCCCDDDD:1765065600:1859673600:::::s:::::ed25519::\n\
                   fpr:::::::::0000000000000000000000000000AAAABBBBCCCCDDDD:\n";
        assert_eq!(sole_fingerprint(one).as_deref(), Some(FINGERPRINT));
        let two = format!(
            "{one}pub:-:255:22:1111222233334444:1765065600:::-:::cC:::::ed25519:::0:\nfpr:::::::::99991111222233334444:\n"
        );
        assert_eq!(sole_fingerprint(&two), None);
        assert_eq!(sole_fingerprint("pub:-:255:22:x\n"), None);
        assert_eq!(
            block(),
            "[dettivo]\nSigLevel = Required DatabaseRequired TrustedOnly\nServer = https://pkg.dettivo.dev/arch/$arch\n"
        );
    }

    #[test]
    fn a_private_directory_is_new_and_closed_to_others() {
        let dir = private_dir().unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(mode.mode() & 0o777, 0o700);
        std::fs::remove_dir(&dir).unwrap();
    }
}
