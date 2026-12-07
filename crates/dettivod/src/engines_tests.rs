use super::*;

fn loaded(dir: &std::path::Path, config: &str) -> (Paths, Loaded) {
    let home = dir.to_string_lossy().into_owned();
    let paths = Paths::from_env(|k| match k {
        "HOME" => Some(home.clone().into()),
        _ => None,
    });
    std::fs::create_dir_all(paths.config_file.parent().unwrap()).unwrap();
    std::fs::write(&paths.config_file, config).unwrap();
    let loaded = Loaded::load(&paths.config_file, |_| None);
    (paths, loaded)
}

/// daemon/F13: a backend-only change (same provider, same model)
/// rebuilds the selected recognizer, so the next session loads with
/// the new backend; an unchanged configuration keeps the warm one.
#[test]
fn a_backend_only_change_rebuilds_the_selected_engine() {
    let dir = tempfile::tempdir().unwrap();
    let (paths, first) = loaded(dir.path(), "[engines.whisper]\nbackend = \"auto\"\n");
    let verifier = crate::models::Models::new(&paths, &first).verifier();
    let engines = Engines::new(&paths, &first, true, verifier);
    let warm = engines.engine();
    engines.apply(&paths, &first);
    assert!(
        Arc::ptr_eq(&warm, &engines.engine()),
        "an unchanged selection keeps its engine"
    );
    let (_, second) = loaded(dir.path(), "[engines.whisper]\nbackend = \"cpu\"\n");
    engines.apply(&paths, &second);
    assert!(
        !Arc::ptr_eq(&warm, &engines.engine()),
        "the changed backend rebuilds the engine"
    );
}
