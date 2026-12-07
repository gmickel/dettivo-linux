//! Catalogue models already in the Hugging Face cache: the hub directory
//! (`HF_HUB_CACHE`, else `$HF_HOME/hub`, else
//! `${XDG_CACHE_HOME:-~/.cache}/huggingface/hub`) is walked for files of
//! a missing model's exact size, each candidate is hashed, and only one
//! whose SHA-256 is the catalogue's counts. With `apply` the match is
//! hard-linked (or copied across filesystems) into the model directory,
//! the placed file is the one hashed, and the manifest records it as
//! verified, so nothing is downloaded again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::catalogue::ModelEntry;
use crate::custom::link_or_copy;
use crate::models::{ModelStore, Readiness, sha256_of};

/// The hub directory the environment names; `var` reads one variable.
pub fn hub_dir(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |name: &str| var(name).filter(|v| !v.trim().is_empty());
    if let Some(hub) = set("HF_HUB_CACHE") {
        return Some(PathBuf::from(hub));
    }
    if let Some(home) = set("HF_HOME") {
        return Some(Path::new(&home).join("hub"));
    }
    let cache = set("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| set("HOME").map(|h| Path::new(&h).join(".cache")))?;
    Some(cache.join("huggingface").join("hub"))
}

/// How a found model was taken in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placed {
    /// Found and verified; nothing changed (a dry run).
    Found,
    /// Hard-linked into the model directory.
    Linked,
    /// Copied into the model directory.
    Copied,
}

/// One catalogue model found in the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovered {
    /// The provider.
    pub provider: String,
    /// The model id.
    pub id: String,
    /// The cache file whose checksum matched.
    pub source: PathBuf,
    /// What happened to it.
    pub placed: Placed,
}

/// Every regular file under `hub` by size, symlinked files resolved to
/// their target once; directory links are not followed.
fn files_by_size(hub: &Path) -> BTreeMap<u64, Vec<PathBuf>> {
    let mut by_size: BTreeMap<u64, Vec<PathBuf>> = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut stack = vec![hub.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let real = std::fs::canonicalize(&path).unwrap_or(path);
            if seen.insert(real.clone()) {
                by_size.entry(meta.len()).or_default().push(real);
            }
        }
    }
    for files in by_size.values_mut() {
        files.sort();
    }
    by_size
}

/// The single-file models of `entries` that are missing from `store`
/// and present in `hub` with the catalogue's checksum; with `apply`
/// each is placed into the store and recorded as verified.
pub fn discover(
    store: &ModelStore,
    entries: &[ModelEntry],
    hub: &Path,
    apply: bool,
) -> std::io::Result<Vec<Discovered>> {
    let wanted: Vec<&ModelEntry> = entries
        .iter()
        .filter(|e| !e.custom && e.files.is_empty() && e.unpack.is_none())
        .filter(|e| store.readiness(e) == Readiness::Missing)
        .collect();
    if wanted.is_empty() || !hub.is_dir() {
        return Ok(Vec::new());
    }
    let by_size = files_by_size(hub);
    let mut hashes: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
    let mut out = Vec::new();
    for entry in wanted {
        for candidate in by_size.get(&entry.size_bytes).into_iter().flatten() {
            let placed = if apply {
                place(store, entry, candidate)?
            } else {
                let sha = match hashes.get(candidate) {
                    Some(cached) => cached.clone(),
                    None => {
                        let computed = match sha256_of(candidate) {
                            Ok(s) => Some(s),
                            Err(e) => {
                                tracing::warn!(
                                    source = %candidate.display(),
                                    error = %e,
                                    "skipping unreadable cache candidate"
                                );
                                None
                            }
                        };
                        hashes.insert(candidate.clone(), computed.clone());
                        computed
                    }
                };
                sha.is_some_and(|s| s == entry.sha256)
                    .then_some(Placed::Found)
            };
            if let Some(placed) = placed {
                tracing::info!(provider = %entry.provider, model = %entry.id, ?placed, "model found in the Hugging Face cache");
                out.push(Discovered {
                    provider: entry.provider.clone(),
                    id: entry.id.clone(),
                    source: candidate.clone(),
                    placed,
                });
                break;
            }
        }
    }
    Ok(out)
}

