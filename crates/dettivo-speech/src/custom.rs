//! Custom speech models: a local whisper.cpp ggml or GGUF file the user
//! names, linked or copied under `<models>/custom/<provider>/<id>/`,
//! with a `custom.json` registration beside the store's `manifest.json`.
//! The file passes a header check for its provider's engine before it is
//! accepted, its SHA-256 is taken at registration, and from then on the
//! verifier holds it to that checksum like a catalogue model. A custom
//! model joins the catalogue the daemon serves (`Catalogue::with_custom`)
//! so selection, status, deletion and the load gate treat it as any
//! other model; it is never downloaded.

use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::catalogue::{Catalogue, ModelEntry, ModelKind};
use crate::models::{ModelStore, sha256_of};

/// The directory under the models directory that holds custom models.
pub const DIR: &str = "custom";
/// The registration file beside a custom model.
pub const RECORD: &str = "custom.json";
/// The providers whose engines load a custom model file.
pub const PROVIDERS: &[&str] = &["whisper", "parakeet"];

/// The file formats the speech engines read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// whisper.cpp's ggml model file (`ggml-*.bin`, magic `lmgg`).
    Ggml,
    /// GGUF (magic `GGUF`, versions 1 to 3).
    Gguf,
}

impl Format {
    /// The format the provider's engine loads.
    pub fn of_provider(provider: &str) -> Option<Self> {
        match provider {
            "whisper" => Some(Self::Ggml),
            "parakeet" => Some(Self::Gguf),
            _ => None,
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Ggml => "bin",
            Self::Gguf => "gguf",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Ggml => "a whisper.cpp ggml model (.bin)",
            Self::Gguf => "a GGUF model (.gguf)",
        }
    }
}

/// The format the file's first eight bytes declare, if any.
pub fn header_of(path: &Path) -> std::io::Result<Option<Format>> {
    let mut head = [0u8; 8];
    let mut file = std::fs::File::open(path)?;
    let mut read = 0;
    while read < head.len() {
        match file.read(&mut head[read..])? {
            0 => break,
            n => read += n,
        }
    }
    if read < head.len() {
        return Ok(None);
    }
    let version = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    Ok(match &head[..4] {
        b"lmgg" => Some(Format::Ggml),
        b"GGUF" if (1..=3).contains(&version) => Some(Format::Gguf),
        _ => None,
    })
}

/// The registration written beside a custom model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The provider whose engine loads it.
    pub provider: String,
    /// The model id `[speech] model` names.
    pub id: String,
    /// The name to show.
    pub display_name: String,
    /// The file name inside the model directory.
    pub file_name: String,
    /// The checksum taken when the file was added.
    pub sha256: String,
    /// The size it had then.
    pub size_bytes: u64,
    /// The header the file carries.
    pub format: Format,
    /// The path it was added from.
    pub source: String,
}

impl Record {
    /// The catalogue entry the record stands for.
    pub fn entry(&self) -> ModelEntry {
        ModelEntry {
            provider: self.provider.clone(),
            id: self.id.clone(),
            display_name: self.display_name.clone(),
            kind: ModelKind::Stt,
            file_name: self.file_name.clone(),
            size_bytes: self.size_bytes,
            url: String::new(),
            sha256: self.sha256.clone(),
            license: "unknown".into(),
            redistribution: "a local file you added".into(),
            languages: vec!["multilingual".into()],
            english_only: false,
            quantization: None,
            roles: Vec::new(),
            default: false,
            available: true,
            recommended_for: None,
            language_wer: Vec::new(),
            unpack: None,
            files: Vec::new(),
            custom: true,
        }
    }
}

/// Every registration under `<models_dir>/custom/`, by provider then id.
pub fn records(models_dir: &Path) -> Vec<Record> {
    let mut out = Vec::new();
    for provider in PROVIDERS {
        let Ok(dirs) = std::fs::read_dir(models_dir.join(DIR).join(provider)) else {
            continue;
        };
        for dir in dirs.flatten() {
            let path = dir.path().join(RECORD);
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            match serde_json::from_str::<Record>(&text) {
                Ok(r) if r.provider == *provider && dir.file_name() == r.id.as_str() => out.push(r),
                Ok(_) => {
                    tracing::warn!(path = %path.display(), "custom model record names another directory; skipped")
                }
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "custom model record unreadable; skipped")
                }
            }
        }
    }
    out.sort_by(|a, b| (&a.provider, &a.id).cmp(&(&b.provider, &b.id)));
    out
}

impl Catalogue {
    /// The catalogue with the custom models under `models_dir` appended
    /// (any earlier ones dropped first); one whose id a catalogue model of
    /// its provider already has is skipped.
    pub fn with_custom(mut self, models_dir: &Path) -> Self {
        self.models.retain(|m| !m.custom);
        for r in records(models_dir) {
            if self.find(&r.provider, &r.id).is_some() {
                tracing::warn!(provider = %r.provider, model = %r.id, "custom model id taken by the catalogue; skipped");
                continue;
            }
            self.models.push(r.entry());
        }
        self
    }
}

/// Why a file was not added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddError {
    /// The request or the file is not acceptable; the message says why.
    Invalid(String),
    /// Reading, linking or writing failed.
    Io(String),
}

