use super::*;
use crate::models::Readiness;

fn catalogue() -> Catalogue {
    Catalogue::parse(
        r#"version = 1

[[models]]
provider = "whisper"
id = "tiny"
display_name = "Tiny"
kind = "stt"
file_name = "ggml-tiny.bin"
size_bytes = 7
url = "https://huggingface.co/x/resolve/main/ggml-tiny.bin"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
license = "MIT"
redistribution = "test"
languages = ["en"]
default = true
"#,
    )
    .unwrap()
}

/// A store over `dir` with the custom models on disk merged in, as the
/// daemon builds it.
fn store(dir: &Path) -> ModelStore {
    ModelStore::new(dir, catalogue().with_custom(dir))
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

const GGML: &[u8] = b"lmgg\x98\xca\x00\x00 whisper weights";
const GGUF: &[u8] = b"GGUF\x03\x00\x00\x00 parakeet weights";

#[test]
fn the_header_names_the_format() {
    let t = tempfile::tempdir().unwrap();
    let h = |bytes: &[u8]| header_of(&write(t.path(), "f", bytes)).unwrap();
    assert_eq!(h(GGML), Some(Format::Ggml));
    assert_eq!(h(GGUF), Some(Format::Gguf));
    assert_eq!(h(b"GGUF\x09\x00\x00\x00 v9"), None, "unknown GGUF version");
    assert_eq!(h(b"GGUF"), None, "too short");
    assert_eq!(h(b"PK\x03\x04 a zip file"), None);
    assert_eq!(h(b""), None);
    assert_eq!(Format::of_provider("whisper"), Some(Format::Ggml));
    assert_eq!(Format::of_provider("parakeet"), Some(Format::Gguf));
    assert_eq!(Format::of_provider("qwen3"), None);
}

#[test]
fn an_added_file_is_linked_verified_and_joins_the_catalogue() {
    let models = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir_in(models.path()).unwrap();
    let file = write(src.path(), "my whisper.bin", GGML);
    let added = add(&store(models.path()), "whisper", &file, None, None).unwrap();
    assert!(added.linked, "same filesystem links");
    let entry = &added.entry;
    assert_eq!(entry.id, "my-whisper", "the stem, made a valid id");
    assert!(entry.custom && entry.available && entry.kind == ModelKind::Stt);
    assert_eq!(entry.size_bytes, GGML.len() as u64);

    let store = store(models.path());
    let listed = store.catalogue().find("whisper", "my-whisper").unwrap();
    assert_eq!(listed, entry, "the record reads back as the same entry");
    assert_eq!(
        store.path(entry),
        models
            .path()
            .join("custom/whisper/my-whisper/my-whisper.bin")
    );
    assert_eq!(store.readiness(entry), Readiness::Ready);
    assert_eq!(std::fs::read(store.path(entry)).unwrap(), GGML);
    assert_eq!(
        store.catalogue().find("whisper", "tiny").map(|m| m.custom),
        Some(false)
    );

    // Replaced in place: no longer verified, and a verification against
    // the checksum taken at registration quarantines it.
    std::thread::sleep(std::time::Duration::from_millis(5));
    std::fs::remove_file(store.path(entry)).unwrap();
    std::fs::write(store.path(entry), b"lmgg\x00\x00\x00\x00 other").unwrap();
    assert_eq!(store.readiness(entry), Readiness::Unverified);
    assert_eq!(store.verify(entry).unwrap(), Readiness::Quarantined);
    assert!(file.is_file(), "the source is never touched");

    // Deletion removes the registration too, and the model leaves the
    // catalogue.
    store.delete(entry).unwrap();
    assert!(!store.dir(entry).exists());
    assert!(
        self::store(models.path())
            .catalogue()
            .find("whisper", "my-whisper")
            .is_none()
    );
}

#[test]
fn a_gguf_registers_under_parakeet_with_the_name_given() {
    let models = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let file = write(src.path(), "tdt.gguf", GGUF);
    let added = add(
        &store(models.path()),
        "parakeet",
        &file,
        Some("tdt-custom"),
        Some(" My TDT "),
    )
    .unwrap();
    assert_eq!(added.entry.display_name, "My TDT");
    assert_eq!(added.entry.file_name, "tdt-custom.gguf");
    let record: Record = serde_json::from_str(
        &std::fs::read_to_string(models.path().join("custom/parakeet/tdt-custom/custom.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(record.format, Format::Gguf);
    assert_eq!(record.source, file.to_string_lossy());
    assert_eq!(record.sha256, sha256_of(&file).unwrap());
}

#[test]
fn every_refusal_names_what_is_wrong_and_leaves_nothing_behind() {
    let models = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let ggml = write(src.path(), "w.bin", GGML);
    let gguf = write(src.path(), "p.gguf", GGUF);
    let zip = write(src.path(), "z.bin", b"PK\x03\x04 not a model");
    let refuse = |provider: &str, path: &Path, id: Option<&str>| match add(
        &store(models.path()),
        provider,
        path,
        id,
        None,
    ) {
        Err(AddError::Invalid(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(refuse("qwen3", &gguf, None).contains("takes no custom models"));
    assert!(refuse("whisper", Path::new("w.bin"), None).contains("not an absolute path"));
    assert!(refuse("whisper", &src.path().join("absent.bin"), None).contains("is not a file"));
    assert!(refuse("whisper", &zip, None).contains("is not a whisper.cpp ggml model"));
    assert!(refuse("whisper", &gguf, None).contains("is not a whisper.cpp ggml model"));
    assert!(refuse("parakeet", &ggml, None).contains("is not a GGUF model"));
    assert!(refuse("whisper", &ggml, Some("tiny")).contains("is a catalogue model"));
    assert!(refuse("whisper", &ggml, Some("../x")).contains("must be 1 to 64"));
    assert!(refuse("whisper", &ggml, Some(".hidden")).contains("must be 1 to 64"));
    assert!(
        !models.path().join(DIR).exists(),
        "no refusal creates a directory"
    );
    add(&store(models.path()), "whisper", &ggml, Some("mine"), None).unwrap();
    assert!(refuse("whisper", &ggml, Some("mine")).contains("already added"));
}

#[test]
fn a_record_the_catalogue_shadows_or_that_is_misplaced_is_skipped() {
    let models = tempfile::tempdir().unwrap();
    let dir = models.path().join("custom/whisper/tiny");
    std::fs::create_dir_all(&dir).unwrap();
    let record = Record {
        provider: "whisper".into(),
        id: "tiny".into(),
        display_name: "Tiny".into(),
        file_name: "tiny.bin".into(),
        sha256: "1".repeat(64),
        size_bytes: 1,
        format: Format::Ggml,
        source: "/x".into(),
    };
    std::fs::write(dir.join(RECORD), serde_json::to_string(&record).unwrap()).unwrap();
    let other = models.path().join("custom/whisper/elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join(RECORD), serde_json::to_string(&record).unwrap()).unwrap();
    let c = catalogue().with_custom(models.path());
    assert_eq!(c.models.len(), 1);
    assert!(!c.models[0].custom);
    assert_eq!(
        records(models.path()).len(),
        1,
        "the misplaced one is not read"
    );
}

/// A relative symlink to the model is followed: the placed file is the
/// target's bytes, not a link that dangles once it moves under custom/.
#[test]
fn a_symlinked_source_places_the_file_it_names() {
    let models = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir_in(models.path()).unwrap();
    write(src.path(), "real.bin", GGML);
    let link = src.path().join("link.bin");
    std::os::unix::fs::symlink("real.bin", &link).unwrap();
    let added = add(&store(models.path()), "whisper", &link, None, None).unwrap();
    assert_eq!(added.entry.id, "link", "the id comes from the name given");
    let placed = store(models.path()).path(&added.entry);
    assert!(!placed.is_symlink(), "a real link or copy, not a symlink");
    assert_eq!(std::fs::read(&placed).unwrap(), GGML);
}

#[test]
fn adding_a_file_already_in_the_target_directory_refuses_without_deleting_it() {
    let models = tempfile::tempdir().unwrap();
    let target = models.path().join("custom/whisper/mine");
    std::fs::create_dir_all(&target).unwrap();
    let in_place = write(&target, "mine.bin", GGML);

    // Direct path inside the target directory.
    let err = add(&store(models.path()), "whisper", &in_place, None, None).unwrap_err();
    assert!(
        matches!(&err, AddError::Invalid(m) if m.contains("already lives inside")),
        "expected refusal, got {err:?}"
    );
    assert_eq!(
        std::fs::read(&in_place).unwrap(),
        GGML,
        "source weights must survive refusal"
    );

    // Symlink outside the store pointing into the target directory.
    let outside = tempfile::tempdir().unwrap();
    let link = outside.path().join("alias.bin");
    std::os::unix::fs::symlink(&in_place, &link).unwrap();
    let err = add(&store(models.path()), "whisper", &link, Some("mine"), None).unwrap_err();
    assert!(
        matches!(&err, AddError::Invalid(m) if m.contains("already lives inside")),
        "expected symlink refusal, got {err:?}"
    );
    assert_eq!(
        std::fs::read(&in_place).unwrap(),
        GGML,
        "symlink target weights must survive refusal"
    );
}