/// Links or copies `source` into `entry`'s place, hashes what landed and
/// keeps it only when it matches; `None` when it does not or the source
/// cannot be read.
fn place(store: &ModelStore, entry: &ModelEntry, source: &Path) -> std::io::Result<Option<Placed>> {
    std::fs::create_dir_all(store.dir(entry))?;
    // Never the downloader's `.part`: a download that starts meanwhile
    // truncates that path, and through a hard link it would truncate the
    // cache's own file.
    let part = store
        .dir(entry)
        .join(format!(".{}.discover", entry.file_name));
    let _ = std::fs::remove_file(&part);
    let cleanup = |part: &Path| {
        let _ = std::fs::remove_file(part);
        let _ = std::fs::remove_dir(store.dir(entry));
    };
    let linked = match link_or_copy(source, &part) {
        Ok(linked) => linked,
        Err(e) => {
            cleanup(&part);
            if std::fs::File::open(source).is_err() {
                tracing::warn!(
                    source = %source.display(),
                    error = %e,
                    "skipping unreadable cache candidate"
                );
                return Ok(None);
            }
            return Err(e);
        }
    };
    let sha = match sha256_of(&part) {
        Ok(sha) => sha,
        Err(e) => {
            cleanup(&part);
            tracing::warn!(
                source = %source.display(),
                error = %e,
                "skipping unreadable cache candidate"
            );
            return Ok(None);
        }
    };
    if sha != entry.sha256 {
        cleanup(&part);
        return Ok(None);
    }
    if let Err(e) = std::fs::rename(&part, store.path(entry)) {
        cleanup(&part);
        return Err(e);
    }
    store.write_manifest(entry, true)?;
    Ok(Some(if linked {
        Placed::Linked
    } else {
        Placed::Copied
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::Catalogue;
    use sha2::Digest;

    fn catalogue(bytes: &[u8]) -> Catalogue {
        let sha = format!("{:x}", sha2::Sha256::digest(bytes));
        Catalogue::parse(&format!(
            r#"version = 1

[[models]]
provider = "whisper"
id = "tiny"
display_name = "Tiny"
kind = "stt"
file_name = "ggml-tiny.bin"
size_bytes = {}
url = "https://huggingface.co/x/resolve/main/ggml-tiny.bin"
sha256 = "{sha}"
license = "MIT"
redistribution = "test"
languages = ["en"]
default = true
"#,
            bytes.len()
        ))
        .unwrap()
    }

    #[test]
    fn the_hub_follows_the_huggingface_variables() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            hub_dir(env(&[("HF_HUB_CACHE", "/h"), ("HF_HOME", "/x")])),
            Some(PathBuf::from("/h"))
        );
        assert_eq!(
            hub_dir(env(&[("HF_HOME", "/x"), ("HOME", "/home/u")])),
            Some(PathBuf::from("/x/hub"))
        );
        assert_eq!(
            hub_dir(env(&[("XDG_CACHE_HOME", "/c"), ("HOME", "/home/u")])),
            Some(PathBuf::from("/c/huggingface/hub"))
        );
        assert_eq!(
            hub_dir(env(&[("HOME", "/home/u"), ("HF_HUB_CACHE", " ")])),
            Some(PathBuf::from("/home/u/.cache/huggingface/hub"))
        );
        assert_eq!(hub_dir(env(&[])), None);
    }

    #[test]
    fn only_a_file_with_the_catalogue_checksum_is_found_and_placed() {
        let weights = b"lmgg weights of the tiny model".to_vec();
        let models = tempfile::tempdir().unwrap();
        let hub = tempfile::tempdir().unwrap();
        let store = ModelStore::new(models.path(), catalogue(&weights));
        let entries = store.catalogue().models.clone();
        // The HF layout: a snapshot link into the blobs, plus a decoy of
        // the same size whose bytes differ.
        let repo = hub.path().join("models--x--y");
        std::fs::create_dir_all(repo.join("blobs")).unwrap();
        std::fs::create_dir_all(repo.join("snapshots/abc")).unwrap();
        let mut decoy = weights.clone();
        decoy[0] = b'X';
        std::fs::write(repo.join("blobs/0decoy"), &decoy).unwrap();
        std::fs::write(repo.join("blobs/1real"), &weights).unwrap();
        std::os::unix::fs::symlink(
            "../../blobs/1real",
            repo.join("snapshots/abc/ggml-tiny.bin"),
        )
        .unwrap();

        let dry = discover(&store, &entries, hub.path(), false).unwrap();
        assert_eq!(dry.len(), 1);
        assert_eq!(dry[0].placed, Placed::Found);
        assert!(
            dry[0].source.ends_with("blobs/1real"),
            "{:?}",
            dry[0].source
        );
        let entry = &entries[0];
        assert_eq!(
            store.readiness(entry),
            Readiness::Missing,
            "a dry run changes nothing"
        );

        let applied = discover(&store, &entries, hub.path(), true).unwrap();
        assert_eq!(applied.len(), 1);
        assert_eq!(applied[0].placed, Placed::Linked, "same filesystem links");
        assert_eq!(store.readiness(entry), Readiness::Ready);
        assert_eq!(std::fs::read(store.path(entry)).unwrap(), weights);
        assert!(!store.part_path(entry).exists());
        // Ready models are not looked for again.
        assert!(
            discover(&store, &entries, hub.path(), true)
                .unwrap()
                .is_empty()
        );
    }

    /// A download that started after the readiness check owns `.part`:
    /// placing a cache file neither removes it nor shares an inode with
    /// it, so the downloader's truncation never reaches the cache.
    #[test]
    fn placing_leaves_a_download_part_alone_and_the_cache_file_intact() {
        let weights = b"lmgg weights of the tiny model".to_vec();
        let models = tempfile::tempdir().unwrap();
        let hub = tempfile::tempdir().unwrap();
        let store = ModelStore::new(models.path(), catalogue(&weights));
        let entry = store.catalogue().models[0].clone();
        let blob = hub.path().join("blob");
        std::fs::write(&blob, &weights).unwrap();
        std::fs::create_dir_all(store.dir(&entry)).unwrap();
        std::fs::write(store.part_path(&entry), b"downloaded so far").unwrap();
        assert_eq!(place(&store, &entry, &blob).unwrap(), Some(Placed::Linked));
        assert_eq!(
            std::fs::read(store.part_path(&entry)).unwrap(),
            b"downloaded so far"
        );
        // What a download (re)starting does to its part file.
        std::fs::File::create(store.part_path(&entry)).unwrap();
        assert_eq!(std::fs::read(&blob).unwrap(), weights);
        assert_eq!(store.readiness(&entry), Readiness::Ready);
    }

    #[test]
    fn a_cache_without_the_model_finds_nothing_and_leaves_no_directory() {
        let models = tempfile::tempdir().unwrap();
        let hub = tempfile::tempdir().unwrap();
        let store = ModelStore::new(models.path(), catalogue(b"lmgg real"));
        let entries = store.catalogue().models.clone();
        std::fs::write(hub.path().join("other"), b"lmgg fake").unwrap();
        assert!(
            discover(&store, &entries, hub.path(), true)
                .unwrap()
                .is_empty()
        );
        assert!(!store.dir(&entries[0]).exists());
        let missing = hub.path().join("absent");
        assert!(
            discover(&store, &entries, &missing, false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn an_unreadable_same_size_blob_is_skipped_for_a_later_match() {
        use std::os::unix::fs::PermissionsExt;

        let weights = b"lmgg weights of the tiny model".to_vec();
        let models = tempfile::tempdir().unwrap();
        let hub = tempfile::tempdir().unwrap();
        let store = ModelStore::new(models.path(), catalogue(&weights));
        let entries = store.catalogue().models.clone();

        // Missing candidate returns Ok(None) and leaves no store directory behind.
        assert_eq!(
            place(&store, &entries[0], &hub.path().join("vanished")).unwrap(),
            None
        );
        assert!(!store.dir(&entries[0]).exists());

        let bad = hub.path().join("00_unreadable");
        let good = hub.path().join("01_real");
        std::fs::write(&bad, &weights).unwrap();
        std::fs::write(&good, &weights).unwrap();
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o000)).unwrap();

        if std::fs::File::open(&bad).is_err() {
            // Dry run skips the unreadable candidate and finds the valid one.
            let dry = discover(&store, &entries, hub.path(), false).unwrap();
            assert_eq!(dry.len(), 1);
            assert_eq!(dry[0].placed, Placed::Found);
            assert!(dry[0].source.ends_with("01_real"), "{:?}", dry[0].source);

            // Apply skips the unreadable candidate, cleans up its temp file, and places the valid one.
            let applied = discover(&store, &entries, hub.path(), true).unwrap();
            assert_eq!(applied.len(), 1);
            assert!(
                applied[0].source.ends_with("01_real"),
                "{:?}",
                applied[0].source
            );
            assert_eq!(store.readiness(&entries[0]), Readiness::Ready);
        }

        // Restore permissions so tempdir cleanup always succeeds.
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
}