impl std::fmt::Display for AddError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(m) | Self::Io(m) => f.write_str(m),
        }
    }
}

/// What `add` registered.
#[derive(Debug, Clone, PartialEq)]
pub struct Added {
    /// The entry the model now has in the catalogue.
    pub entry: ModelEntry,
    /// The file is a hard link to the source (same filesystem) rather
    /// than a copy.
    pub linked: bool,
}

fn invalid(message: impl Into<String>) -> AddError {
    AddError::Invalid(message.into())
}

/// An id `[speech] model` can hold: letters, digits, `.`, `-` and `_`,
/// at most 64 characters, not starting with a dot.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// The id a file name suggests: its stem with every other character
/// turned into `-`.
fn id_from(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    stem.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_start_matches('.')
        .chars()
        .take(64)
        .collect()
}

/// Hard-links `src` to `dst`, or copies it when the two sit on different
/// filesystems (or links are refused); answers whether it linked.
pub(crate) fn link_or_copy(src: &Path, dst: &Path) -> std::io::Result<bool> {
    if std::fs::hard_link(src, dst).is_ok() {
        return Ok(true);
    }
    std::fs::copy(src, dst)?;
    Ok(false)
}

/// Registers the file at `source` as `provider/id` in `store`: the path
/// must be absolute and carry the header the provider's engine reads; the
/// id (the file stem when `None`) must be free; the file is linked or
/// copied in, hashed, and recorded as verified.
pub fn add(
    store: &ModelStore,
    provider: &str,
    source: &Path,
    id: Option<&str>,
    display_name: Option<&str>,
) -> Result<Added, AddError> {
    let Some(format) = Format::of_provider(provider) else {
        return Err(invalid(format!(
            "provider {provider} takes no custom models; use {}",
            PROVIDERS.join(" or ")
        )));
    };
    if !source.is_absolute() {
        return Err(invalid(format!(
            "{} is not an absolute path",
            source.display()
        )));
    }
    if !source.is_file() {
        return Err(invalid(format!("{} is not a file", source.display())));
    }
    let found = header_of(source)
        .map_err(|e| invalid(format!("{} cannot be read ({e})", source.display())))?;
    if found != Some(format) {
        return Err(invalid(format!(
            "{} is not {}, the format the {provider} engine loads",
            source.display(),
            format.describe()
        )));
    }
    let id = id.map(str::to_string).unwrap_or_else(|| id_from(source));
    if !valid_id(&id) {
        return Err(invalid(format!(
            "model id {id:?} must be 1 to 64 letters, digits, '.', '-' or '_' and not start with '.'"
        )));
    }
    match store.catalogue().find(provider, &id) {
        Some(m) if m.custom => {
            return Err(invalid(format!(
                "{provider}/{id} is already added; delete it first"
            )));
        }
        Some(_) => {
            return Err(invalid(format!(
                "{provider}/{id} is a catalogue model; pick another id"
            )));
        }
        None => {}
    }
    let mut record = Record {
        provider: provider.to_string(),
        id: id.clone(),
        display_name: display_name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| id.clone()),
        file_name: format!("{id}.{}", format.extension()),
        sha256: String::new(),
        size_bytes: 0,
        format,
        source: source.to_string_lossy().into_owned(),
    };
    let dir = store.dir(&record.entry());
    // A hard link to a symlink would link the symlink itself (dangling
    // when relative); link or copy the file it names instead.
    let real = std::fs::canonicalize(source)
        .map_err(|e| invalid(format!("{} cannot be resolved ({e})", source.display())))?;
    if std::fs::canonicalize(&dir)
        .ok()
        .is_some_and(|target| real.starts_with(&target))
    {
        return Err(invalid(format!(
            "{} already lives inside the target model directory {}; move it out or pick another id",
            source.display(),
            dir.display()
        )));
    }
    let result = place(store, &mut record, &real, &dir);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    result
}

fn place(
    store: &ModelStore,
    record: &mut Record,
    source: &Path,
    dir: &Path,
) -> Result<Added, AddError> {
    let io = |e: std::io::Error| AddError::Io(e.to_string());
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(io)?;
    let part = dir.join(format!("{}.part", record.file_name));
    let linked = link_or_copy(source, &part).map_err(io)?;
    // The bytes kept are the ones checked: the header and the checksum
    // are read from the placed file, not the source.
    if header_of(&part).map_err(io)? != Some(record.format) {
        return Err(invalid(format!(
            "{} changed while it was added",
            source.display()
        )));
    }
    record.sha256 = sha256_of(&part).map_err(io)?;
    record.size_bytes = std::fs::metadata(&part).map_err(io)?.len();
    let entry = record.entry();
    std::fs::rename(&part, store.path(&entry)).map_err(io)?;
    let text = serde_json::to_string_pretty(record).unwrap_or_default();
    std::fs::write(dir.join(RECORD), text + "\n").map_err(io)?;
    store.write_manifest(&entry, true).map_err(io)?;
    tracing::info!(provider = %record.provider, model = %record.id, linked, "custom model added");
    Ok(Added { entry, linked })
}

#[cfg(test)]
#[path = "custom_tests.rs"]
mod tests;
