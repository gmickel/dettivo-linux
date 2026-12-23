use super::*;

fn sample_key(model: &str) -> ProbeKey {
    ProbeKey {
        engine: PARAKEET_BINARY.into(),
        engine_version: "0.6.1|bin:1:2".into(),
        model_identity: model.into(),
        load_profile: String::new(),
        cpu_model: "AMD Ryzen 9 9950X3D".into(),
        gpu_name: "AMD Radeon 610M".into(),
        gpu_topology: "pci=0x1002:0x164e;vk_visible=".into(),
        driver_fingerprint: "/usr/share/vulkan/icd.d/radeon_icd.json:100:1".into(),
    }
}

#[test]
fn vulkan_needs_the_clear_margin_to_beat_cpu() {
    // Real ymir / thor 610M ratios -> CPU
    assert_eq!(choose_winner(150.7, 266.1), Backend::Cpu);
    assert_eq!(choose_winner(6148.0, 6009.0), Backend::Cpu);
    assert_eq!(choose_winner(1697.0, 2988.0), Backend::Cpu);
    // Boundary: 85% exactly wins Vulkan, 86% keeps CPU
    assert_eq!(choose_winner(100.0, 85.0), Backend::Vulkan);
    assert_eq!(choose_winner(100.0, 86.0), Backend::Cpu);
    // Real artemis 8060S ratios -> Vulkan
    assert_eq!(choose_winner(116.7, 44.4), Backend::Vulkan);
    assert_eq!(choose_winner(5559.0, 347.3), Backend::Vulkan);
    assert_eq!(choose_winner(967.0, 443.8), Backend::Vulkan);
    // Degenerate inputs stay safely on CPU
    assert_eq!(choose_winner(0.0, 10.0), Backend::Cpu);
    assert_eq!(choose_winner(100.0, f64::NAN), Backend::Cpu);
}

#[test]
fn format_reason_distinguishes_slower_vulkan_from_missed_margin() {
    let entry_slower = ProbeEntry {
        key: sample_key("/m"),
        winner: Backend::Cpu,
        device_name: "Radeon 610M".into(),
        cpu_ms: 150.0,
        vulkan_ms: 266.0,
        probed_unix: 1,
    };
    assert!(format_reason(&entry_slower).contains("CPU faster than integrated GPU"));

    let entry_margin = ProbeEntry {
        key: sample_key("/m"),
        winner: Backend::Cpu,
        device_name: "Radeon 610M".into(),
        cpu_ms: 6148.0,
        vulkan_ms: 6009.0,
        probed_unix: 1,
    };
    let why = format_reason(&entry_margin);
    assert!(why.contains("missed 15% margin"), "{why}");
    assert!(!why.contains("CPU faster"), "{why}");
}

#[test]
fn cache_round_trips_and_replaces_matching_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(CACHE_FILE);
    assert!(ProbeCache::load(&path).entries.is_empty());

    let mut cache = ProbeCache::default();
    let key = sample_key("/models/parakeet.gguf:100:1");
    cache.upsert(ProbeEntry {
        key: key.clone(),
        winner: Backend::Cpu,
        device_name: "AMD Radeon 610M".into(),
        cpu_ms: 150.0,
        vulkan_ms: 266.0,
        probed_unix: 10,
    });
    cache.save(&path).unwrap();

    let mut loaded = ProbeCache::load(&path);
    let hit = loaded.get(&key).expect("cached entry");
    assert_eq!(hit.winner, Backend::Cpu);

    // Different model misses
    assert!(
        loaded
            .get(&sample_key("/models/other.gguf:100:1"))
            .is_none()
    );

    // Updating same key replaces in place
    loaded.upsert(ProbeEntry {
        key: key.clone(),
        winner: Backend::Vulkan,
        device_name: "AMD Radeon 8060S".into(),
        cpu_ms: 117.0,
        vulkan_ms: 44.0,
        probed_unix: 20,
    });
    assert_eq!(loaded.entries.len(), 1);
    assert_eq!(loaded.get(&key).unwrap().winner, Backend::Vulkan);
    assert!(
        format_reason(loaded.get(&key).unwrap()).contains("integrated GPU AMD Radeon 8060S faster")
    );
}

#[test]
fn corrupt_or_unknown_schema_cache_falls_back_to_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(CACHE_FILE);
    fs::write(&path, "not valid json").unwrap();
    assert!(ProbeCache::load(&path).entries.is_empty());
    fs::write(&path, r#"{"schema_version":999,"entries":[]}"#).unwrap();
    assert!(ProbeCache::load(&path).entries.is_empty());
}

#[test]
fn custom_manifest_with_relative_driver_invalidates_on_driver_update_and_order() {
    let dir = tempfile::tempdir().unwrap();
    let driver = dir.path().join("libvulkan_custom.so");
    fs::write(&driver, b"v1").unwrap();
    let manifest_a = dir.path().join("a.json");
    let manifest_b = dir.path().join("b.json");
    fs::write(
        &manifest_a,
        r#"{"ICD":{"library_path":"./libvulkan_custom.so"}}"#,
    )
    .unwrap();
    fs::write(
        &manifest_b,
        r#"{"ICD":{"library_path":"./libvulkan_custom.so"}}"#,
    )
    .unwrap();

    let order_ab = format!("{}:{}", manifest_a.display(), manifest_b.display());
    let order_ba = format!("{}:{}", manifest_b.display(), manifest_a.display());

    let fp1 = driver_fingerprint_with(
        Some(("VK_DRIVER_FILES", &order_ab)),
        None,
        None,
        None,
        &[],
        None,
    );
    let fp_reordered = driver_fingerprint_with(
        Some(("VK_DRIVER_FILES", &order_ba)),
        None,
        None,
        None,
        &[],
        None,
    );
    assert_ne!(fp1, fp_reordered, "loader manifest order must matter");

    let fp_sel = driver_fingerprint_with(None, Some(&order_ab), Some("radv"), None, &[], None);
    let fp_dis = driver_fingerprint_with(None, Some(&order_ab), None, Some("radv"), &[], None);
    assert_ne!(
        fp_sel, fp_dis,
        "loader driver select/disable filters must invalidate"
    );

    // Updating the driver beside the manifest changes the fingerprint even when
    // the manifest file itself is untouched.
    fs::write(&driver, b"v2-longer-driver-binary").unwrap();
    let fp2 = driver_fingerprint_with(
        Some(("VK_DRIVER_FILES", &order_ab)),
        None,
        None,
        None,
        &[],
        None,
    );
    assert_ne!(
        fp1, fp2,
        "driver update beside custom manifest must invalidate"
    );
}
