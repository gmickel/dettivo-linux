use super::*;

#[test]
fn missing_binaries_name_the_directories_searched() {
    let dir = tempfile::tempdir().unwrap();
    let err = find_binary("dettivo-engine-nope", Some(dir.path())).unwrap_err();
    match err {
        EngineError::NotFound { binary, searched } => {
            assert_eq!(binary, "dettivo-engine-nope");
            assert!(searched.contains(&dir.path().to_path_buf()));
            assert!(searched.len() > 1, "PATH entries are named too");
        }
        other => panic!("{other:?}"),
    }
    let script = dir.path().join("dettivo-engine-fake");
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    assert_eq!(
        find_binary("dettivo-engine-fake", Some(dir.path())).unwrap(),
        script
    );
}

#[test]
fn the_search_order_is_config_cuda_drop_in_package_dir_daemon_dir_then_path() {
    let dir = tempfile::tempdir().unwrap();
    let dirs = search_dirs(Some(dir.path()));
    assert_eq!(dirs[0], dir.path());
    assert_eq!(dirs[1], Path::new(CUDA_DROP_IN_DIR));
    assert_eq!(dirs[2], Path::new(SYSTEM_ENGINE_DIR));
    let exe_dir = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert_eq!(dirs[3], exe_dir);
    let without = search_dirs(None);
    assert_eq!(without[0], Path::new(CUDA_DROP_IN_DIR));
    assert!(without.len() > 3, "PATH entries follow");
}

#[test]
fn the_resident_set_reads_from_proc() {
    let own = resident_bytes(std::process::id()).expect("own VmRSS");
    assert!(own > 1024 * 1024, "{own}");
    assert_eq!(resident_bytes(u32::MAX), None);
}

#[test]
fn redaction_bounds_a_line() {
    assert_eq!(redact("short"), "short");
    let long = "x".repeat(300);
    assert!(redact(&long).ends_with("..."));
    assert!(redact(&long).len() < 130);
}

#[test]
fn redaction_drops_content_and_keeps_timings() {
    assert_eq!(
        redact("whisper_full: load time = 123.4 ms"),
        "whisper_full: load time = 123.4 ms"
    );
    assert_eq!(
        redact("model loaded backend=cpu"),
        "model loaded backend=cpu"
    );
    let leak = "segment: and so my fellow americans ask not what your country can do";
    let out = redact(leak);
    assert!(out.starts_with("segment: <redacted"), "{out}");
    assert!(!out.contains("americans"));
    let bare = "and so my fellow americans ask not what your country";
    assert!(redact(bare).starts_with("<redacted"));
    let key_value = "text: MARKER_PROMPT_TEXT_THAT_IS_LONGER_THAN_FORTY_EIGHT_CHARACTERS_1234";
    assert!(!redact(key_value).contains("MARKER"));
    let what = "  what():  vk::Device::allocateMemory: ErrorOutOfDeviceMemory";
    assert_eq!(redact(what), what);
    let speech = "  what():  and so my fellow americans ask not what your country can do";
    assert!(!redact(speech).contains("americans"));
}
