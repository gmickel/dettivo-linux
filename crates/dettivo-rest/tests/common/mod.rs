//! Shared helpers for the REST shim tests: a seeded daemon in a private
//! XDG tree with QA mode and the mock inserter on, `[rest]` enabled on an
//! ephemeral port with a known token, and a one-line socket client.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

/// The token every test daemon expects.
pub const TOKEN: &str = "rest-test-token-0123456789";

/// The daemon binary: built beside this crate's test binary by `cargo
/// test --workspace`; built on demand when a single-crate run skipped it.
pub fn daemon_binary() -> PathBuf {
    static DAEMON: OnceLock<PathBuf> = OnceLock::new();
    DAEMON
        .get_or_init(|| {
            let exe = std::env::current_exe().unwrap();
            let profile = target_profile_dir(&exe);
            let candidate = profile.join("dettivod");
            if candidate.is_file() {
                candidate
            } else {
                build_daemon(&profile)
            }
        })
        .clone()
}

/// Builds dettivod in the profile the tests were built with and answers
/// the executable cargo reports, which is right wherever the target and
/// build directories are.
fn build_daemon(profile: &Path) -> PathBuf {
    let out = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(build_args(profile))
        .stderr(Stdio::inherit())
        .output()
        .expect("cargo build -p dettivod");
    assert!(out.status.success(), "cargo build -p dettivod failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "dettivod")
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
        .expect("cargo build -p dettivod reported no dettivod executable")
}

/// The `cargo build` arguments for dettivod in the profile whose directory
/// is `profile`: `debug` is the dev profile, any other directory names its
/// profile.
pub fn build_args(profile: &Path) -> Vec<String> {
    let mut args: Vec<String> = [
        "build",
        "-p",
        "dettivod",
        "--message-format=json-render-diagnostics",
    ]
    .map(String::from)
    .into();
    match profile.file_name().and_then(|n| n.to_str()) {
        Some("debug") | None => {}
        Some(name) => args.extend(["--profile".to_string(), name.to_string()]),
    }
    args
}

/// The profile directory (`target/debug`, `target/release`) a test binary
/// was built for, where cargo puts the workspace's binaries when the build
/// directory is the target directory. Cargo has kept integration test
/// binaries in `<profile>/deps/`, the grandparent's child; its newer
/// build-dir layout keeps them in `<profile>/build/<crate>/<hash>/out/`.
/// Any other path answers the grandparent.
pub fn target_profile_dir(exe: &Path) -> PathBuf {
    let up = |n: usize| exe.ancestors().nth(n);
    let named = |n: usize, name: &str| up(n).and_then(Path::file_name).is_some_and(|f| f == name);
    let profile = if named(1, "out") && named(4, "build") {
        up(5)
    } else {
        up(2)
    };
    profile
        .unwrap_or_else(|| panic!("{} has no profile directory", exe.display()))
        .to_path_buf()
}

/// A private tree for one daemon.
pub struct Tree {
    pub dir: TempDir,
}

impl Tree {
    pub fn new() -> Self {
        Self {
            dir: tempfile::Builder::new()
                .prefix("dtr")
                .tempdir_in("/tmp")
                .unwrap(),
        }
    }

    pub fn root(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    pub fn socket(&self) -> PathBuf {
        self.root().join("run/dettivo/dettivo.sock")
    }

    pub fn config_file(&self) -> PathBuf {
        self.root().join("cfg/dettivo/config.toml")
    }

    pub fn write_config(&self, text: &str) {
        std::fs::create_dir_all(self.config_file().parent().unwrap()).unwrap();
        std::fs::write(self.config_file(), text).unwrap();
    }

    /// The isolated environment, with no inherited `DETTIVO_*` and no
    /// display or session bus.
    pub fn env(&self, cmd: &mut Command) {
        for var in [
            "DETTIVO_CONFIG",
            "DETTIVO_IPC_SOCKET",
            "DETTIVO_IPC_TOKEN",
            "DETTIVO_DATA_DIR",
            "DETTIVO_QA",
            "WAYLAND_DISPLAY",
            "DISPLAY",
            "HYPRLAND_INSTANCE_SIGNATURE",
            "DBUS_SESSION_BUS_ADDRESS",
        ] {
            cmd.env_remove(var);
        }
        cmd.env("HOME", self.root())
            .env("XDG_CONFIG_HOME", self.root().join("cfg"))
            .env("XDG_STATE_HOME", self.root().join("state"))
            .env("XDG_DATA_HOME", self.root().join("data"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .env("XDG_RUNTIME_DIR", self.root().join("run"));
    }
}

/// The local test model and fixture clip (`scripts/models/fetch-test-model.sh`),
/// when present: the models directory and the clip.
pub fn local_model() -> Option<(PathBuf, PathBuf)> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    let models = data.join("dettivo/models");
    let model = models.join("whisper/tiny.en/ggml-tiny.en.bin");
    let wav = models.join("fixtures/jfk.wav");
    (model.is_file() && wav.is_file()).then_some((models, wav))
}

/// A tree with `[rest]` enabled on an ephemeral port and, when the local
/// model is present, the models linked in with tiny.en selected so the
/// import stream transcribes through the real engine.
pub fn rest_tree(models: Option<&Path>) -> Tree {
    let tree = Tree::new();
    let mut config =
        String::from("[rest]\nenabled = true\nport = 0\n[hotkeys]\nbackend = \"none\"\n");
    if let Some(models) = models {
        let data = tree.root().join("data/dettivo");
        std::fs::create_dir_all(&data).unwrap();
        link_test_models(models, &data);
        let bin_dir = daemon_binary().parent().unwrap().to_path_buf();
        static WHISPER: OnceLock<()> = OnceLock::new();
        WHISPER.get_or_init(|| {
            if !bin_dir.join("dettivo-engine-whisper").is_file() {
                let status =
                    Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
                        .args(["build", "-q", "-p", "dettivo-engine-whisper"])
                        .status()
                        .expect("cargo build");
                assert!(status.success());
            }
        });
        config.push_str(&format!(
            "[engines]\ndirectory = \"{}\"\n[speech]\nmodel = \"tiny.en\"\n",
            bin_dir.display()
        ));
    }
    tree.write_config(&config);
    tree
}

/// A running seeded daemon with QA mode and the mock inserter on.
pub struct Daemon {
    pub tree: Tree,
    pub child: Child,
}

impl Daemon {
    /// The daemon command over `tree` in QA mode with the seed and the
    /// mocks on, not yet started.
    pub fn command(tree: &Tree, env: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(daemon_binary());
        tree.env(&mut cmd);
        cmd.env("DETTIVO_QA_MODE", "1")
            .env("DETTIVO_E2E_SEED", "1")
            .env("DETTIVO_MOCK_INSERT", "1")
            .env("DETTIVO_MOCK_A11Y", "1");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd
    }

    pub fn spawn(tree: Tree, env: &[(&str, &str)]) -> Self {
        let child = Self::command(&tree, env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        wait_ready(&tree.socket());
        Self { tree, child }
    }

    /// One request over the socket; the whole response.
    pub fn request(&self, method: &str, params: Value) -> Value {
        call(&self.tree.socket(), method, params)
    }

    /// The `rest` capabilities block.
    pub fn rest_caps(&self) -> Value {
        self.request("system.capabilities", serde_json::json!({}))["result"]["rest"].clone()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One request line over a fresh connection.
pub fn call(socket: &Path, method: &str, params: Value) -> Value {
    let mut s = UnixStream::connect(socket).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let line = serde_json::json!({"jsonrpc": "2.0", "id": "t", "method": method, "params": params});
    s.write_all(format!("{line}\n").as_bytes()).unwrap();
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).unwrap();
    serde_json::from_str(answer.trim_end()).unwrap()
}

/// Polls until `system.ping` answers on `socket`.
pub fn wait_ready(socket: &Path) {
    let start = Instant::now();
    loop {
        if let Ok(mut s) = UnixStream::connect(socket) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            if s.write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":\"r\",\"method\":\"system.ping\",\"params\":{}}\n",
            )
            .is_ok()
            {
                let mut line = String::new();
                if BufReader::new(s).read_line(&mut line).is_ok_and(|n| n > 0) {
                    return;
                }
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "daemon not ready on {}",
            socket.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// Links the local test models into `data/dettivo/models` the way the QA
/// profiles do (ADR 0043): the weights as symlinks, the manifest as a
/// copy, the fixture clips as a link. The daemon under test rewrites a
/// manifest when it re-verifies a model, so the real directory is never
/// the tree it sees.
pub fn link_test_models(models: &Path, data: &Path) {
    let tree = data.join("models");
    let tiny = tree.join("whisper/tiny.en");
    std::fs::create_dir_all(&tiny).unwrap();
    std::os::unix::fs::symlink(
        models.join("whisper/tiny.en/ggml-tiny.en.bin"),
        tiny.join("ggml-tiny.en.bin"),
    )
    .unwrap();
    let manifest = models.join("whisper/tiny.en/manifest.json");
    if manifest.is_file() {
        std::fs::copy(&manifest, tiny.join("manifest.json")).unwrap();
    }
    std::os::unix::fs::symlink(models.join("fixtures"), tree.join("fixtures")).unwrap();
}

#[cfg(test)]
mod tests {
    use super::{build_args, target_profile_dir};
    use std::path::Path;

    #[test]
    fn target_profile_dir_finds_the_deps_layout() {
        let exe = Path::new("/w/target/debug/deps/harness-0123abcd");
        assert_eq!(target_profile_dir(exe), Path::new("/w/target/debug"));
    }

    #[test]
    fn target_profile_dir_finds_the_build_dir_layout() {
        let exe = Path::new("/w/target/debug/build/dettivo-rest/0123abcd/out/harness-0123abcd");
        assert_eq!(target_profile_dir(exe), Path::new("/w/target/debug"));
    }

    #[test]
    fn target_profile_dir_finds_the_release_profile() {
        let old = Path::new("/w/target/release/deps/harness-0123abcd");
        let new = Path::new("/w/target/release/build/dettivo-rest/0123abcd/out/harness-0123abcd");
        assert_eq!(target_profile_dir(old), Path::new("/w/target/release"));
        assert_eq!(target_profile_dir(new), Path::new("/w/target/release"));
    }

    #[test]
    fn target_profile_dir_takes_the_nearest_match() {
        // A checkout under a directory named `build` keeps its own profile.
        let exe = Path::new("/home/u/build/repo/target/debug/deps/harness-0123abcd");
        assert_eq!(
            target_profile_dir(exe),
            Path::new("/home/u/build/repo/target/debug")
        );
    }

    #[test]
    fn target_profile_dir_falls_back_to_the_grandparent() {
        let exe = Path::new("/opt/tests/bin/harness");
        assert_eq!(target_profile_dir(exe), Path::new("/opt/tests"));
        // A directory named `build` higher up is not cargo's.
        let exe = Path::new("/work/build/repo/target/debug/bin/harness");
        assert_eq!(
            target_profile_dir(exe),
            Path::new("/work/build/repo/target/debug")
        );
    }

    #[test]
    fn build_args_build_the_daemon_in_the_tests_profile() {
        let debug = build_args(Path::new("/w/target/debug"));
        assert!(!debug.iter().any(|a| a == "--profile"), "{debug:?}");
        let release = build_args(Path::new("/w/target/release"));
        assert_eq!(&release[release.len() - 2..], ["--profile", "release"]);
    }
}
